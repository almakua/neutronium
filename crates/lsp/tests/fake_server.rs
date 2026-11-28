use std::{path::Path, time::Duration};

use futures::{StreamExt, executor::block_on};
use lsp::{
    Client, Encoding, Incoming, RequestError,
    sync::{DocSync, SyncKind},
    types::{Position, request::HoverRequest},
    uri,
};
use serde_json::{Value, json};

fn start() -> (Client, futures::channel::mpsc::UnboundedReceiver<Incoming>) {
    let exe = env!("CARGO_BIN_EXE_fake_lsp").to_string();
    Client::spawn("fake", &[exe], Path::new("/"), &[]).unwrap()
}

fn initialize(client: &Client) -> Value {
    block_on(client.request_raw(
        "initialize",
        json!({"capabilities": {"general": {"positionEncodings": ["utf-8", "utf-16"]}}}),
    ))
    .unwrap()
}

#[test]
fn negotiates_encoding_and_syncs_text() {
    let (client, mut events) = start();
    let result = initialize(&client);
    assert_eq!(result["capabilities"]["positionEncoding"], "utf-8");
    client.notify_raw("initialized", json!({}));

    let file = uri::from_path(Path::new("/tmp/fake/a.rs"));
    let text = "héllo\nwörld 😀 end\n";
    client.notify_raw(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": file, "languageId": "rust", "version": 0, "text": text}}),
    );
    // the scripted diagnostic arrives as a notification
    let first = block_on(events.next()).unwrap();
    match first {
        Incoming::Notification { method, params } => {
            assert_eq!(method, "textDocument/publishDiagnostics");
            assert_eq!(params["diagnostics"][0]["message"], "fake error");
        }
        other => panic!("unexpected {other:?}"),
    }

    let mut doc = DocSync::new(text, Encoding::Utf8, SyncKind::Incremental);
    let mut local = ropey::Rope::from_str(text);
    let batches: Vec<Vec<(std::ops::Range<usize>, String)>> = vec![
        vec![(1..2, "E".into()), (13..14, "😀😀".into())],
        vec![(0..0, "// c\n".into())],
    ];
    for batch in batches {
        for (r, t) in batch.iter().rev() {
            local.remove(r.clone());
            local.insert(r.start, t);
        }
        let changes = doc.apply(&batch);
        client.notify_raw(
            "textDocument/didChange",
            json!({"textDocument": {"uri": file, "version": doc.version}, "contentChanges": changes}),
        );
    }
    let answer =
        block_on(client.request_raw("fake/text", json!({"textDocument": {"uri": file}}))).unwrap();
    assert_eq!(answer["text"], local.to_string());
}

#[test]
fn typed_requests_and_cancellation() {
    let (client, _events) = start();
    initialize(&client);
    let file = uri::from_path(Path::new("/tmp/fake/a.rs"));
    // unknown methods answer null, decoded as None
    let hover = block_on(client.request::<HoverRequest>(lsp::types::HoverParams {
        text_document_position_params: lsp::types::TextDocumentPositionParams::new(
            lsp::types::TextDocumentIdentifier::new(file),
            Position::new(0, 0),
        ),
        work_done_progress_params: Default::default(),
    }))
    .unwrap();
    assert!(hover.is_none());

    // a request that is cancelled locally resolves as closed, later answers are ignored
    let slow = client.request_raw("fake/slow", json!({}));
    let id = slow.id;
    client.cancel(id);
    assert!(matches!(block_on(slow), Err(RequestError::Closed)));
    let again =
        block_on(client.request_raw("fake/text", json!({"textDocument": {"uri": "file:///x"}})));
    assert!(again.is_ok());
}

#[test]
fn server_requests_are_answered() {
    let (client, mut events) = start();
    initialize(&client);
    let pending = client.request_raw("fake/ask", json!({}));
    let request = block_on(events.next()).unwrap();
    let Incoming::Request { id, method, .. } = request else {
        panic!("expected a request")
    };
    assert_eq!(method, "workspace/configuration");
    client.respond(id, json!([{"answer": 42}]));
    assert_eq!(block_on(pending).unwrap(), json!([{"answer": 42}]));
}

#[test]
fn crash_fails_pending_and_reports_exit() {
    let (client, mut events) = start();
    initialize(&client);
    let pending = client.request_raw("fake/slow", json!({}));
    client.notify_raw("fake/crash", json!({}));
    // `fake/crash` is handled as a request method name, notifications reach it too
    assert!(matches!(block_on(pending), Err(RequestError::Closed)));
    loop {
        match block_on(events.next()) {
            Some(Incoming::Exited(code)) => {
                assert_eq!(code, Some(3));
                break;
            }
            Some(_) => {}
            None => panic!("no exit event"),
        }
    }
    assert!(client.is_closed());
    // requests on a dead client fail fast
    assert!(matches!(
        block_on(client.request_raw("x", json!({}))),
        Err(RequestError::Closed)
    ));
}

#[test]
fn graceful_shutdown_exits_the_process() {
    let (client, mut events) = start();
    initialize(&client);
    client.shutdown_blocking(Duration::from_secs(2));
    loop {
        match block_on(events.next()) {
            Some(Incoming::Exited(code)) => {
                assert_eq!(code, Some(0));
                break;
            }
            Some(_) => {}
            None => panic!("no exit event"),
        }
    }
}
