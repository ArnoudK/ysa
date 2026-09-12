//! JSON-RPC language server over standard input and output.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, BufRead, Write},
};

use serde_json::{Value, json};
use ysa_db::{DefinitionLocation, LineColumn, LocatedDiagnostic, LspWorkspace, SemanticTokenKind};
use ysa_diagnostics::Severity;

/// Runs the built-in YSA language server over standard input and output.
///
/// # Errors
///
/// Returns an I/O error when the JSON-RPC transport cannot be read or written.
pub fn run_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut server = LspServer::new(stdout.lock())?;
    server.run(stdin.lock())
}

struct LspServer<W> {
    workspace: LspWorkspace,
    writer: W,
    shutdown_requested: bool,
    published_paths: BTreeSet<String>,
    can_watch_sources: bool,
}

impl<W: Write> LspServer<W> {
    fn new(writer: W) -> io::Result<Self> {
        Ok(Self {
            workspace: LspWorkspace::new()?,
            writer,
            shutdown_requested: false,
            published_paths: BTreeSet::new(),
            can_watch_sources: false,
        })
    }

    fn run<R: BufRead>(&mut self, mut reader: R) -> io::Result<()> {
        while let Some(message) = read_message(&mut reader)? {
            let Some(method) = message.get("method").and_then(Value::as_str) else {
                if message.get("id").and_then(Value::as_str) == Some("ysa-source-watch")
                    && let Some(error) = message.get("error")
                {
                    self.send_notification("window/showMessage", &json!({"type": 2, "message": format!("Source-file watching failed: {error}")}))?;
                }
                continue;
            };
            if self.handle_document_message(method, &message)? {
                continue;
            }
            let id = message.get("id").cloned();
            match method {
                "initialize" => {
                    self.can_watch_sources = message.pointer("/params/capabilities/workspace/didChangeWatchedFiles/dynamicRegistration").and_then(Value::as_bool) == Some(true);
                    self.respond(id, &initialize_result())?;
                }
                "initialized" => {
                    if self.can_watch_sources {
                        self.register_source_watcher()?;
                    }
                }
                "shutdown" => {
                    self.shutdown_requested = true;
                    self.respond(id, &Value::Null)?;
                }
                "exit" => break,
                "textDocument/hover" => {
                    let result = hover_result(&self.workspace, &message).unwrap_or(Value::Null);
                    self.respond(id, &result)?;
                }
                "textDocument/definition" => {
                    let result =
                        definition_result(&self.workspace, &message).unwrap_or(Value::Null);
                    self.respond(id, &result)?;
                }
                "textDocument/references" => {
                    let result = references_result(&self.workspace, &message);
                    self.respond(id, &result)?;
                }
                "textDocument/rename" => {
                    let result = rename_result(&self.workspace, &message).unwrap_or(Value::Null);
                    self.respond(id, &result)?;
                }
                "textDocument/formatting" => {
                    let result = formatting_result(&self.workspace, &message);
                    self.respond(id, &result)?;
                }
                "textDocument/completion" => {
                    let result = completion_result(&self.workspace, &message);
                    self.respond(id, &result)?;
                }
                "textDocument/signatureHelp" => {
                    let result =
                        signature_help_result(&self.workspace, &message).unwrap_or(Value::Null);
                    self.respond(id, &result)?;
                }
                "textDocument/semanticTokens/full" => {
                    let result = semantic_tokens_result(&self.workspace, &message);
                    self.respond(id, &result)?;
                }
                "textDocument/inlayHint" => {
                    let result = inlay_hints_result(&self.workspace, &message);
                    self.respond(id, &result)?;
                }
                "textDocument/codeAction" => {
                    let result = code_actions_result(&self.workspace, &message);
                    self.respond(id, &result)?;
                }
                _ => {
                    if id.is_some() {
                        self.respond_error(
                            id,
                            -32601,
                            &format!("method `{method}` is not supported"),
                        )?;
                    }
                }
            }
            if self.shutdown_requested && method == "exit" {
                break;
            }
        }
        Ok(())
    }

