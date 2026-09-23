use super::{LspServer, Required, framed_output_messages};
use serde_json::json;
use std::{
    error::Error,
    fmt::Write as _,
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn build_edits_republish_policy_diagnostics_and_clear_stale_errors() -> Result<(), Box<dyn Error>> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let directory =
        std::env::temp_dir().join(format!("ysa-lsp-policy-{}-{nonce}", std::process::id()));
    fs::create_dir_all(directory.join("src"))?;
    let main = directory
        .join("src/main.ysa")
        .to_string_lossy()
        .into_owned();
    let build = directory.join("build.ysa").to_string_lossy().into_owned();
    let script = "std :: @import(\"std\")\nbuild :: comptime proc(config: std.build.Config) std.build.Graph { graph : mut std.build.Graph = std.build.graph(\"app\", config) graph.checks.forbid_recursion = true graph.checks.require_fixed_width_integers = true graph.checks.max_nesting = Some(1) return graph }";
    let source =
        "main :: proc() i32 { value : usize = 0 while false { while false {} } return main() }";
    fs::write(&build, script)?;
    let mut server = LspServer::new(Vec::new())?;
    server.workspace.open_document(&main, source);
    server.publish_diagnostics(&main)?;
    let messages = framed_output_messages(&server.writer);
    let publication = messages
        .iter()
        .find(|message| message["params"]["uri"] == format!("file://{main}"))
        .required();
    let diagnostics = publication["params"]["diagnostics"].as_array().required();
    assert_eq!(diagnostics.len(), 3, "{diagnostics:?}");
    assert!(
        diagnostics
            .iter()
            .any(|d| d["message"].as_str().required().contains("recursive cycle")),
        "{diagnostics:?}"
    );
    let nesting = diagnostics
        .iter()
        .find(|d| {
            d["message"]
                .as_str()
                .required()
                .contains("checks.max_nesting")
        })
        .required();
    let start = source.rfind("while").required();
    assert_eq!(
        nesting["range"],
        json!({"start": {"line": 0, "character": start}, "end": {"line": 0, "character": start + 5}})
    );
    let integer = diagnostics
        .iter()
        .find(|d| {
            d["message"]
                .as_str()
                .required()
                .contains("checks.require_fixed_width_integers")
        })
        .required();
    let start = source.find("usize").required();
    assert_eq!(
        integer["range"],
        json!({"start": {"line": 0, "character": start}, "end": {"line": 0, "character": start + 5}})
    );
    server.writer.clear();
    server.handle_document_message("textDocument/didChange", &json!({"params": {"textDocument": {"uri": format!("file://{build}")}, "contentChanges": [{"text": script.replace("true", "false").replace("Some(1)", "Some(2)")}]}}))?;
    let messages = framed_output_messages(&server.writer);
    let publication = messages
        .iter()
        .find(|message| message["params"]["uri"] == format!("file://{main}"))
        .required();
    assert_eq!(publication["params"]["diagnostics"], json!([]));
    server.writer.clear();
    server.handle_document_message("textDocument/didChange", &json!({"params": {"textDocument": {"uri": format!("file://{build}")}, "contentChanges": [{"text": script.replace("true", "1")}]}}))?;
    assert!(String::from_utf8_lossy(&server.writer).contains("bool"));
    // Language errors remain active after all build checks are removed.
    server.workspace.change_document(&build, "std :: @import(\"std\")\nbuild :: comptime proc(config: std.build.Config) std.build.Graph { return std.build.graph(\"app\", config) }");
    let shadowed = "main :: proc() void { value :: 1 value :: 2 }";
    server.writer.clear();
    server.handle_document_message("textDocument/didChange", &json!({"params": {"textDocument": {"uri": format!("file://{main}")}, "contentChanges": [{"text": shadowed}]}}))?;
    let messages = framed_output_messages(&server.writer);
    let publication = messages
        .iter()
        .find(|message| message["params"]["uri"] == format!("file://{main}"))
        .required();
    let diagnostics = publication["params"]["diagnostics"].as_array().required();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(
        diagnostics[0]["message"]
            .as_str()
            .required()
            .contains("`value` shadows a declaration at 1:23")
    );
    assert_eq!(diagnostics[0]["severity"], 1);
    let start = shadowed.rfind("value").required();
    assert_eq!(
        diagnostics[0]["range"],
        json!({"start": {"line": 0, "character": start}, "end": {"line": 0, "character": start + 5}})
    );
    fs::remove_dir_all(directory)?;
    Ok(())
}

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
