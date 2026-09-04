//! Process-level JSON-RPC checks for the built-in language server.

use std::{
    error::Error,
    io::{self, Write},
    process::{Command, Stdio},
    str,
};

use serde_json::{Value, json};

#[test]
fn lsp_stdio_serves_editor_requests() -> Result<(), Box<dyn Error>> {
    let uri = "file:///tmp/ysa-lsp-stdio-test.ysa";
    let source = "main :: proc() i32 {\n    value :: 42\n    return value\n}\n";
    let typing_source = "main :: proc(input: i32) i32 {\n    inner :: 2\n    return in\n}\n";
    let changed_source = "main :: proc() i32 {\n    return true\n}\n";
    let messages = requests(uri, source, typing_source, changed_source);

    let mut child = Command::new(env!("CARGO_BIN_EXE_ysa"))
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("LSP process has no standard input"))?;
    for message in messages {
        write_message(&mut stdin, &message)?;
    }
    drop(stdin);

    let output = child.wait_with_output()?;
    assert!(
        output.status.success(),
        "LSP process failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty(), "LSP wrote to standard error");

    let responses = read_messages(&output.stdout)?;
    let initialize = response(&responses, 1)?;
    assert_eq!(initialize["result"]["serverInfo"]["name"], "ysa");
    assert_eq!(initialize["result"]["capabilities"]["hoverProvider"], true);

    let hover = response(&responses, 2)?;
    let hover_text = hover["result"]["contents"]["value"]
        .as_str()
        .ok_or_else(|| io::Error::other("hover response has no text"))?;
    assert!(hover_text.contains("type: i32"), "{hover_text}");
    assert!(hover_text.contains("value: 42"), "{hover_text}");

    let completion = response(&responses, 3)?;
    assert!(completion["result"].as_array().is_some_and(|items| {
        items.iter().any(|item| item["label"] == "inner")
            && items.iter().any(|item| item["label"] == "input")
    }));

    assert!(responses.iter().any(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == uri
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| {
                    diagnostics.iter().any(|diagnostic| {
                        diagnostic["message"]
                            .as_str()
                            .is_some_and(|message| message.contains("Return type mismatch."))
                    })
                })
    }));
    assert_eq!(response(&responses, 4)?["result"], Value::Null);
    Ok(())
}

fn requests(uri: &str, source: &str, typing_source: &str, changed_source: &str) -> [Value; 9] {
    [
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {},
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "initialized",
            "params": {},
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": uri,
                    "languageId": "ysa",
                    "version": 1,
                    "text": source,
                },
            },
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/hover",
            "params": {
                "textDocument": { "uri": uri },
                "position": { "line": 2, "character": 11 },
            },
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri, "version": 2 },
                "contentChanges": [{ "text": typing_source }],
            },
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/completion",
            "params": {
                "textDocument": { "uri": uri },
                "position": { "line": 2, "character": 13 },
            },
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri, "version": 3 },
                "contentChanges": [{ "text": changed_source }],
            },
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "shutdown",
            "params": null,
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "exit",
            "params": null,
        }),
    ]
}

fn write_message(writer: &mut impl Write, message: &Value) -> Result<(), Box<dyn Error>> {
    let body = serde_json::to_vec(message)?;
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    Ok(())
}

fn read_messages(mut input: &[u8]) -> Result<Vec<Value>, Box<dyn Error>> {
    let mut messages = Vec::new();
    while !input.is_empty() {
        let header_end = input
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .ok_or_else(|| io::Error::other("LSP response has no header terminator"))?;
        let headers = str::from_utf8(&input[..header_end])?;
        let content_length = headers
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length:"))
            .ok_or_else(|| io::Error::other("LSP response has no Content-Length header"))?
            .trim()
            .parse::<usize>()?;
        input = &input[header_end + 4..];
        if input.len() < content_length {
            return Err(io::Error::other("LSP response body is incomplete").into());
        }
        messages.push(serde_json::from_slice(&input[..content_length])?);
        input = &input[content_length..];
    }
    Ok(messages)
}

fn response(messages: &[Value], id: u64) -> Result<&Value, Box<dyn Error>> {
    messages
        .iter()
        .find(|message| message["id"] == id)
        .ok_or_else(|| io::Error::other(format!("missing LSP response `{id}`")).into())
}
