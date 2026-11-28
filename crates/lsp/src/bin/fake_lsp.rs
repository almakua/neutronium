// scripted language server for the tests: keeps document text, answers a few requests
use std::{
    collections::HashMap,
    io::{BufReader, stdin, stdout},
};

use lsp::{Encoding, framing, position::to_position, sync::apply_change};
use ropey::Rope;
use serde_json::{Value, json};

fn main() {
    let mut input = BufReader::new(stdin().lock());
    let mut out = stdout().lock();
    let mut docs: HashMap<String, Rope> = HashMap::new();
    let mut enc = Encoding::Utf16;
    let mut send = |v: Value| framing::write_message(&mut out, &v).unwrap();
    while let Ok(Some(msg)) = framing::read_message(&mut input) {
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let uri = params["textDocument"]["uri"]
            .as_str()
            .unwrap_or("")
            .to_string();
        match method {
            "initialize" => {
                let offered = params["capabilities"]["general"]["positionEncodings"].to_string();
                enc = if offered.contains("utf-8") {
                    Encoding::Utf8
                } else {
                    Encoding::Utf16
                };
                let kind = if enc == Encoding::Utf8 {
                    "utf-8"
                } else {
                    "utf-16"
                };
                send(
                    json!({"jsonrpc": "2.0", "id": id, "result": {"capabilities": {
                    "positionEncoding": kind,
                    "textDocumentSync": {"openClose": true, "change": 2, "save": {}},
                    "hoverProvider": true,
                    "completionProvider": {"triggerCharacters": ["."]}
                }, "serverInfo": {"name": "fake"}}}),
                );
            }
            "textDocument/didOpen" => {
                let text = params["textDocument"]["text"].as_str().unwrap_or("");
                docs.insert(uri.clone(), Rope::from_str(text));
                // a diagnostic over the first char
                send(
                    json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
                    "uri": uri, "diagnostics": [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "severity": 1, "message": "fake error"}]}}),
                );
            }
            "textDocument/didChange" => {
                let changes: Vec<lsp::types::TextDocumentContentChangeEvent> =
                    serde_json::from_value(params["contentChanges"].clone()).unwrap();
                if let Some(doc) = docs.get_mut(&uri) {
                    for change in &changes {
                        apply_change(doc, change, enc);
                    }
                }
            }
            "textDocument/didClose" => {
                docs.remove(&uri);
            }
            // the document as the server sees it, and where its end is
            "fake/text" => {
                let doc = docs.get(&uri).cloned().unwrap_or_default();
                let end = to_position(&doc, doc.len_chars(), enc);
                send(
                    json!({"jsonrpc": "2.0", "id": id, "result": {"text": doc.to_string(), "end": end}}),
                );
            }
            // asks the client for configuration, then answers with what came back
            "fake/ask" => {
                send(
                    json!({"jsonrpc": "2.0", "id": 9000, "method": "workspace/configuration", "params": {"items": [{"section": "fake"}]}}),
                );
                let reply = framing::read_message(&mut input).unwrap().unwrap();
                send(json!({"jsonrpc": "2.0", "id": id, "result": reply["result"]}));
            }
            "fake/slow" => {
                // never answered, used for cancellation
            }
            "fake/crash" => std::process::exit(3),
            "shutdown" => send(json!({"jsonrpc": "2.0", "id": id, "result": null})),
            "exit" => std::process::exit(0),
            _ => {
                if let Some(id) = id {
                    send(json!({"jsonrpc": "2.0", "id": id, "result": null}));
                }
            }
        }
    }
}
