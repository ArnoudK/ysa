use std::io::{self, BufRead, Write};

use serde_json::{Value, json};
use ysa_db::{DefinitionLocation, LineColumn, LocatedDiagnostic, LspWorkspace};
use ysa_diagnostics::Severity;

pub fn run_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut server = LspServer::new(stdout.lock());
    server.run(stdin.lock())
}

struct LspServer<W> {
    workspace: LspWorkspace,
    writer: W,
    shutdown_requested: bool,
}

impl<W: Write> LspServer<W> {
    fn new(writer: W) -> Self {
        Self {
            workspace: LspWorkspace::new(),
            writer,
            shutdown_requested: false,
        }
    }

    fn run<R: BufRead>(&mut self, mut reader: R) -> io::Result<()> {
        while let Some(message) = read_message(&mut reader)? {
            let Some(method) = message.get("method").and_then(Value::as_str) else {
                continue;
            };
            let id = message.get("id").cloned();
            match method {
                "initialize" => {
                    self.respond(id, initialize_result())?;
                }
                "initialized" => {}
                "shutdown" => {
                    self.shutdown_requested = true;
                    self.respond(id, Value::Null)?;
                }
                "exit" => break,
                "textDocument/didOpen" => {
                    if let Some((path, text)) = did_open_document(&message) {
                        self.workspace.open_document(path.clone(), text);
                        self.publish_diagnostics(&path)?;
                    }
                }
                "textDocument/didChange" => {
                    if let Some((path, text)) = did_change_document(&message) {
                        self.workspace.change_document(&path, text);
                        self.publish_diagnostics(&path)?;
                    }
                }
                "textDocument/didClose" => {
                    if let Some(path) = text_document_path(&message) {
                        self.workspace.close_document(&path);
                        self.send_notification(
                            "textDocument/publishDiagnostics",
                            json!({
                                "uri": path_to_uri(&path),
                                "diagnostics": [],
                            }),
                        )?;
                    }
                }
                "textDocument/hover" => {
                    let result = hover_result(&self.workspace, &message);
                    self.respond(id, result.unwrap_or(Value::Null))?;
                }
                "textDocument/definition" => {
                    let result = definition_result(&self.workspace, &message);
                    self.respond(id, result.unwrap_or(Value::Null))?;
                }
                "textDocument/completion" => {
                    let result = completion_result(&self.workspace, &message);
                    self.respond(id, result)?;
                }
                _ => {
                    if id.is_some() {
                        self.respond(id, Value::Null)?;
                    }
                }
            }
            if self.shutdown_requested && method == "exit" {
                break;
            }
        }
        Ok(())
    }

    fn publish_diagnostics(&mut self, path: &str) -> io::Result<()> {
        let diagnostics = self
            .workspace
            .located_full_diagnostics(path)
            .unwrap_or_default()
            .into_iter()
            .map(lsp_diagnostic)
            .collect::<Vec<_>>();
        self.send_notification(
            "textDocument/publishDiagnostics",
            json!({
                "uri": path_to_uri(path),
                "diagnostics": diagnostics,
            }),
        )
    }

    fn respond(&mut self, id: Option<Value>, result: Value) -> io::Result<()> {
        let Some(id) = id else {
            return Ok(());
        };
        self.write_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }))
    }

    fn send_notification(&mut self, method: &str, params: Value) -> io::Result<()> {
        self.write_json(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
    }

    fn write_json(&mut self, message: &Value) -> io::Result<()> {
        let bytes = serde_json::to_vec(message)?;
        write!(self.writer, "Content-Length: {}\r\n\r\n", bytes.len())?;
        self.writer.write_all(&bytes)?;
        self.writer.flush()
    }
}

fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<Value>> {
    let mut content_length = None;
    loop {
        let mut line = String::new();
        let bytes = reader.read_line(&mut line)?;
        if bytes == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some(value) = trimmed.strip_prefix("Content-Length:") {
            content_length = Some(value.trim().parse::<usize>().map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid LSP Content-Length header: {error}"),
                )
            })?);
        }
    }
    let Some(content_length) = content_length else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing LSP Content-Length header",
        ));
    };
    let mut body = vec![0; content_length];
    reader.read_exact(&mut body)?;
    serde_json::from_slice(&body).map(Some).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid LSP JSON message: {error}"),
        )
    })
}