    fn register_source_watcher(&mut self) -> io::Result<()> {
        self.write_json(&json!({
            "jsonrpc": "2.0", "id": "ysa-source-watch", "method": "client/registerCapability",
            "params": { "registrations": [{
                "id": "ysa-source-watch", "method": "workspace/didChangeWatchedFiles",
                "registerOptions": { "watchers": [{ "globPattern": "**/*.ysa", "kind": 7 }] }
            }] }
        }))
    }

    fn handle_document_message(&mut self, method: &str, message: &Value) -> io::Result<bool> {
        match method {
            "textDocument/didOpen" => {
                if let Some((path, text)) = did_open_document(message) {
                    self.workspace.open_document(path.clone(), text);
                    self.publish_import_error()?;
                    self.publish_diagnostics(&path)?;
                }
            }
            "textDocument/didChange" => {
                if let Some((path, text)) = did_change_document(message) {
                    self.workspace.change_document(&path, text);
                    self.publish_import_error()?;
                    self.publish_diagnostics(&path)?;
                }
            }
            "textDocument/didClose" => {
                if let Some(path) = text_document_path(message) {
                    self.workspace.close_document(&path);
                    self.publish_diagnostics(&path)?;
                    self.send_notification(
                        "textDocument/publishDiagnostics",
                        &json!({
                            "uri": path_to_uri(&path),
                            "diagnostics": [],
                        }),
                    )?;
                }
            }
            "workspace/didChangeWatchedFiles" | "textDocument/didSave" => {
                self.workspace.refresh_disk_sources();
                if let Some(path) = self.workspace.open_document_paths().first() {
                    self.publish_import_error()?;
                    self.publish_diagnostics(path)?;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn publish_diagnostics(&mut self, path: &str) -> io::Result<()> {
        let mut diagnostics_by_path = BTreeMap::<String, Vec<LocatedDiagnostic>>::new();
        diagnostics_by_path.entry(path.to_string()).or_default();
        let mut paths = self.workspace.open_document_paths();
        if !paths.iter().any(|open| open == path) {
            paths.push(path.to_string());
        }
        for root in paths {
            diagnostics_by_path.entry(root.clone()).or_default();
            for diagnostic in self
                .workspace
                .located_full_diagnostics(&root)
                .unwrap_or_default()
            {
                let diagnostic_path = diagnostic
                    .source_path
                    .clone()
                    .unwrap_or_else(|| root.clone());
                let entries = diagnostics_by_path.entry(diagnostic_path).or_default();
                if !entries.contains(&diagnostic) {
                    entries.push(diagnostic);
                }
            }
        }
        let current_paths = diagnostics_by_path.keys().cloned().collect();
        for previous in &self.published_paths {
            diagnostics_by_path.entry(previous.clone()).or_default();
        }
        self.published_paths = current_paths;

        for (diagnostic_path, diagnostics) in diagnostics_by_path {
            let source = self
                .workspace
                .source_id_for_path(&diagnostic_path)
                .map(|source_id| self.workspace.database().source(source_id));
            let diagnostics = diagnostics
                .into_iter()
                .map(|diagnostic| {
                    lsp_diagnostic(
                        diagnostic,
                        source.as_ref().map(|source| source.text.as_str()),
                    )
                })
                .collect::<Vec<_>>();
            self.send_notification(
                "textDocument/publishDiagnostics",
                &json!({
                    "uri": path_to_uri(&diagnostic_path),
                    "diagnostics": diagnostics,
                }),
            )?;
        }
        Ok(())
    }

    fn publish_import_error(&mut self) -> io::Result<()> {
        let Some(message) = self.workspace.take_import_error() else {
            return Ok(());
        };
        self.send_notification(
            "window/logMessage",
            &json!({ "type": 1, "message": message }),
        )
    }

    fn respond(&mut self, id: Option<Value>, result: &Value) -> io::Result<()> {
        let Some(id) = id else {
            return Ok(());
        };
        self.write_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }))
    }

    fn send_notification(&mut self, method: &str, params: &Value) -> io::Result<()> {
        self.write_json(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
    }

    fn respond_error(&mut self, id: Option<Value>, code: i32, message: &str) -> io::Result<()> {
        let Some(id) = id else {
            return Ok(());
        };
        self.write_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message,
            },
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
                "save": true,
            },
            "hoverProvider": true,
            "definitionProvider": true,
            "referencesProvider": true,
            "renameProvider": true,
            "documentFormattingProvider": true,
            "completionProvider": {
                "triggerCharacters": ["."]
            },
            "signatureHelpProvider": {
                "triggerCharacters": ["(", ","]
            },
            "semanticTokensProvider": {
                "legend": {
                    "tokenTypes": ["type", "interface", "function", "variable"],
                    "tokenModifiers": []
                },
                "full": true
            },
            "inlayHintProvider": true,
            "codeActionProvider": true,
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

fn references_result(workspace: &LspWorkspace, message: &Value) -> Value {
    let Some((path, offset)) = path_and_offset(workspace, message) else {
        return json!([]);
    };
    let locations = workspace
        .references_at(&path, offset)
        .iter()
        .filter_map(|location| location_json(workspace, location))
        .collect::<Vec<_>>();
    json!(locations)
}

fn rename_result(workspace: &LspWorkspace, message: &Value) -> Option<Value> {
    let (path, offset) = path_and_offset(workspace, message)?;
    let new_name = message.get("params")?.get("newName")?.as_str()?;
    if !is_valid_identifier(new_name) {
        return None;
    }
    let mut changes = BTreeMap::<String, Vec<Value>>::new();
    for location in workspace.references_at(&path, offset) {
        let Some(source_path) = location.source_path.as_ref() else {
            continue;
        };
        let Some(source_id) = workspace.source_id_for_path(source_path) else {
            continue;
        };
        let source = workspace.database().source(source_id);
        changes
            .entry(path_to_uri(source_path))
            .or_default()
            .push(json!({
                "range": lsp_range_from_span(&source.text, location.span),
                "newText": new_name,
            }));
    }
    Some(json!({ "changes": changes }))
}

fn is_valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_ascii_alphabetic())
        && chars.all(|character| character == '_' || character.is_ascii_alphanumeric())
}

