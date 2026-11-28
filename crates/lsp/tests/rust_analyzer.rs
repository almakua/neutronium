// end to end against a real rust-analyzer, skipped when it is not installed
use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use futures::{StreamExt, executor::block_on};
use lsp::{
    Client, Encoding, Incoming,
    completion::insertion,
    edit::apply_to_string,
    registry,
    sync::{DocSync, SyncKind},
    types::{
        CompletionItem, CompletionResponse, GotoDefinitionResponse, Position,
        PrepareRenameResponse, TextEdit, WorkspaceEdit,
    },
    uri,
};
use serde_json::{Value, json};

const LIB: &str = "pub struct Counter {\n    value: u32,\n}\n\nimpl Counter {\n    pub fn new() -> Self {\n        Counter { value: 0 }\n    }\n\n    pub fn bump(&mut self) -> u32 {\n        self.value += 1;\n        self.value\n    }\n}\n\npub fn run() -> u32 {\n    let mut c = Counter::new();\n    c.bump();\n    let wrong: i32 = \"oops\";\n    c.bump()\n}\n";

// asks until the server stops answering ContentModified or the time is up
fn ask(client: &Client, method: &str, params: Value) -> Value {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let pending = client.request_raw(method, params.clone());
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(30));
            let _ = tx.send(());
        });
        let result = block_on(futures::future::select(pending, rx));
        match result {
            futures::future::Either::Left((Ok(v), _)) => return v,
            futures::future::Either::Left((Err(e), _))
                if e.is_benign() && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(500));
            }
            futures::future::Either::Left((Err(e), _)) => panic!("{method} failed: {e}"),
            futures::future::Either::Right(_) => panic!("{method} timed out"),
        }
    }
}