fn initialize_result() -> Value {
    json!({
        "capabilities": {
            "textDocumentSync": {
                "openClose": true,
                "change": 1,
            },
            "hoverProvider": true,
            "definitionProvider": true,
            "completionProvider": {
                "triggerCharacters": ["."]
            },
        },
        "serverInfo": {
            "name": "ysa",
        },
    })
}

fn did_open_document(message: &Value) -> Option<(String, String)> {
    let document = message.get("params")?.get("textDocument")?;
    let path = uri_to_path(document.get("uri")?.as_str()?)?;
    let text = document.get("text")?.as_str()?.to_string();
    Some((path, text))
}

fn did_change_document(message: &Value) -> Option<(String, String)> {
    let params = message.get("params")?;
    let path = uri_to_path(params.get("textDocument")?.get("uri")?.as_str()?)?;
    let text = params
        .get("contentChanges")?
        .as_array()?
        .last()?
        .get("text")?
        .as_str()?
        .to_string();
    Some((path, text))
}

fn text_document_path(message: &Value) -> Option<String> {
    uri_to_path(
        message
            .get("params")?
            .get("textDocument")?
            .get("uri")?
            .as_str()?,
    )
}

fn hover_result(workspace: &LspWorkspace, message: &Value) -> Option<Value> {
    let (path, offset) = path_and_offset(workspace, message)?;
    let hover = workspace.hover_at(&path, offset)?;
    let mut lines = vec![format!("type: {}", hover.ty)];
    if let Some(value) = hover.value {
        lines.push(format!("value: {value}"));
    }
    if let Some(definition) = hover.definition.as_ref()
        && let Some(label) = definition_label(workspace, definition)
    {
        lines.push(format!("defined: {label}"));
    }
    if let Some(note) = hover.note {
        lines.push(note);
    }
    Some(json!({
        "contents": {
            "kind": "markdown",
            "value": lines.join("\n\n"),
        },
    }))
}

fn definition_result(workspace: &LspWorkspace, message: &Value) -> Option<Value> {
    let (path, offset) = path_and_offset(workspace, message)?;
    let definition = workspace.definition_at(&path, offset)?;
    location_json(workspace, &definition)
}

fn completion_result(workspace: &LspWorkspace, message: &Value) -> Value {
    let Some((path, offset)) = path_and_offset(workspace, message) else {
        return json!([]);
    };
    let items = workspace
        .completions_at(&path, offset)
        .into_iter()
        .map(|item| {
            json!({
                "label": item.label,
                "detail": item.detail,
            })
        })
        .collect::<Vec<_>>();
    json!(items)
}

fn path_and_offset(workspace: &LspWorkspace, message: &Value) -> Option<(String, usize)> {
    let params = message.get("params")?;
    let path = uri_to_path(params.get("textDocument")?.get("uri")?.as_str()?)?;
    let position = params.get("position")?;
    let line = position.get("line")?.as_u64()?;
    let character = position.get("character")?.as_u64()?;
    let source_id = workspace.source_id_for_path(&path)?;
    let source = workspace.database().source(source_id);
    let offset = offset_for_lsp_position(&source.text, line as usize, character as usize);
    Some((path, offset))
}

fn location_json(workspace: &LspWorkspace, definition: &DefinitionLocation) -> Option<Value> {
    let path = definition.source_path.as_ref()?;
    let source_id = workspace.source_id_for_path(path)?;
    let source = workspace.database().source(source_id);
    Some(json!({
        "uri": path_to_uri(path),
        "range": lsp_range_from_span(&source.text, definition.span),
    }))
}