fn formatting_result(workspace: &LspWorkspace, message: &Value) -> Value {
    let Some(path) = text_document_path(message) else {
        return json!([]);
    };
    let Some(source_id) = workspace.source_id_for_path(&path) else {
        return json!([]);
    };
    let source = workspace.database().source(source_id);
    let Ok(formatted) = ysa_format::format_source(&source.text) else {
        return json!([]);
    };
    if formatted == source.text {
        return json!([]);
    }
    json!([{
        "range": lsp_range_from_span(
            &source.text,
            ysa_diagnostics::Span::new(0, source.text.len()),
        ),
        "newText": formatted,
    }])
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

fn signature_help_result(workspace: &LspWorkspace, message: &Value) -> Option<Value> {
    let (path, offset) = path_and_offset(workspace, message)?;
    let help = workspace.signature_help_at(&path, offset)?;
    Some(json!({
        "signatures": [{
            "label": help.label,
            "parameters": help.parameters.into_iter().map(|label| json!({ "label": label })).collect::<Vec<_>>(),
        }],
        "activeSignature": 0,
        "activeParameter": help.active_parameter,
    }))
}

fn semantic_tokens_result(workspace: &LspWorkspace, message: &Value) -> Value {
    let Some(path) = text_document_path(message) else {
        return json!({ "data": [] });
    };
    let Some(source_id) = workspace.source_id_for_path(&path) else {
        return json!({ "data": [] });
    };
    let source = workspace.database().source(source_id);
    let mut previous_line = 0usize;
    let mut previous_column = 0usize;
    let mut data = Vec::<usize>::new();
    for token in workspace.semantic_tokens(&path) {
        let start = line_column_for_offset(&source.text, token.span.start);
        let zero_line = start.line.saturating_sub(1);
        let zero_column = start.column.saturating_sub(1);
        let delta_line = zero_line.saturating_sub(previous_line);
        let delta_column = if delta_line == 0 {
            zero_column.saturating_sub(previous_column)
        } else {
            zero_column
        };
        data.extend([
            delta_line,
            delta_column,
            source.text[token.span.start..token.span.end]
                .encode_utf16()
                .count(),
            match token.kind {
                SemanticTokenKind::Type => 0,
                SemanticTokenKind::Interface => 1,
                SemanticTokenKind::Function => 2,
                SemanticTokenKind::Variable => 3,
            },
            0,
        ]);
        previous_line = zero_line;
        previous_column = zero_column;
    }
    json!({ "data": data })
}

fn inlay_hints_result(workspace: &LspWorkspace, message: &Value) -> Value {
    let Some(path) = text_document_path(message) else {
        return json!([]);
    };
    let Some(source_id) = workspace.source_id_for_path(&path) else {
        return json!([]);
    };
    let source = workspace.database().source(source_id);
    json!(
        workspace
            .inlay_hints(&path)
            .into_iter()
            .map(|hint| {
                let position = line_column_for_offset(&source.text, hint.position);
                json!({
                    "position": {
                        "line": position.line.saturating_sub(1),
                        "character": position.column.saturating_sub(1),
                    },
                    "label": hint.label,
                    "kind": 1,
                    "paddingLeft": true,
                })
            })
            .collect::<Vec<_>>()
    )
}

fn code_actions_result(workspace: &LspWorkspace, message: &Value) -> Value {
    let Some(path) = text_document_path(message) else {
        return json!([]);
    };
    let Some(source_id) = workspace.source_id_for_path(&path) else {
        return json!([]);
    };
    let source = workspace.database().source(source_id);
    let Some(range) = message.get("params").and_then(|params| params.get("range")) else {
        return json!([]);
    };
    let Some(start) = lsp_position_offset(&source.text, range.get("start")) else {
        return json!([]);
    };
    let Some(end) = lsp_position_offset(&source.text, range.get("end")) else {
        return json!([]);
    };
    json!(
        workspace
            .code_actions(&path, ysa_diagnostics::Span::new(start, end))
            .into_iter()
            .map(|action| json!({
                "title": action.title,
                "kind": "quickfix",
                "edit": {
                    "changes": {
                        path_to_uri(&path): [{
                            "range": lsp_range_from_span(&source.text, action.span),
                            "newText": action.new_text,
                        }]
                    }
                }
            }))
            .collect::<Vec<_>>()
    )
}

fn lsp_position_offset(text: &str, position: Option<&Value>) -> Option<usize> {
    let position = position?;
    let line = usize::try_from(position.get("line")?.as_u64()?).ok()?;
    let character = usize::try_from(position.get("character")?.as_u64()?).ok()?;
    Some(offset_for_lsp_position(text, line, character))
}

fn path_and_offset(workspace: &LspWorkspace, message: &Value) -> Option<(String, usize)> {
    let params = message.get("params")?;
    let path = uri_to_path(params.get("textDocument")?.get("uri")?.as_str()?)?;
    let position = params.get("position")?;
    let line = usize::try_from(position.get("line")?.as_u64()?).ok()?;
    let character = usize::try_from(position.get("character")?.as_u64()?).ok()?;
    let source_id = workspace.source_id_for_path(&path)?;
    let source = workspace.database().source(source_id);
    let offset = offset_for_lsp_position(&source.text, line, character);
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

fn lsp_diagnostic(diagnostic: LocatedDiagnostic, source: Option<&str>) -> Value {
    let range = diagnostic
        .span
        .and_then(|span| source.map(|source| lsp_range_from_span(source, span)))
        .unwrap_or_else(|| {
            diagnostic
                .range
                .map_or_else(zero_range, |range| lsp_range(&range))
        });
    json!({
        "range": range,
        "severity": severity_number(&diagnostic.severity),
        "source": "ysa",
        "message": diagnostic.message,
    })
}

fn lsp_range(range: &ysa_db::SourceRange) -> Value {
    json!({
        "start": lsp_position(&range.start),
        "end": lsp_position(&range.end),
    })
}

fn zero_range() -> Value {
    json!({
        "start": { "line": 0, "character": 0 },
        "end": { "line": 0, "character": 0 },
    })
}

fn lsp_position(position: &LineColumn) -> Value {
    json!({
        "line": position.line.saturating_sub(1),
        "character": position.column.saturating_sub(1),
    })
}

fn lsp_range_from_span(source: &str, span: ysa_diagnostics::Span) -> Value {
    let start = line_column_for_offset(source, span.start);
    let end = line_column_for_offset(source, span.end);
    json!({
        "start": lsp_position(&start),
        "end": lsp_position(&end),
    })
}

fn severity_number(severity: &Severity) -> u8 {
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
    let line_text = text[line_start..]
        .split_once('\n')
        .map_or(&text[line_start..], |(line, _)| line);
    let mut utf16_offset = 0usize;
    for (byte_offset, ch) in line_text.char_indices() {
        if utf16_offset >= character {
            return line_start + byte_offset;
        }
        utf16_offset += ch.len_utf16();
    }
    line_start + line_text.len()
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
            column += ch.len_utf16();
        }
    }
    LineColumn { line, column }
}

