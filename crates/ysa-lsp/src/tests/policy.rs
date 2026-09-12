use super::{LspServer, Required, framed_output_messages};
use serde_json::json;
use std::{
    error::Error,
    fmt::Write as _,
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn source_watching_registers_and_reports_client_rejections() -> Result<(), Box<dyn Error>> {
    let messages = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}}}),
        json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
        json!({"jsonrpc": "2.0", "id": "ysa-source-watch", "error": {"code": -32601, "message": "watching rejected"}}),
    ];
    let mut input = String::new();
    for message in &messages {
        let body = message.to_string();
        write!(&mut input, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    }
    let mut server = LspServer::new(Vec::new())?;
    server.run(input.as_bytes())?;
    let messages = framed_output_messages(&server.writer);
    assert!(messages.iter().any(|message| {
        message["method"] == "window/showMessage"
            && message["params"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("watching rejected"))
    }));
    let registration = messages
        .iter()
        .find(|message| message["method"] == "client/registerCapability")
        .required();
    assert_eq!(
        registration["params"]["registrations"][0]["registerOptions"]["watchers"][0]["globPattern"],
        "**/*.ysa"
    );
    Ok(())
}

#[test]
fn build_edits_republish_source_diagnostics_and_clear_stale_errors() -> Result<(), Box<dyn Error>> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let directory =
        std::env::temp_dir().join(format!("ysa-lsp-policy-{}-{nonce}", std::process::id()));
    fs::create_dir_all(directory.join("src"))?;
    let main = directory
        .join("src/main.ysa")
        .to_string_lossy()
        .into_owned();
    let script_path = directory.join("build.ysa").to_string_lossy().into_owned();
    let script = "std :: @import(\"std\")\nbuild :: comptime proc(config: std.build.Config) std.build.Graph { return std.build.Graph.{name: \"app\", checks: std.build.Checks.{forbid_recursion: true}} }";
    fs::write(&script_path, script)?;
    let mut server = LspServer::new(Vec::new())?;
    server
        .workspace
        .open_document(&main, "main :: proc() i32 { return main() }");
    server.publish_diagnostics(&main)?;
    assert!(String::from_utf8_lossy(&server.writer).contains("recursive cycle"));
    server.writer.clear();
    server.handle_document_message("textDocument/didChange", &json!({"params": {"textDocument": {"uri": format!("file://{script_path}")}, "contentChanges": [{"text": script.replace("true", "false")}]}}))?;
    let messages = framed_output_messages(&server.writer);
    let main_diagnostics = messages
        .iter()
        .find(|message| message["params"]["uri"] == format!("file://{main}"))
        .required();
    assert_eq!(main_diagnostics["params"]["diagnostics"], json!([]));
    server.writer.clear();
    server.handle_document_message("textDocument/didChange", &json!({"params": {"textDocument": {"uri": format!("file://{script_path}")}, "contentChanges": [{"text": script.replace("true", "1")}]}}))?;
    assert!(String::from_utf8_lossy(&server.writer).contains("must be a bool"));
    fs::remove_dir_all(directory)?;
    Ok(())
}