fn definition_label(workspace: &LspWorkspace, definition: &DefinitionLocation) -> Option<String> {
    let path = definition.source_path.as_ref()?;
    let source_id = workspace.source_id_for_path(path)?;
    let source = workspace.database().source(source_id);
    let position = line_column_for_offset(&source.text, definition.span.start);
    Some(format!("{path}:{}:{}", position.line, position.column))
}

fn lsp_diagnostic(diagnostic: LocatedDiagnostic) -> Value {
    json!({
        "range": diagnostic.range.map(lsp_range).unwrap_or_else(zero_range),
        "severity": severity_number(diagnostic.severity),
        "source": "ysa",
        "message": diagnostic.message,
    })
}

fn lsp_range(range: ysa_db::SourceRange) -> Value {
    json!({
        "start": lsp_position(range.start),
        "end": lsp_position(range.end),
    })
}

fn zero_range() -> Value {
    json!({
        "start": { "line": 0, "character": 0 },
        "end": { "line": 0, "character": 0 },
    })
}

fn lsp_position(position: LineColumn) -> Value {
    json!({
        "line": position.line.saturating_sub(1),
        "character": position.column.saturating_sub(1),
    })
}

fn lsp_range_from_span(source: &str, span: ysa_diagnostics::Span) -> Value {
    let start = line_column_for_offset(&source, span.start);
    let end = line_column_for_offset(&source, span.end);
    json!({
        "start": lsp_position(start),
        "end": lsp_position(end),
    })
}

fn severity_number(severity: Severity) -> u8 {
    match severity {
        Severity::Error => 1,
        Severity::Warning => 2,
    }
}

fn uri_to_path(uri: &str) -> Option<String> {
    uri.strip_prefix("file://")
        .map(percent_decode_path)
        .or_else(|| Some(uri.to_string()))
}

fn path_to_uri(path: &str) -> String {
    if path.starts_with("file://") {
        path.to_string()
    } else {
        format!("file://{}", percent_encode_path(path))
    }
}