#[cfg(test)]
mod tests {
    mod policy;
    use std::fmt::Debug;

    use super::{LspServer, line_column_for_offset, offset_for_lsp_position, read_message};

    trait Required<T> {
        fn required(self) -> T;
    }

    impl<T> Required<T> for Option<T> {
        fn required(self) -> T {
            let Some(value) = self else {
                panic!("test expected a value");
            };
            value
        }
    }

    impl<T, E: Debug> Required<T> for Result<T, E> {
        fn required(self) -> T {
            match self {
                Ok(value) => value,
                Err(error) => panic!("test operation failed: {error:?}"),
            }
        }
    }

    #[test]
    fn reads_content_length_framed_messages() {
        let body = r#"{"jsonrpc":"2.0","method":"initialized"}"#;
        let input = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
        let mut input = input.as_bytes();
        let message = read_message(&mut input).required().required();
        assert_eq!(message["method"], "initialized");
    }

    #[test]
    fn lsp_position_maps_utf16_units_to_byte_offsets() {
        assert_eq!(offset_for_lsp_position("one\ntwo\n", 1, 2), 6);
        assert_eq!(offset_for_lsp_position("😀x", 0, 2), 4);
        assert_eq!(line_column_for_offset("😀x", 4).column, 3);
    }

    #[test]
    fn unknown_request_returns_method_not_found() {
        let request = r#"{"jsonrpc":"2.0","id":99,"method":"ysa/unknown","params":{}}"#;
        let input = format!("Content-Length: {}\r\n\r\n{}", request.len(), request);
        let mut output = Vec::new();

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let messages = framed_output_messages(&output);
        assert_eq!(response_with_id(&messages, 99)["error"]["code"], -32601);
    }