#[test]
fn diagnostics_completion_definition_and_rename() {
    let Some(ra) = registry::which("rust-analyzer") else {
        eprintln!("rust-analyzer not found, skipping");
        return;
    };
    // a probe: the rustup proxy exists even when the component is missing
    if std::process::Command::new(&ra)
        .arg("--version")
        .output()
        .is_ok_and(|o| !o.status.success())
    {
        eprintln!("rust-analyzer not installed, skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("neu-ra-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(dir.join("src/lib.rs"), LIB).unwrap();
    let dir = fs::canonicalize(&dir).unwrap();
    let file = dir.join("src/lib.rs");
    let file_uri = uri::from_path(&file);

    let (client, mut events) = Client::spawn(
        "rust-analyzer",
        &[ra.to_string_lossy().into_owned()],
        &dir,
        &[],
    )
    .unwrap();
    let diagnostics: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = diagnostics.clone();
    let answer = client.clone();
    std::thread::spawn(move || {
        while let Some(event) = block_on(events.next()) {
            match event {
                Incoming::Request { id, method, .. } => {
                    let result = if method == "workspace/configuration" {
                        json!([null])
                    } else {
                        Value::Null
                    };
                    answer.respond(id, result);
                }
                Incoming::Notification { method, params }
                    if method == "textDocument/publishDiagnostics" =>
                {
                    if let Some(list) = params["diagnostics"].as_array() {
                        *seen.lock().unwrap() = list.clone();
                    }
                }
                _ => {}
            }
        }
    });

    let init = ask(
        &client,
        "initialize",
        json!({
            "processId": std::process::id(),
            "rootUri": uri::from_path(&dir),
            "workspaceFolders": [{"uri": uri::from_path(&dir), "name": "fixture"}],
            "capabilities": {
                "general": {"positionEncodings": ["utf-8", "utf-16"]},
                "window": {"workDoneProgress": true},
                "workspace": {"configuration": true, "workspaceFolders": true},
                "textDocument": {
                    "completion": {"completionItem": {"snippetSupport": true}},
                    "rename": {"prepareSupport": true},
                    "publishDiagnostics": {}
                }
            }
        }),
    );
    let enc = Encoding::from_kind(
        init["capabilities"]["positionEncoding"]
            .as_str()
            .map(|s| lsp::types::PositionEncodingKind::from(s.to_string()))
            .as_ref(),
    );
    client.notify_raw("initialized", json!({}));
    client.notify_raw(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": file_uri, "languageId": "rust", "version": 0, "text": LIB}}),
    );

    // diagnostics: the type mismatch on the `wrong` line (18)
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let list = diagnostics.lock().unwrap().clone();
        if list
            .iter()
            .any(|d| d["severity"] == 1 && d["range"]["start"]["line"] == 18)
        {
            break;
        }
        assert!(Instant::now() < deadline, "no diagnostics, got {list:?}");
        std::thread::sleep(Duration::from_millis(200));
    }

    // go to definition of `bump` in `c.bump()` on line 17
    let at = Position::new(17, 6);
    let def = ask(
        &client,
        "textDocument/definition",
        json!({"textDocument": {"uri": file_uri}, "position": at}),
    );
    let def: GotoDefinitionResponse = serde_json::from_value(def).unwrap();
    let line = match def {
        GotoDefinitionResponse::Scalar(l) => l.range.start.line,
        GotoDefinitionResponse::Array(v) => v[0].range.start.line,
        GotoDefinitionResponse::Link(v) => v[0].target_selection_range.start.line,
    };
    assert_eq!(line, 9);

    // completion after typing `c.bu` through incremental sync
    let mut sync = DocSync::new(LIB, enc, SyncKind::Incremental);
    let typed = LIB.replace("    c.bump()\n}", "    c.bu\n}");
    let start =
        LIB.chars().count() - "    c.bump()\n}\n".chars().count() + "    c.bu".chars().count();
    let edits = vec![(start..start + 4, String::new())];
    let changes = sync.apply(&edits);
    client.notify_raw(
        "textDocument/didChange",
        json!({"textDocument": {"uri": file_uri, "version": 1}, "contentChanges": changes}),
    );
    assert_eq!(sync.text(), typed);
    let comp = ask(
        &client,
        "textDocument/completion",
        json!({"textDocument": {"uri": file_uri}, "position": Position::new(19, 8)}),
    );
    let items: Vec<CompletionItem> =
        match serde_json::from_value::<CompletionResponse>(comp).unwrap() {
            CompletionResponse::Array(v) => v,
            CompletionResponse::List(l) => l.items,
        };
    let bump = items
        .iter()
        .find(|i| i.label.starts_with("bump"))
        .expect("bump in completions");
    let ins = insertion(bump, sync.rope(), start, enc);
    assert!(ins.text.starts_with("bump"), "{ins:?}");

    // rename `bump` back in the original text: three occurrences
    client.notify_raw(
        "textDocument/didChange",
        json!({"textDocument": {"uri": file_uri, "version": 2}, "contentChanges": [{"text": LIB}]}),
    );
    let prep = ask(
        &client,
        "textDocument/prepareRename",
        json!({"textDocument": {"uri": file_uri}, "position": at}),
    );
    let prep: PrepareRenameResponse = serde_json::from_value(prep).unwrap();
    assert!(matches!(
        prep,
        PrepareRenameResponse::Range(_) | PrepareRenameResponse::RangeWithPlaceholder { .. }
    ));
    let edit = ask(
        &client,
        "textDocument/rename",
        json!({"textDocument": {"uri": file_uri}, "position": at, "newName": "advance"}),
    );
    let edit: WorkspaceEdit = serde_json::from_value(edit).unwrap();
    let changes = lsp::edit::changes(&edit);
    let edits: Vec<TextEdit> = match &changes[0] {
        lsp::edit::Change::Edit { edits, .. } => edits.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(edits.len(), 3);
    let renamed = apply_to_string(LIB, &edits, enc);
    assert_eq!(renamed.matches("advance").count(), 3);
    assert_eq!(renamed.matches("bump").count(), 0);

    client.shutdown_blocking(Duration::from_secs(5));
    let _ = Path::new(&dir);
    let _ = fs::remove_dir_all(&dir);
}