fn percent_decode_path(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(hex) = u8::from_str_radix(&value[index + 1..index + 3], 16)
        {
            out.push(hex);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode_path(path: &str) -> String {
    path.replace('%', "%25").replace(' ', "%20")
}

fn offset_for_lsp_position(text: &str, line: usize, character: usize) -> usize {
    let mut current_line = 0usize;
    let mut line_start = 0usize;
    for (index, ch) in text.char_indices() {
        if current_line == line {
            break;
        }
        if ch == '\n' {
            current_line += 1;
            line_start = index + ch.len_utf8();
        }
    }
    let line_text = &text[line_start..];
    line_start
        + line_text
            .chars()
            .take(character)
            .map(char::len_utf8)
            .sum::<usize>()
}

fn line_column_for_offset(text: &str, offset: usize) -> LineColumn {
    let clamped = offset.min(text.len());
    let mut line = 1usize;
    let mut column = 1usize;
    for ch in text[..clamped].chars() {
        if ch == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    LineColumn { line, column }
}

#[cfg(test)]
mod tests {
    use super::{LspServer, offset_for_lsp_position, read_message};

    #[test]
    fn reads_content_length_framed_messages() {
        let body = r#"{"jsonrpc":"2.0","method":"initialized"}"#;
        let input = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
        let mut input = input.as_bytes();
        let message = read_message(&mut input).unwrap().unwrap();
        assert_eq!(message["method"], "initialized");
    }

    #[test]
    fn lsp_position_maps_to_byte_offsets() {
        assert_eq!(offset_for_lsp_position("one\ntwo\n", 1, 2), 6);
    }

    #[test]
    fn initialize_request_returns_capabilities() {
        let request = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        let input = format!("Content-Length: {}\r\n\r\n{}", request.len(), request);
        let mut output = Vec::new();
        LspServer::new(&mut output).run(input.as_bytes()).unwrap();
        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("\"hoverProvider\":true"));
        assert!(response.contains("\"definitionProvider\":true"));
        assert!(response.contains("\"completionProvider\""));
    }

    #[test]
    fn did_open_publishes_diagnostics() {
        let source = r#"
            main :: proc () i64 {
                return true
            }
        "#;
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": "file://src/main.ysa",
                    "text": source,
                },
            },
        })
        .to_string();
        let input = format!("Content-Length: {}\r\n\r\n{}", request.len(), request);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("textDocument/publishDiagnostics"));
        assert!(response.contains("Return type mismatch."));
    }

    #[test]
    fn did_open_incomplete_buffer_publishes_tolerant_diagnostics() {
        let source = "main :: proc() i32 {\n    value :: \n";
        let input = framed_messages([did_open_message("src/main.ysa", source)]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("textDocument/publishDiagnostics"));
        assert!(response.contains("diagnostics"));
    }

    #[test]
    fn incomplete_buffer_hover_and_completion_do_not_panic() {
        let source = "main :: proc() i32 {\n    value :: \n    return va\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 21,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 2, "character": 13 },
                },
            })
            .to_string(),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 22,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 2, "character": 13 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("\"id\":21"));
        assert!(response.contains("\"id\":22"));
    }

    #[test]
    fn hover_response_includes_compile_time_value() {
        let source = "main :: proc() i32 {\n    value :: 42\n    return value\n}\n";
        let open = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": "file://src/main.ysa",
                    "text": source,
                },
            },
        })
        .to_string();
        let hover = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/hover",
            "params": {
                "textDocument": { "uri": "file://src/main.ysa" },
                "position": { "line": 2, "character": 11 },
            },
        })
        .to_string();
        let input = format!(
            "Content-Length: {}\r\n\r\n{}Content-Length: {}\r\n\r\n{}",
            open.len(),
            open,
            hover.len(),
            hover
        );
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("type: i32"));
        assert!(response.contains("value: 42"));
    }

    #[test]
    fn hover_response_includes_definition_provenance() {
        let source = "main :: proc() i32 {\n    value :: 42\n    return value\n}\n";
        let open = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": "file://src/main.ysa",
                    "text": source,
                },
            },
        })
        .to_string();
        let hover = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/hover",
            "params": {
                "textDocument": { "uri": "file://src/main.ysa" },
                "position": { "line": 2, "character": 11 },
            },
        })
        .to_string();
        let input = format!(
            "Content-Length: {}\r\n\r\n{}Content-Length: {}\r\n\r\n{}",
            open.len(),
            open,
            hover.len(),
            hover
        );
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("defined: src/main.ysa:2:5"));
    }

    #[test]
    fn hover_response_includes_generated_type_provenance() {
        let source = "Pair :: comptime proc(T: type) type {\n    return struct {\n        left : T,\n    }\n}\n\nmain :: proc(pair: Pair(i32)) i32 {\n    return pair.left\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 6, "character": 19 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("type: type"));
        assert!(
            response.contains("defined: src/main.ysa:7:20"),
            "{response}"
        );
    }

    #[test]
    fn hover_response_includes_generated_member_provenance() {
        let source = "Box :: comptime proc(T: type) type {\n    return struct {\n        value : T,\n\n        get :: proc(self: Box(T)) T {\n            return self.value\n        }\n    }\n}\n\nmain :: proc(box: Box(i32)) i32 {\n    return box.get()\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 11, "character": 15 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(
            response.contains("defined: src/main.ysa:11:19"),
            "{response}"
        );
    }

    #[test]
    fn definition_response_finds_local_binding() {
        let source = "main :: proc() i32 {\n    value :: 42\n    return value\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 2, "character": 11 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("\"id\":4"));
        assert!(response.contains("\"uri\":\"file://src/main.ysa\""));
        assert!(response.contains("\"line\":1"));
        assert!(response.contains("\"character\":4"));
    }

    #[test]
    fn definition_response_finds_imported_member() {
        let main = "math :: @import(\"./math.ysa\")\n\nmain :: proc() i32 {\n    return math.answer()\n}\n";
        let math = "answer :: proc() i32 {\n    return 42\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", main),
            did_open_message("src/math.ysa", math),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 3, "character": 16 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("\"id\":5"));
        assert!(response.contains("\"uri\":\"file://src/math.ysa\""));
        assert!(response.contains("\"line\":0"), "{response}");
        assert!(response.contains("\"character\":0"), "{response}");
    }

    #[test]
    fn definition_response_finds_container_member() {
        let source = "Vec2 :: struct {\n    zero :: proc() i32 {\n        return 0\n    }\n}\n\nmain :: proc() i32 {\n    return Vec2.zero()\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 7, "character": 17 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("\"id\":6"));
        assert!(response.contains("\"uri\":\"file://src/main.ysa\""));
        assert!(response.contains("\"line\":1"));
        assert!(response.contains("\"character\":4"));
    }

    #[test]
    fn definition_response_finds_generated_type_origin() {
        let source = "Pair :: comptime proc(T: type) type {\n    return struct {\n        left : T,\n    }\n}\n\nmain :: proc(pair: Pair(i32)) i32 {\n    return pair.left\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 6, "character": 19 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("\"id\":7"));
        assert!(response.contains("\"uri\":\"file://src/main.ysa\""));
        assert!(response.contains("\"line\":6"), "{response}");
        assert!(response.contains("\"character\":19"), "{response}");
    }

    #[test]
    fn definition_response_finds_generated_member_origin() {
        let source = "Box :: comptime proc(T: type) type {\n    return struct {\n        value : T,\n\n        get :: proc(self: Box(T)) T {\n            return self.value\n        }\n    }\n}\n\nmain :: proc(box: Box(i32)) i32 {\n    return box.get()\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 11, "character": 15 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("\"id\":8"));
        assert!(response.contains("\"uri\":\"file://src/main.ysa\""));
        assert!(response.contains("\"line\":10"), "{response}");
        assert!(response.contains("\"character\":18"), "{response}");
    }

    #[test]
    fn completion_response_lists_imported_module_members() {
        let main = "math :: @import(\"./math.ysa\")\n\nmain :: proc() i32 {\n    return math.answer()\n}\n";
        let math = "answer :: proc() i32 {\n    return 42\n}\n\namount :: 3\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", main),
            did_open_message("src/math.ysa", math),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 3, "character": 16 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("\"id\":8"));
        assert!(response.contains("\"label\":\"amount\""));
        assert!(response.contains("\"label\":\"answer\""));
    }

    #[test]
    fn completion_response_lists_struct_fields() {
        let source = "Pair :: struct {\n    left : i32,\n    right : i32,\n}\n\nmain :: proc(pair: Pair) i32 {\n    return pair.left\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 6, "character": 16 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("\"id\":9"));
        assert!(response.contains("\"label\":\"left\""));
        assert!(response.contains("\"label\":\"right\""));
    }

    #[test]
    fn completion_response_lists_inferred_tag_variants() {
        let source = "Answer :: tag {\n    no : void,\n    yes : i32,\n}\n\nmain :: proc() Answer {\n    return .ye\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 6, "character": 14 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("\"id\":12"));
        assert!(response.contains("\"label\":\".yes\""));
    }

    #[test]
    fn completion_response_lists_local_bindings() {
        let source = "main :: proc(input: i32) i32 {\n    inner :: 2\n    return in\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 2, "character": 13 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("\"id\":10"));
        assert!(response.contains("\"label\":\"inner\""));
        assert!(response.contains("\"label\":\"input\""));
    }

    #[test]
    fn completion_response_lists_builtins() {
        let source = "main :: proc() i32 {\n    target :: @tar\n    return 0\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 1, "character": 18 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output).run(input.as_bytes()).unwrap();

        let response = String::from_utf8(output).unwrap();
        assert!(response.contains("\"id\":11"));
        assert!(response.contains("\"label\":\"@target\""));
    }

    fn did_open_message(path: &str, source: &str) -> String {
        serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": format!("file://{path}"),
                    "text": source,
                },
            },
        })
        .to_string()
    }

    fn framed_messages<const N: usize>(messages: [String; N]) -> String {
        messages
            .into_iter()
            .map(|message| format!("Content-Length: {}\r\n\r\n{}", message.len(), message))
            .collect::<Vec<_>>()
            .join("")
    }
}