    #[test]
    fn initialize_request_returns_capabilities() {
        let request = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        let input = format!("Content-Length: {}\r\n\r\n{}", request.len(), request);
        let mut output = Vec::new();
        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();
        let response = String::from_utf8(output).required();
        assert!(response.contains("\"hoverProvider\":true"));
        assert!(response.contains("\"definitionProvider\":true"));
        assert!(response.contains("\"referencesProvider\":true"));
        assert!(response.contains("\"renameProvider\":true"));
        assert!(response.contains("\"documentFormattingProvider\":true"));
        assert!(response.contains("\"completionProvider\""));
        assert!(response.contains("\"signatureHelpProvider\""));
        assert!(response.contains("\"semanticTokensProvider\""));
        assert!(response.contains("\"inlayHintProvider\":true"));
        assert!(response.contains("\"codeActionProvider\":true"));
    }

    #[test]
    fn did_open_publishes_diagnostics() {
        let source = r"
            main :: proc () i64 {
                return true
            }
        ";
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
        assert!(response.contains("textDocument/publishDiagnostics"));
        assert!(response.contains("Return type mismatch."));
    }

    #[test]
    fn imported_diagnostics_are_published_for_their_own_document() {
        let mut server = LspServer::new(Vec::new()).required();
        server.workspace.open_document(
            "src/math.ysa".to_string(),
            "pub bad :: proc() i32 { return true }\n".to_string(),
        );
        server.workspace.open_document(
            "src/main.ysa".to_string(),
            r#"
                math :: @import("./math.ysa")
                main :: proc() i32 { return math.bad() }
            "#
            .to_string(),
        );

        server.publish_diagnostics("src/main.ysa").required();

        let mut output = server.writer.as_slice();
        let mut found_imported_diagnostic = false;
        while let Some(message) = read_message(&mut output).required() {
            if message["params"]["uri"] == "file://src/math.ysa"
                && message["params"]["diagnostics"]
                    .as_array()
                    .is_some_and(|diagnostics| {
                        diagnostics.iter().any(|diagnostic| {
                            diagnostic["message"]
                                .as_str()
                                .is_some_and(|message| message.contains("Return type mismatch."))
                        })
                    })
            {
                found_imported_diagnostic = true;
            }
        }
        assert!(found_imported_diagnostic);
    }

