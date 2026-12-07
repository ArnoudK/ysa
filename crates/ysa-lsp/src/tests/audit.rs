use super::{LspServer, Required, framed_messages, framed_output_messages, response_with_id};
use crate::{line_column_for_offset, offset_for_lsp_position, path_to_uri, uri_to_path};
use serde_json::{Value, json};

#[test]
fn malformed_json_and_headers_report_parse_errors_and_allow_later_requests() {
    for malformed in [
        "Content-Length: 1\r\n\r\n{",
        "Content-Length: invalid\r\n\r\n",
    ] {
        let initialize = framed_messages([
            json!({"jsonrpc":"2.0", "id":1, "method":"initialize", "params":{}}).to_string(),
        ]);
        let input = format!("{malformed}{initialize}");
        let mut server = LspServer::new(Vec::new()).required();
        server.run(input.as_bytes()).required();
        let messages = framed_output_messages(&server.writer);
        assert_eq!(messages[0]["error"]["code"], -32700);
        assert_eq!(messages[0]["id"], Value::Null);
        assert!(response_with_id(&messages, 1).get("result").is_some());
    }
}

#[test]
fn shutdown_rejects_requests_and_ignores_document_notifications() {
    let input = framed_messages([
        json!({"jsonrpc":"2.0", "id":1, "method":"shutdown", "params":null}).to_string(),
        json!({"jsonrpc":"2.0", "id":2, "method":"initialize", "params":{}}).to_string(),
        json!({"jsonrpc":"2.0", "method":"textDocument/didOpen", "params":{"textDocument":{"uri":"file:///tmp/closed.ysa", "text":"broken source"}}}).to_string(),
        json!({"jsonrpc":"2.0", "method":"exit"}).to_string(),
    ]);
    let mut server = LspServer::new(Vec::new()).required();
    server.run(input.as_bytes()).required();
    let messages = framed_output_messages(&server.writer);
    assert_eq!(messages.len(), 2);
    assert_eq!(response_with_id(&messages, 2)["error"]["code"], -32600);
    assert!(server.workspace.open_document_paths().is_empty());
}

#[test]
fn exiting_without_shutdown_reports_failure() {
    let input = framed_messages([json!({"jsonrpc":"2.0", "method":"exit"}).to_string()]);
    let mut server = LspServer::new(Vec::new()).required();
    assert!(server.run(input.as_bytes()).is_err());
}

#[test]
fn file_uris_round_trip_reserved_characters_unicode_and_windows_drives() {
    for path in ["/tmp/space #?%é😀.ysa", "C:/users/name/space #?%é.ysa"] {
        let uri = path_to_uri(path);
        assert!(!uri.contains([' ', '#', '?', 'é', '😀']));
        assert_eq!(uri_to_path(&uri).as_deref(), Some(path));
    }
    assert_eq!(
        path_to_uri(r"C:\users\file.ysa"),
        "file:///C:/users/file.ysa"
    );
    assert_eq!(
        uri_to_path("file://localhost/tmp/main.ysa").as_deref(),
        Some("/tmp/main.ysa")
    );
    for uri in [
        "untitled:main.ysa",
        "https://host/main.ysa",
        "file://remote/main.ysa",
        "file:///tmp/%",
        "file:///tmp/%é",
        "file:///tmp/%FF",
        "file:///tmp/%00",
        "file:///tmp/file?query",
        "file:///tmp/file#fragment",
    ] {
        assert!(uri_to_path(uri).is_none(), "must reject {uri}");
    }
}

#[test]
fn invalid_utf8_offsets_are_clamped_to_a_character_boundary() {
    assert_eq!(line_column_for_offset("😀x", 1).column, 1);
    assert_eq!(line_column_for_offset("😀x", 3).column, 1);
    assert_eq!(line_column_for_offset("😀x", usize::MAX).column, 4);
}

#[test]
fn invalid_lsp_positions_clamp_to_the_document_or_character_boundary() {
    assert_eq!(offset_for_lsp_position("😀x", 0, 1), 0);
    assert_eq!(offset_for_lsp_position("😀x", 0, 2), 4);
    assert_eq!(offset_for_lsp_position("😀x", 5, 0), 5);
}