    #[test]
    fn did_open_incomplete_buffer_publishes_tolerant_diagnostics() {
        let source = "main :: proc() i32 {\n    value :: \n";
        let input = framed_messages([did_open_message("src/main.ysa", source)]);
        let mut output = Vec::new();

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
        assert!(response.contains("\"id\":4"));
        assert!(response.contains("\"uri\":\"file://src/main.ysa\""));
        assert!(response.contains("\"line\":1"));
        assert!(response.contains("\"character\":4"));
    }

    #[test]
    fn definition_response_finds_imported_member() {
        let main = "math :: @import(\"./math.ysa\")\n\nmain :: proc() i32 {\n    return math.answer()\n}\n";
        let math = "pub answer :: proc() i32 {\n    return 42\n}\n";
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
        assert!(response.contains("\"id\":5"));
        assert!(response.contains("\"uri\":\"file://src/math.ysa\""));
        assert!(response.contains("\"line\":0"), "{response}");
        assert!(response.contains("\"character\":4"), "{response}");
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
        assert!(response.contains("\"id\":8"));
        assert!(response.contains("\"uri\":\"file://src/main.ysa\""));
        assert!(response.contains("\"line\":10"), "{response}");
        assert!(response.contains("\"character\":18"), "{response}");
    }

    #[test]
    fn completion_response_lists_imported_module_members() {
        let main = "math :: @import(\"./math.ysa\")\n\nmain :: proc() i32 {\n    return math.answer()\n}\n";
        let math = "pub answer :: proc() i32 {\n    return 42\n}\n\npub amount :: 3\n";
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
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

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
        assert!(response.contains("\"id\":10"));
        assert!(response.contains("\"label\":\"inner\""));
        assert!(response.contains("\"label\":\"input\""));
    }

    #[test]
    fn completion_response_lists_builtins() {
        let source = "main :: proc() i32 {\n    value :: @imp\n    return 0\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 1, "character": 17 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
        assert!(response.contains("\"id\":11"));
        assert!(response.contains("\"label\":\"@import\""));
    }

    #[test]
    fn signature_help_reports_resolved_parameters_and_active_argument() {
        let source = "choose :: proc(left: i32, right: i64) bool {\n    return true\n}\nmain :: proc() bool {\n    return choose(1, 2)\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "textDocument/signatureHelp",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 4, "character": 21 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();
        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
        assert!(response.contains("\"id\":12"));
        assert!(response.contains("proc(left: i32, right: i64) bool"));
        assert!(response.contains("\"activeParameter\":1"));
    }

    #[test]
    fn semantic_tokens_response_uses_declared_legend_indices() {
        let source = "Count :: struct {}\nmain :: proc() Count { return Count.{} }\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "textDocument/semanticTokens/full",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();
        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
        assert!(response.contains("\"id\":13"));
        assert!(response.contains("\"data\":["));
    }

    #[test]
    fn inlay_hint_response_reports_inferred_binding_type() {
        let source = "main :: proc(input: i32) i32 {\n    copy :: input\n    return copy\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 14,
                "method": "textDocument/inlayHint",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 3, "character": 0 }
                    }
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();
        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
        assert!(response.contains("\"id\":14"));
        assert!(response.contains("\"label\":\": i32\""));
    }

    #[test]
    fn code_action_response_offers_try_for_error_union_guidance() {
        let source = "Failure :: error { bad, }\nparse :: proc() Failure!i32 { return Failure.bad }\nmain :: proc() Failure!i32 {\n    value : i32 = parse()\n    return value\n}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 15,
                "method": "textDocument/codeAction",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 5, "character": 1 }
                    },
                    "context": { "diagnostics": [] }
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();
        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let response = String::from_utf8(output).required();
        assert!(response.contains("\"id\":15"));
        assert!(response.contains("Propagate the error union with `try`"));
        assert!(response.contains("\"newText\":\"try \""));
    }

    #[test]
    fn std_vec_completion_preserves_the_element_type() {
        let source = r#"std :: @import("std")
main :: proc() i32 {
    raw :: @createAlloc(.c_alloc)
    list : mut std.vec.Vec(i32) = std.vec.Vec(i32).init(raw)
    list.append(42)
    return list.at(0)
}
"#;
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 30,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "position": { "line": 5, "character": 16 },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let messages = framed_output_messages(&output);
        let completion = &response_with_id(&messages, 30)["result"];
        assert!(
            completion
                .as_array()
                .required()
                .iter()
                .any(|item| item["label"] == "append"),
            "{completion}"
        );
        assert!(
            completion
                .as_array()
                .required()
                .iter()
                .any(|item| item["label"] == "storage" && item["detail"] == "[]mut i32"),
            "{completion}"
        );
        assert!(
            messages.iter().all(|message| {
                message["method"] != "textDocument/publishDiagnostics"
                    || message["params"]["diagnostics"]
                        .as_array()
                        .is_some_and(Vec::is_empty)
            }),
            "{messages:?}"
        );
    }

    #[test]
    fn references_and_rename_return_all_resolved_occurrences() {
        let source = "helper :: proc(value: i32) i32 { return value }\nmain :: proc() i32 {\n    return helper(1) + helper(2)\n}\n";
        let document = serde_json::json!({ "uri": "file://src/main.ysa" });
        let position = serde_json::json!({ "line": 2, "character": 11 });
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 31,
                "method": "textDocument/references",
                "params": { "textDocument": document, "position": position },
            })
            .to_string(),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 32,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": document,
                    "position": position,
                    "newName": "renamed",
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let messages = framed_output_messages(&output);
        assert_eq!(
            response_with_id(&messages, 31)["result"]
                .as_array()
                .required()
                .len(),
            3
        );
        let edits = &response_with_id(&messages, 32)["result"]["changes"]["file://src/main.ysa"];
        assert_eq!(edits.as_array().required().len(), 3);
        assert!(
            edits
                .as_array()
                .required()
                .iter()
                .all(|edit| edit["newText"] == "renamed")
        );
    }

    #[test]
    fn formatting_returns_a_whole_document_edit() {
        let source = "main::proc()i32{return 42}\n";
        let input = framed_messages([
            did_open_message("src/main.ysa", source),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 33,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": "file://src/main.ysa" },
                    "options": { "tabSize": 4, "insertSpaces": true },
                },
            })
            .to_string(),
        ]);
        let mut output = Vec::new();

        LspServer::new(&mut output)
            .required()
            .run(input.as_bytes())
            .required();

        let messages = framed_output_messages(&output);
        let edits = response_with_id(&messages, 33)["result"]
            .as_array()
            .required();
        assert_eq!(edits.len(), 1);
        assert_eq!(
            edits[0]["newText"],
            "main :: proc() i32 {\n    return 42\n}\n"
        );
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
        let mut framed = String::new();
        for message in messages {
            framed.push_str("Content-Length: ");
            framed.push_str(&message.len().to_string());
            framed.push_str("\r\n\r\n");
            framed.push_str(&message);
        }
        framed
    }

    fn framed_output_messages(mut output: &[u8]) -> Vec<serde_json::Value> {
        let mut messages = Vec::new();
        while let Some(message) = read_message(&mut output).required() {
            messages.push(message);
        }
        messages
    }

    fn response_with_id(messages: &[serde_json::Value], id: u64) -> &serde_json::Value {
        messages
            .iter()
            .find(|message| message["id"] == id)
            .required()
    }
}
