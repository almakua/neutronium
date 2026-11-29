use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use futures::{FutureExt, StreamExt, select_biased};
use gpui::{
    App, AppContext, AsyncApp, Context, Entity, EntityId, EventEmitter, Global, Subscription, Task,
    WeakEntity,
};
use lsp::{
    Client, Encoding, Incoming, Pending, RequestError,
    edit::{Change, apply_to_string, changes, to_char_edits},
    registry::{self, Lang, Override},
    restart::Backoff,
    sync::{DocSync, SyncKind},
    types::{
        self, Diagnostic, InitializeParams, InitializeResult, PublishDiagnosticsParams,
        ServerCapabilities, WorkspaceEdit,
        notification::{
            DidChangeTextDocument, DidChangeWatchedFiles, DidCloseTextDocument,
            DidOpenTextDocument, DidSaveTextDocument, Initialized,
        },
        request::Initialize,
    },
};
use serde_json::{Value, json};

use super::diagnostics::{Diag, Severity, resolve_diagnostics};
use super::testrow::{TEST_SOURCE, TestFailure, encode, follow_edits};
use crate::{
    Buffer, BufferEvent,
    change::{Bias, transform_offset},
};

pub type ServerKey = (&'static str, PathBuf);

// the key task problems are stored under, next to the ones of servers
fn task_key() -> ServerKey {
    ("task", PathBuf::new())
}

// the key failed tests are stored under
fn test_key() -> ServerKey {
    ("test", PathBuf::new())
}

// the key of files followed without a server
fn serverless_key() -> ServerKey {
    ("", PathBuf::new())
}

// a problem found in the output of a task: 1 based line and column, `len` chars to underline
#[derive(Clone, Debug, PartialEq)]
pub struct TaskProblem {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
    pub len: usize,
    pub severity: Severity,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerState {
    Starting,
    Ready,
    // waiting to start again after a crash, 1 based attempt
    Restarting(usize),
    Failed,
}

#[derive(Clone, Debug)]
pub struct ServerStatus {
    pub name: String,
    pub state: ServerState,
    // what the server says it is busy with
    pub busy: Option<String>,
}

// a place to jump to: 1 based line and column, `len` chars to select
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
    pub len: usize,
}

#[derive(Clone)]
pub struct PickerItem {
    pub label: String,
    pub detail: Option<String>,
    // right aligned, like a kind or a key
    pub hint: Option<String>,
    pub accept: Rc<dyn Fn(&mut App)>,
}

pub type FetchItems = Rc<dyn Fn(String, &mut App) -> Task<Vec<PickerItem>>>;

#[derive(Clone)]
pub enum PickerSource {
    Static(Vec<PickerItem>),
    // rows depend on the query, asked again on every change
    Dynamic(FetchItems),
}

#[derive(Clone)]
pub struct PickerSpec {
    pub placeholder: String,
    pub source: PickerSource,
}

pub enum LspEvent {
    DiagnosticsChanged,
    StatusChanged,
    Notice { text: String, error: bool },
    Navigate { from: Option<Target>, to: Target },
    ShowPicker(PickerSpec),
    // the server wants its inlay hints asked for again
    InlayRefresh,
}

impl EventEmitter<LspEvent> for LspStore {}

struct Server {
    name: String,
    state: ServerState,
    client: Option<Client>,
    caps: Rc<ServerCapabilities>,
    enc: Encoding,
    sync: SyncKind,
    save_text: bool,
    backoff: Backoff,
    started: Option<Instant>,
    generation: u64,
    progress: Vec<(String, String)>,
    watched_files: bool,
    command: Vec<String>,
    over: Option<Override>,
    root: PathBuf,
    // the roots this server works on, several when it accepts workspace folders
    folders: Vec<PathBuf>,
    // it announced support for `workspace/didChangeWorkspaceFolders`
    shared: bool,
    _events: Option<Task<()>>,
    _restart: Option<Task<()>>,
}

struct Doc {
    buffer: WeakEntity<Buffer>,
    path: PathBuf,
    lang: Lang,
    key: ServerKey,
    sync: Option<DocSync>,
    diags: Vec<Diag>,
    _subscriptions: Vec<Subscription>,
}

// what editors need to talk to the server of a buffer
#[derive(Clone)]
pub struct ServerHandle {
    pub client: Client,
    pub caps: Rc<ServerCapabilities>,
    pub enc: Encoding,
    pub key: ServerKey,
    pub lang: Lang,
    pub path: PathBuf,
}

pub struct LspStore {
    // the roots of every window, by the entity of the window's root view
    window_roots: HashMap<EntityId, Vec<PathBuf>>,
    servers: HashMap<ServerKey, Server>,
    docs: HashMap<EntityId, Doc>,
    raw_diags: HashMap<PathBuf, HashMap<ServerKey, Vec<Diagnostic>>>,
    // files that hold problems found in task output
    task_paths: HashSet<PathBuf>,
    // failed tests of the last runs, they follow edits of their file
    test_failures: Vec<TestFailure>,
    noticed: HashSet<&'static str>,
    pub diag_generation: u64,
    quitting: bool,
}

struct GlobalStore(Entity<LspStore>);

impl Global for GlobalStore {}

// creates the store and makes servers shut down when the app quits
pub fn init_store(cx: &mut App) {
    if cx.has_global::<GlobalStore>() {
        return;
    }
    let store = cx.new(|_| LspStore::new());
    cx.set_global(GlobalStore(store.clone()));
    cx.on_app_quit(move |cx| {
        store.update(cx, |store, _| store.shutdown());
        async {}
    })
    .detach();
    super::actions::init(cx);
}

// waits for the answer, cancels it and gives up after `limit`
pub async fn timed<T>(
    cx: &AsyncApp,
    client: &Client,
    pending: Pending<T>,
    limit: Duration,
) -> Option<Result<T, RequestError>> {
    let id = pending.id;
    let mut timer = cx.background_executor().timer(limit).fuse();
    let mut answer = pending.fuse();
    select_biased! {
        result = answer => Some(result),
        _ = timer => {
            client.cancel(id);
            None
        }
    }
}

pub fn language_name(key: &str) -> &'static str {
    match key {
        "rust" => "Rust",
        "python" => "Python",
        "typescript" => "TypeScript",
        "go" => "Go",
        "bash" => "Bash",
        "toml" => "TOML",
        "json" => "JSON",
        "markdown" => "Markdown",
        _ => "this language",
    }
}

fn override_for(key: &str, cx: &App) -> Option<Override> {
    let config = cx.try_global::<theme::Config>()?;
    let lsp = config.lsp.get(key)?;
    let json = |v: &toml::Value| serde_json::to_value(v).ok();
    Some(Override {
        command: lsp.command.clone(),
        initialization_options: lsp.initialization_options.as_ref().and_then(json),
        settings: lsp.settings.as_ref().and_then(json),
        format_on_save: lsp.format_on_save,
        enabled: lsp.enabled,
    })
}

fn client_capabilities() -> Value {
    let markup = json!(["markdown", "plaintext"]);
    let kinds = |list: &[&str]| json!({ "valueSet": list });
    json!({
        "general": {"positionEncodings": ["utf-8", "utf-16", "utf-32"]},
        "window": {"workDoneProgress": true, "showMessage": {}},
        "workspace": {
            "applyEdit": true,
            "workspaceEdit": {"documentChanges": true, "resourceOperations": ["create", "rename", "delete"]},
            "configuration": true,
            "workspaceFolders": true,
            "didChangeWatchedFiles": {"dynamicRegistration": true},
            "symbol": {"symbolKind": {"valueSet": (1..=26).collect::<Vec<_>>()}},
            "inlayHint": {"refreshSupport": true},
            "executeCommand": {"dynamicRegistration": false}
        },
        "textDocument": {
            "synchronization": {"didSave": true},
            "publishDiagnostics": {"versionSupport": false, "tagSupport": {"valueSet": [1, 2]}},
            "completion": {
                "contextSupport": true,
                "completionItem": {
                    "snippetSupport": true,
                    "documentationFormat": markup,
                    "resolveSupport": {"properties": ["documentation", "detail", "additionalTextEdits"]},
                    "labelDetailsSupport": true,
                    "insertReplaceSupport": true,
                    "deprecatedSupport": true
                },
                "completionItemKind": {"valueSet": (1..=25).collect::<Vec<_>>()}
            },
            "hover": {"contentFormat": markup},
            "signatureHelp": {
                "contextSupport": true,
                "signatureInformation": {
                    "documentationFormat": markup,
                    "parameterInformation": {"labelOffsetSupport": true},
                    "activeParameterSupport": true
                }
            },
            "definition": {"linkSupport": false},
            "typeDefinition": {"linkSupport": false},
            "implementation": {"linkSupport": false},
            "references": {},
            "documentSymbol": {"hierarchicalDocumentSymbolSupport": true, "symbolKind": {"valueSet": (1..=26).collect::<Vec<_>>()}},
            "codeAction": {
                "isPreferredSupport": true,
                "disabledSupport": true,
                "resolveSupport": {"properties": ["edit"]},
                "dataSupport": true,
                "codeActionLiteralSupport": {"codeActionKind": kinds(&["", "quickfix", "refactor", "refactor.extract", "refactor.inline", "refactor.rewrite", "source", "source.organizeImports"])}
            },
            "formatting": {},
            "rangeFormatting": {},
            "rename": {"prepareSupport": true},
            "inlayHint": {"resolveSupport": {"properties": ["tooltip"]}}
        }
    })
}

impl LspStore {
    fn new() -> Self {
        Self {
            window_roots: HashMap::new(),
            servers: HashMap::new(),
            docs: HashMap::new(),
            raw_diags: HashMap::new(),
            task_paths: HashSet::new(),
            test_failures: Vec::new(),
            noticed: HashSet::new(),
            diag_generation: 0,
            quitting: false,
        }
    }

    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalStore>().map(|g| g.0.clone())
    }

    // every root of every window
    fn all_roots(&self) -> Vec<PathBuf> {
        let mut all = Vec::new();
        for roots in self.window_roots.values() {
            for root in roots {
                if !all.contains(root) {
                    all.push(root.clone());
                }
            }
        }
        all
    }

    // a window's roots changed. A server loses the roots that left every window: it hears
    // about it when it takes folders, and goes away when it has none and no file open
    pub fn set_roots(&mut self, owner: EntityId, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
        let before = self.window_roots.remove(&owner).unwrap_or_default();
        if !roots.is_empty() {
            self.window_roots.insert(owner, roots);
        }
        let all = self.all_roots();
        let removed: Vec<PathBuf> = before.into_iter().filter(|r| !all.contains(r)).collect();
        for server in self.servers.values_mut() {
            let gone: Vec<PathBuf> = server
                .folders
                .iter()
                .filter(|f| removed.contains(f))
                .cloned()
                .collect();
            if gone.is_empty() {
                continue;
            }
            server.folders.retain(|f| !removed.contains(f));
            if server.shared
                && let (Some(client), ServerState::Ready) = (&server.client, server.state)
            {
                client.notify_raw(
                    "workspace/didChangeWorkspaceFolders",
                    json!({"event": {"added": [], "removed": folder_list(&gone)}}),
                );
            }
        }
        let used: HashSet<ServerKey> = self.docs.values().map(|d| d.key.clone()).collect();
        self.servers.retain(|key, server| {
            used.contains(key) || !server.folders.is_empty() || !removed.contains(&server.root)
        });
        cx.emit(LspEvent::StatusChanged);
    }

    // the folders served by the server of a language, for tests and the status
    pub fn server_folders(&self, language: &str) -> Vec<Vec<PathBuf>> {
        let mut out: Vec<Vec<PathBuf>> = self
            .servers
            .iter()
            .filter(|(key, _)| key.0 == language)
            .map(|(_, s)| s.folders.clone())
            .collect();
        out.sort();
        out
    }

    // a reloaded config: running servers get changed `settings`, the rest applies on next start
    pub fn config_changed(&mut self, cx: &mut Context<Self>) {
        let mut refresh = false;
        for (key, server) in self.servers.iter_mut() {
            let new = override_for(key.0, cx);
            if server.over == new {
                continue;
            }
            let settings = |o: &Option<Override>| o.as_ref().and_then(|o| o.settings.clone());
            let changed = settings(&server.over) != settings(&new);
            server.over = new;
            if let (true, true, Some(client)) =
                (changed, server.state == ServerState::Ready, &server.client)
            {
                let settings = settings(&server.over).unwrap_or_else(|| json!({}));
                client.notify_raw(
                    "workspace/didChangeConfiguration",
                    json!({ "settings": settings }),
                );
                refresh = true;
            }
        }
        if refresh {
            cx.emit(LspEvent::InlayRefresh);
        }
    }

    fn notice(&mut self, text: String, error: bool, cx: &mut Context<Self>) {
        cx.emit(LspEvent::Notice { text, error });
    }

    // queries

    pub fn handle(&self, buffer: EntityId) -> Option<ServerHandle> {
        let doc = self.docs.get(&buffer)?;
        doc.sync.as_ref()?;
        let server = self.servers.get(&doc.key)?;
        (server.state == ServerState::Ready).then_some(())?;
        Some(ServerHandle {
            client: server.client.clone()?,
            caps: server.caps.clone(),
            enc: server.enc,
            key: doc.key.clone(),
            lang: doc.lang,
            path: doc.path.clone(),
        })
    }

    pub fn handle_for_path(&self, path: &Path) -> Option<ServerHandle> {
        let id = self.docs.iter().find(|(_, d)| d.path == path)?.0;
        self.handle(*id)
    }

    // any server that is up, preferring the one of `near`
    pub fn any_handle(&self, near: Option<&Path>) -> Option<ServerHandle> {
        near.and_then(|p| self.handle_for_path(p))
            .or_else(|| self.docs.keys().find_map(|id| self.handle(*id)))
    }

    // the server of a buffer's language, if one is configured for it
    pub fn server_of(&self, buffer: EntityId) -> Option<ServerStatus> {
        let server = self.servers.get(&self.docs.get(&buffer)?.key)?;
        Some(ServerStatus {
            name: server.name.clone(),
            state: server.state,
            busy: server.progress.last().map(|(_, label)| label.clone()),
        })
    }

    pub fn diagnostics(&self, buffer: EntityId) -> &[Diag] {
        self.docs.get(&buffer).map_or(&[], |d| d.diags.as_slice())
    }

    // replaces the problems of the last task run, they show up like server diagnostics
    pub fn set_task_problems(&mut self, problems: Vec<TaskProblem>, cx: &mut Context<Self>) {
        let mut touched: HashSet<PathBuf> = std::mem::take(&mut self.task_paths);
        for path in &touched {
            if let Some(per_server) = self.raw_diags.get_mut(path) {
                per_server.remove(&task_key());
                if per_server.is_empty() {
                    self.raw_diags.remove(path);
                }
            }
        }
        let mut by_path: HashMap<PathBuf, Vec<Diagnostic>> = HashMap::new();
        for p in problems {
            let start = types::Position::new(
                p.line.saturating_sub(1) as u32,
                p.col.saturating_sub(1) as u32,
            );
            let end = types::Position::new(start.line, start.character + p.len.max(1) as u32);
            by_path.entry(p.path).or_default().push(Diagnostic {
                range: types::Range::new(start, end),
                severity: Some(match p.severity {
                    Severity::Error => types::DiagnosticSeverity::ERROR,
                    Severity::Warning => types::DiagnosticSeverity::WARNING,
                    Severity::Info => types::DiagnosticSeverity::INFORMATION,
                    Severity::Hint => types::DiagnosticSeverity::HINT,
                }),
                source: Some("task".into()),
                message: p.message,
                ..Default::default()
            });
        }
        for (path, diags) in by_path {
            touched.insert(path.clone());
            self.raw_diags
                .entry(path.clone())
                .or_default()
                .insert(task_key(), diags);
            self.task_paths.insert(path);
        }
        let open: Vec<EntityId> = self
            .docs
            .iter()
            .filter(|(_, d)| touched.contains(&d.path))
            .map(|(id, _)| *id)
            .collect();
        for id in open {
            self.resolve_doc_diagnostics(id, cx);
        }
        self.diag_generation += 1;
        cx.emit(LspEvent::DiagnosticsChanged);
    }

    // failed tests show up like diagnostics. Failures of tests that ran again are replaced,
    // the ones of tests that passed now are dropped, the rest stay while their line is intact
    pub fn update_test_failures(
        &mut self,
        failed: Vec<TestFailure>,
        passed: &[String],
        cx: &mut Context<Self>,
    ) {
        self.test_failures.retain(|f| {
            !passed.contains(&f.test)
                && !failed.iter().any(|n| n.test == f.test && n.path == f.path)
        });
        self.test_failures.extend(failed);
        self.publish_test_failures(cx);
    }

    pub fn clear_test_failures(&mut self, cx: &mut Context<Self>) {
        if !self.test_failures.is_empty() {
            self.test_failures.clear();
            self.publish_test_failures(cx);
        }
    }

    pub fn test_failures(&self) -> &[TestFailure] {
        &self.test_failures
    }

    fn publish_test_failures(&mut self, cx: &mut Context<Self>) {
        let mut touched: HashSet<PathBuf> = HashSet::new();
        for (path, per_server) in self.raw_diags.iter_mut() {
            if per_server.remove(&test_key()).is_some() {
                touched.insert(path.clone());
            }
        }
        self.raw_diags
            .retain(|_, per_server| !per_server.is_empty());
        for f in &self.test_failures {
            let start = types::Position::new(
                f.line.saturating_sub(1) as u32,
                f.col.saturating_sub(1) as u32,
            );
            self.raw_diags
                .entry(f.path.clone())
                .or_default()
                .entry(test_key())
                .or_default()
                .push(Diagnostic {
                    range: types::Range::new(
                        start,
                        types::Position::new(start.line, start.character + 1),
                    ),
                    severity: Some(types::DiagnosticSeverity::ERROR),
                    source: Some(TEST_SOURCE.into()),
                    code: Some(types::NumberOrString::String(f.test.clone())),
                    message: encode(f),
                    ..Default::default()
                });
            touched.insert(f.path.clone());
        }
        let open: Vec<EntityId> = self
            .docs
            .iter()
            .filter(|(_, d)| touched.contains(&d.path))
            .map(|(id, _)| *id)
            .collect();
        for id in open {
            self.resolve_doc_diagnostics(id, cx);
        }
        self.diag_generation += 1;
        cx.emit(LspEvent::DiagnosticsChanged);
    }

    pub fn format_on_save(&self, buffer: EntityId) -> bool {
        let Some(doc) = self.docs.get(&buffer) else {
            return false;
        };
        let over = self.servers.get(&doc.key).and_then(|s| s.over.as_ref());
        registry::format_on_save(doc.lang.key, over)
    }

    // a path relative to the window root, for lists
    pub fn relative(&self, path: &Path) -> String {
        super::nav::relative_to(&self.all_roots(), path)
    }

    // the server's own diagnostics that touch a range, to send along with code action requests
    pub fn raw_diagnostics_at(&self, path: &Path, range: types::Range) -> Vec<Diagnostic> {
        self.raw_diags
            .get(path)
            .map(|m| {
                m.iter()
                    .filter(|(key, _)| key.0 != "task")
                    .flat_map(|(_, diags)| diags)
                    .filter(|d| {
                        (d.range.start.line, d.range.start.character)
                            <= (range.end.line, range.end.character)
                            && (d.range.end.line, d.range.end.character)
                                >= (range.start.line, range.start.character)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn status(&self) -> Vec<ServerStatus> {
        let mut list: Vec<ServerStatus> = self
            .servers
            .values()
            .map(|s| ServerStatus {
                name: s.name.clone(),
                state: s.state,
                busy: s.progress.last().map(|(_, label)| label.clone()),
            })
            .collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        list
    }

    // errors and warnings of the whole workspace
    pub fn counts(&self) -> (usize, usize) {
        let mut errors = 0;
        let mut warnings = 0;
        for per_server in self.raw_diags.values() {
            for diag in per_server.values().flatten() {
                match Severity::from_lsp(diag.severity) {
                    Severity::Error => errors += 1,
                    Severity::Warning => warnings += 1,
                    _ => {}
                }
            }
        }
        (errors, warnings)
    }

    // worst severity per file
    pub fn severities(&self) -> HashMap<PathBuf, Severity> {
        let mut out = HashMap::new();
        for (path, per_server) in &self.raw_diags {
            let worst = per_server
                .values()
                .flatten()
                .map(|d| Severity::from_lsp(d.severity))
                .min();
            if let Some(worst) = worst {
                out.insert(path.clone(), worst);
            }
        }
        out
    }

    // every diagnostic with its position: path, 0 based line, character, the diagnostic
    pub fn all_diagnostics(&self) -> Vec<(PathBuf, Diagnostic)> {
        let mut out: Vec<(PathBuf, Diagnostic)> = Vec::new();
        for (path, per_server) in &self.raw_diags {
            for diag in per_server.values().flatten() {
                out.push((path.clone(), diag.clone()));
            }
        }
        out.sort_by(|a, b| {
            let sev = |d: &Diagnostic| Severity::from_lsp(d.severity);
            sev(&a.1)
                .cmp(&sev(&b.1))
                .then_with(|| a.0.cmp(&b.0))
                .then_with(|| a.1.range.start.line.cmp(&b.1.range.start.line))
        });
        out
    }

    // attaching buffers

    // follows the buffer: starts its server when needed and keeps it in sync
    pub fn attach(&mut self, buffer: &Entity<Buffer>, cx: &mut Context<Self>) {
        let id = buffer.entity_id();
        let Some(path) = buffer.read(cx).path().map(Path::to_path_buf) else {
            return;
        };
        if let Some(doc) = self.docs.get(&id) {
            // a file without a server is looked at again, one may be available now
            if doc.path == path && doc.key != serverless_key() {
                return;
            }
            self.detach(id, cx);
        }
        let Some(lang) = registry::lang_for_path(&path) else {
            return;
        };
        let root = registry::find_root(&path, &self.all_roots(), lang.key);
        // without a server the file is still followed, for the problems of tasks
        let key = self
            .ensure_server(lang, root, cx)
            .unwrap_or_else(serverless_key);
        let subscriptions = vec![
            cx.subscribe(buffer, move |this, buffer, event: &BufferEvent, cx| {
                this.on_buffer_event(id, &buffer, event, cx)
            }),
            cx.observe_release(buffer, move |this, _, cx| this.detach(id, cx)),
        ];
        self.docs.insert(
            id,
            Doc {
                buffer: buffer.downgrade(),
                path,
                lang,
                key,
                sync: None,
                diags: Vec::new(),
                _subscriptions: subscriptions,
            },
        );
        self.open_doc(id, cx);
        self.resolve_doc_diagnostics(id, cx);
    }

    fn detach(&mut self, id: EntityId, _cx: &mut Context<Self>) {
        let Some(doc) = self.docs.remove(&id) else {
            return;
        };
        if doc.sync.is_some()
            && let Some(server) = self.servers.get(&doc.key)
            && let Some(client) = &server.client
            && server.state == ServerState::Ready
        {
            client.notify::<DidCloseTextDocument>(types::DidCloseTextDocumentParams {
                text_document: types::TextDocumentIdentifier::new(lsp::uri::from_path(&doc.path)),
            });
        }
    }

    fn open_doc(&mut self, id: EntityId, cx: &mut Context<Self>) {
        let Some(doc) = self.docs.get_mut(&id) else {
            return;
        };
        let Some(server) = self.servers.get(&doc.key) else {
            return;
        };
        let (Some(client), ServerState::Ready) = (&server.client, server.state) else {
            return;
        };
        let Some(buffer) = doc.buffer.upgrade() else {
            return;
        };
        let text = buffer.read(cx).content();
        doc.sync = Some(DocSync::new(&text, server.enc, server.sync));
        client.notify::<DidOpenTextDocument>(types::DidOpenTextDocumentParams {
            text_document: types::TextDocumentItem::new(
                lsp::uri::from_path(&doc.path),
                doc.lang.language_id.to_string(),
                0,
                text,
            ),
        });
        self.resolve_doc_diagnostics(id, cx);
    }

    fn on_buffer_event(
        &mut self,
        id: EntityId,
        buffer: &Entity<Buffer>,
        event: &BufferEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            BufferEvent::Edited { applied, .. } => {
                let Some(doc) = self.docs.get_mut(&id) else {
                    return;
                };
                let server = self.servers.get(&doc.key);
                let uri = lsp::uri::from_path(&doc.path);
                let path = doc.path.clone();
                let mut tests_moved = false;
                for a in applied {
                    tests_moved |= follow_edits(&mut self.test_failures, &path, &a.lines);
                    for diag in &mut doc.diags {
                        let start = transform_offset(diag.range.start, &a.spans, Bias::After);
                        let end = transform_offset(diag.range.end, &a.spans, Bias::Before);
                        diag.range = start..end.max(start);
                    }
                    let (Some(sync), Some(server)) = (doc.sync.as_mut(), server) else {
                        continue;
                    };
                    let changes = sync.apply(&a.edits);
                    if server.sync == SyncKind::None || changes.is_empty() {
                        continue;
                    }
                    if let Some(client) = &server.client {
                        client.notify::<DidChangeTextDocument>(
                            types::DidChangeTextDocumentParams {
                                text_document: types::VersionedTextDocumentIdentifier::new(
                                    uri.clone(),
                                    sync.version,
                                ),
                                content_changes: changes,
                            },
                        );
                    }
                }
                if tests_moved {
                    self.publish_test_failures(cx);
                }
                cx.emit(LspEvent::DiagnosticsChanged);
            }
            BufferEvent::Saved | BufferEvent::Meta => {
                let path = buffer.read(cx).path().map(Path::to_path_buf);
                let moved = self
                    .docs
                    .get(&id)
                    .is_some_and(|d| Some(&d.path) != path.as_ref());
                if moved {
                    self.detach(id, cx);
                    self.attach(buffer, cx);
                }
                if matches!(event, BufferEvent::Saved)
                    && let Some(doc) = self.docs.get(&id)
                    && doc.sync.is_some()
                    && let Some(server) = self.servers.get(&doc.key)
                    && let Some(client) = &server.client
                {
                    let text = server.save_text.then(|| buffer.read(cx).content());
                    client.notify::<DidSaveTextDocument>(types::DidSaveTextDocumentParams {
                        text_document: types::TextDocumentIdentifier::new(lsp::uri::from_path(
                            &doc.path,
                        )),
                        text,
                    });
                }
            }
            BufferEvent::Reparsed => {}
        }
    }

    // server lifecycle

    fn ensure_server(
        &mut self,
        lang: Lang,
        root: PathBuf,
        cx: &mut Context<Self>,
    ) -> Option<ServerKey> {
        let key: ServerKey = (lang.key, root.clone());
        if self.servers.contains_key(&key) {
            return Some(key);
        }
        // a server that already serves this root, or can take it as one more folder
        let serving = self
            .servers
            .iter()
            .find(|(k, s)| k.0 == lang.key && s.folders.contains(&root))
            .map(|(k, _)| k.clone());
        if serving.is_some() {
            return serving;
        }
        let sharing = self
            .servers
            .iter()
            .find(|(k, s)| k.0 == lang.key && s.shared && s.state == ServerState::Ready)
            .map(|(k, _)| k.clone());
        if let Some(shared_key) = sharing
            && let Some(server) = self.servers.get_mut(&shared_key)
        {
            server.folders.push(root.clone());
            if let Some(client) = &server.client {
                client.notify_raw(
                    "workspace/didChangeWorkspaceFolders",
                    json!({"event": {"added": folder_list(&[root]), "removed": []}}),
                );
            }
            return Some(shared_key);
        }
        let over = override_for(lang.key, cx);
        if !registry::enabled(over.as_ref()) {
            return None;
        }
        let command = match registry::resolve_command(lang.key, over.as_ref()) {
            Ok(command) => command,
            Err(tried) => {
                if self.noticed.insert(lang.key) {
                    let name = language_name(lang.key);
                    self.notice(
                        format!(
                            "No language server for {name} found (tried {tried}). Install it or set [lsp.{}] command in config.toml",
                            lang.key
                        ),
                        false,
                        cx,
                    );
                }
                return None;
            }
        };
        let name = Path::new(&command[0])
            .file_name()
            .map_or(command[0].clone(), |n| n.to_string_lossy().into_owned());
        self.servers.insert(
            key.clone(),
            Server {
                name,
                state: ServerState::Starting,
                client: None,
                caps: Rc::new(ServerCapabilities::default()),
                enc: Encoding::Utf16,
                sync: SyncKind::None,
                save_text: false,
                backoff: Backoff::default(),
                started: None,
                generation: 0,
                progress: Vec::new(),
                watched_files: false,
                command,
                over,
                folders: vec![root.clone()],
                shared: false,
                root,
                _events: None,
                _restart: None,
            },
        );
        self.start(&key, cx);
        Some(key)
    }

    fn start(&mut self, key: &ServerKey, cx: &mut Context<Self>) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        server.generation += 1;
        let generation = server.generation;
        let spawned = Client::spawn(&server.name, &server.command, &server.root, &[]);
        let (client, mut incoming) = match spawned {
            Ok(pair) => pair,
            Err(err) => {
                server.state = ServerState::Failed;
                let text = format!("Cannot start {}: {err}", server.name);
                self.notice(text, true, cx);
                cx.emit(LspEvent::StatusChanged);
                return;
            }
        };
        server.client = Some(client.clone());
        let was_restart = matches!(server.state, ServerState::Restarting(_));
        if !was_restart {
            server.state = ServerState::Starting;
        }
        let root = server.root.clone();
        let params: InitializeParams = serde_json::from_value(json!({
            "processId": std::process::id(),
            "rootUri": lsp::uri::from_path(&root),
            "workspaceFolders": folder_list(&server.folders),
            "capabilities": client_capabilities(),
            "initializationOptions": server.over.as_ref().and_then(|o| o.initialization_options.clone()),
            "clientInfo": {"name": "neutronium", "version": env!("CARGO_PKG_VERSION")},
        }))
        .unwrap_or_default();
        let pending = client.request::<Initialize>(params);

        let events_key = key.clone();
        server._events = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = incoming.next().await {
                let key = events_key.clone();
                if this
                    .update(cx, |store, cx| {
                        store.on_incoming(&key, generation, event, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        let init_key = key.clone();
        cx.spawn(async move |this, cx| {
            let result = timed(cx, &client, pending, Duration::from_secs(60)).await;
            this.update(cx, |store, cx| {
                store.on_initialized(&init_key, generation, result, cx)
            })
            .ok();
        })
        .detach();
        cx.emit(LspEvent::StatusChanged);
    }

    fn on_initialized(
        &mut self,
        key: &ServerKey,
        generation: u64,
        result: Option<Result<InitializeResult, RequestError>>,
        cx: &mut Context<Self>,
    ) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        if server.generation != generation {
            return;
        }
        let result = match result {
            Some(Ok(result)) => result,
            other => {
                let why = match other {
                    Some(Err(e)) => e.to_string(),
                    _ => "timed out".to_string(),
                };
                let name = server.name.clone();
                if let Some(client) = server.client.take() {
                    drop(client);
                }
                server.state = ServerState::Failed;
                self.notice(format!("{name} failed to initialize: {why}"), true, cx);
                cx.emit(LspEvent::StatusChanged);
                return;
            }
        };
        let caps = result.capabilities;
        server.shared = caps
            .workspace
            .as_ref()
            .and_then(|w| w.workspace_folders.as_ref())
            .and_then(|f| f.supported)
            == Some(true);
        server.enc = Encoding::from_kind(caps.position_encoding.as_ref());
        let (kind, save_text) = match &caps.text_document_sync {
            Some(types::TextDocumentSyncCapability::Kind(k)) => (Some(*k), false),
            Some(types::TextDocumentSyncCapability::Options(o)) => (
                o.change,
                matches!(&o.save, Some(types::TextDocumentSyncSaveOptions::SaveOptions(s)) if s.include_text == Some(true)),
            ),
            None => (None, false),
        };
        server.sync = SyncKind::from_lsp(kind);
        server.save_text = save_text;
        server.caps = Rc::new(caps);
        server.state = ServerState::Ready;
        server.started = Some(Instant::now());
        if let Some(client) = &server.client {
            client.notify::<Initialized>(types::InitializedParams {});
            if let Some(settings) = server.over.as_ref().and_then(|o| o.settings.clone()) {
                client.notify_raw(
                    "workspace/didChangeConfiguration",
                    json!({ "settings": settings }),
                );
            }
        }
        let ids: Vec<EntityId> = self
            .docs
            .iter()
            .filter(|(_, d)| &d.key == key)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.open_doc(id, cx);
        }
        cx.emit(LspEvent::StatusChanged);
        cx.emit(LspEvent::InlayRefresh);
    }

    fn on_incoming(
        &mut self,
        key: &ServerKey,
        generation: u64,
        event: Incoming,
        cx: &mut Context<Self>,
    ) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        if server.generation != generation {
            return;
        }
        match event {
            Incoming::Exited(code) => self.on_exited(key, code, cx),
            Incoming::Notification { method, params } => {
                self.on_notification(key, &method, params, cx)
            }
            Incoming::Request { id, method, params } => {
                self.on_request(key, id, &method, params, cx)
            }
        }
    }

    fn on_exited(&mut self, key: &ServerKey, code: Option<i32>, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        let tail = server
            .client
            .as_ref()
            .map(|c| c.stderr_tail())
            .unwrap_or_default();
        server.client = None;
        server.progress.clear();
        server.watched_files = false;
        let name = server.name.clone();
        if server
            .started
            .is_some_and(|t| t.elapsed() > Duration::from_secs(60))
        {
            server.backoff.reset();
        }
        server.started = None;
        let delay = server.backoff.next_delay();
        let attempt = server.backoff.attempts();
        for doc in self.docs.values_mut().filter(|d| &d.key == key) {
            doc.sync = None;
        }
        let why = tail.last().cloned().unwrap_or_default();
        let code = code.map_or(String::new(), |c| format!(" (exit code {c})"));
        match delay {
            Some(delay) => {
                server.state = ServerState::Restarting(attempt);
                let restart_key = key.clone();
                server._restart = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(delay).await;
                    this.update(cx, |store, cx| store.start(&restart_key, cx))
                        .ok();
                }));
                self.notice(
                    format!("{name} stopped{code}, restarting (attempt {attempt} of 3) {why}")
                        .trim()
                        .to_string(),
                    true,
                    cx,
                );
            }
            None => {
                server.state = ServerState::Failed;
                self.notice(
                    format!("{name} stopped{code} and was not restarted after 3 attempts {why}")
                        .trim()
                        .to_string(),
                    true,
                    cx,
                );
            }
        }
        cx.emit(LspEvent::StatusChanged);
    }

    fn on_notification(
        &mut self,
        key: &ServerKey,
        method: &str,
        params: Value,
        cx: &mut Context<Self>,
    ) {
        match method {
            "textDocument/publishDiagnostics" => {
                let Ok(params) = serde_json::from_value::<PublishDiagnosticsParams>(params) else {
                    return;
                };
                let Some(path) = lsp::uri::to_path(&params.uri) else {
                    return;
                };
                let per_server = self.raw_diags.entry(path.clone()).or_default();
                if params.diagnostics.is_empty() {
                    per_server.remove(key);
                    if per_server.is_empty() {
                        self.raw_diags.remove(&path);
                    }
                } else {
                    per_server.insert(key.clone(), params.diagnostics);
                }
                let open: Vec<EntityId> = self
                    .docs
                    .iter()
                    .filter(|(_, d)| d.path == path)
                    .map(|(id, _)| *id)
                    .collect();
                for id in open {
                    self.resolve_doc_diagnostics(id, cx);
                }
                self.diag_generation += 1;
                cx.emit(LspEvent::DiagnosticsChanged);
            }
            "window/showMessage" => {
                let text = params["message"].as_str().unwrap_or_default().to_string();
                let error = params["type"].as_i64() == Some(1);
                let name = self
                    .servers
                    .get(key)
                    .map_or(String::new(), |s| s.name.clone());
                if !text.is_empty() {
                    self.notice(format!("{name}: {text}"), error, cx);
                }
            }
            "$/progress" => {
                let token = match &params["token"] {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                let value = &params["value"];
                let Some(server) = self.servers.get_mut(key) else {
                    return;
                };
                let label = |value: &Value, previous: Option<&str>| {
                    let title = value["title"].as_str().or(previous).unwrap_or("working");
                    match value["message"].as_str() {
                        Some(message) if !message.is_empty() => format!("{title}: {message}"),
                        _ => title.to_string(),
                    }
                };
                match value["kind"].as_str() {
                    Some("begin") => {
                        let text = label(value, None);
                        server.progress.push((token, text));
                    }
                    Some("report") => {
                        if let Some(entry) = server.progress.iter_mut().find(|(t, _)| *t == token) {
                            let title = entry.1.split(": ").next().unwrap_or_default().to_string();
                            entry.1 = label(value, Some(&title));
                        }
                    }
                    Some("end") => server.progress.retain(|(t, _)| *t != token),
                    _ => return,
                }
                cx.emit(LspEvent::StatusChanged);
            }
            _ => {}
        }
    }

    fn on_request(
        &mut self,
        key: &ServerKey,
        id: Value,
        method: &str,
        params: Value,
        cx: &mut Context<Self>,
    ) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        let Some(client) = server.client.clone() else {
            return;
        };
        match method {
            "workspace/configuration" => {
                let settings = server
                    .over
                    .as_ref()
                    .and_then(|o| o.settings.clone())
                    .unwrap_or(Value::Null);
                let items = params["items"].as_array().cloned().unwrap_or_default();
                let answers: Vec<Value> = items
                    .iter()
                    .map(|item| {
                        if settings.is_null() {
                            Value::Null
                        } else {
                            registry::section(&settings, item["section"].as_str())
                        }
                    })
                    .collect();
                client.respond(id, Value::Array(answers));
            }
            "client/registerCapability" => {
                let watches = params["registrations"].as_array().is_some_and(|r| {
                    r.iter()
                        .any(|r| r["method"] == "workspace/didChangeWatchedFiles")
                });
                if watches {
                    server.watched_files = true;
                }
                client.respond(id, Value::Null);
            }
            "workspace/workspaceFolders" => {
                client.respond(id, folder_list(&server.folders));
            }
            "workspace/applyEdit" => {
                let enc = server.enc;
                let edit = serde_json::from_value::<types::ApplyWorkspaceEditParams>(params);
                let applied = match edit {
                    Ok(params) => self.apply_workspace_edit(params.edit, enc, cx).errors == 0,
                    Err(_) => false,
                };
                client.respond(id, json!({ "applied": applied }));
            }
            "workspace/inlayHint/refresh" => {
                cx.emit(LspEvent::InlayRefresh);
                client.respond(id, Value::Null);
            }
            "window/workDoneProgress/create"
            | "client/unregisterCapability"
            | "workspace/diagnostic/refresh"
            | "workspace/semanticTokens/refresh"
            | "workspace/codeLens/refresh"
            | "window/showMessageRequest"
            | "window/showDocument" => client.respond(id, Value::Null),
            _ => client.respond_error(id, -32601, "method not found"),
        }
    }

    fn resolve_doc_diagnostics(&mut self, id: EntityId, cx: &mut Context<Self>) {
        let Some(doc) = self.docs.get_mut(&id) else {
            return;
        };
        let Some(buffer) = doc.buffer.upgrade() else {
            return;
        };
        let enc = self
            .servers
            .get(&doc.key)
            .map_or(Encoding::Utf16, |s| s.enc);
        let raw: Vec<&Diagnostic> = self
            .raw_diags
            .get(&doc.path)
            .map(|m| m.values().flatten().collect())
            .unwrap_or_default();
        doc.diags = resolve_diagnostics(buffer.read(cx).text().rope(), &raw, enc);
    }

    // edits that touch files: open buffers are edited as one undo step each, the others
    // are rewritten on disk. Returns what was done
    pub fn apply_workspace_edit(
        &mut self,
        edit: WorkspaceEdit,
        enc: Encoding,
        cx: &mut Context<Self>,
    ) -> ApplySummary {
        let mut summary = ApplySummary::default();
        for change in changes(&edit) {
            match change {
                Change::Edit { path, edits } => {
                    summary.edits += edits.len();
                    summary.files += 1;
                    if let Some(buffer) = Buffer::find_open(&path, cx) {
                        let char_edits = to_char_edits(buffer.read(cx).text().rope(), &edits, enc);
                        buffer.update(cx, |b, cx| b.replace_ranges(&char_edits, cx));
                        continue;
                    }
                    let written = std::fs::read_to_string(&path).and_then(|text| {
                        std::fs::write(&path, apply_to_string(&text, &edits, enc))
                    });
                    if let Err(err) = written {
                        summary.errors += 1;
                        eprintln!("rename: cannot write {}: {err}", path.display());
                    }
                }
                Change::Create(path) => {
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    if !path.exists() && std::fs::write(&path, "").is_err() {
                        summary.errors += 1;
                    }
                }
                Change::Rename { from, to } => {
                    if let Some(dir) = to.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    if std::fs::rename(&from, &to).is_ok() {
                        Buffer::path_moved(&from, &to, cx);
                    } else {
                        summary.errors += 1;
                    }
                }
                Change::Delete(path) => {
                    let removed = if path.is_dir() {
                        std::fs::remove_dir_all(&path)
                    } else {
                        std::fs::remove_file(&path)
                    };
                    if removed.is_err() {
                        summary.errors += 1;
                    }
                }
            }
        }
        summary
    }

    pub fn navigate(&mut self, from: Option<Target>, to: Target, cx: &mut Context<Self>) {
        cx.emit(LspEvent::Navigate { from, to });
    }

    pub fn show_picker(&mut self, spec: PickerSpec, cx: &mut Context<Self>) {
        cx.emit(LspEvent::ShowPicker(spec));
    }

    pub fn show_notice(&mut self, text: String, error: bool, cx: &mut Context<Self>) {
        self.notice(text, error, cx);
    }

    // file changes seen by the explorer's watcher, for servers that asked for them
    pub fn paths_changed(&mut self, paths: &[PathBuf]) {
        let events: Vec<Value> = paths
            .iter()
            .filter(|p| !p.is_dir())
            .map(|p| {
                let kind = if p.exists() { 2 } else { 3 };
                json!({"uri": lsp::uri::from_path(p), "type": kind})
            })
            .collect();
        if events.is_empty() {
            return;
        }
        for server in self.servers.values() {
            if server.watched_files
                && let Some(client) = &server.client
            {
                client.notify::<DidChangeWatchedFiles>(
                    serde_json::from_value(json!({ "changes": events })).unwrap_or(
                        types::DidChangeWatchedFilesParams {
                            changes: Vec::new(),
                        },
                    ),
                );
            }
        }
    }

    // graceful shutdown of every server, in parallel and bounded
    fn shutdown(&mut self) {
        self.quitting = true;
        let clients: Vec<Client> = self
            .servers
            .values_mut()
            .filter_map(|s| s.client.take())
            .collect();
        let threads: Vec<_> = clients
            .into_iter()
            .map(|client| {
                std::thread::spawn(move || client.shutdown_blocking(Duration::from_millis(600)))
            })
            .collect();
        for thread in threads {
            let _ = thread.join();
        }
    }
}

#[derive(Default, Debug, Clone, Copy)]
pub struct ApplySummary {
    pub files: usize,
    pub edits: usize,
    pub errors: usize,
}

// workspace folders as the protocol writes them
fn folder_list(folders: &[PathBuf]) -> Value {
    Value::Array(
        folders
            .iter()
            .map(|f| {
                json!({
                    "uri": lsp::uri::from_path(f),
                    "name": f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                })
            })
            .collect(),
    )
}

// worst severity per path with the directories above it, for tinting trees and tabs
pub fn severity_by_path(store: &LspStore, roots: &[PathBuf]) -> HashMap<PathBuf, Severity> {
    let mut out: HashMap<PathBuf, Severity> = HashMap::new();
    for (path, severity) in store.severities() {
        let mut next = Some(path.as_path());
        while let Some(p) = next {
            let entry = out.entry(p.to_path_buf()).or_insert(severity);
            *entry = (*entry).min(severity);
            if roots.iter().any(|r| p == r) {
                break;
            }
            next = p.parent();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::{cell::RefCell, rc::Rc};

    fn setup(
        cx: &mut TestAppContext,
        command: &[&str],
    ) -> (Entity<LspStore>, Rc<RefCell<Vec<String>>>) {
        let mut config = theme::Config::default();
        config.lsp.insert(
            "rust".into(),
            theme::LspConfig {
                command: Some(command.iter().map(|s| s.to_string()).collect()),
                ..Default::default()
            },
        );
        cx.update(|cx| {
            cx.set_global(config);
            init_store(cx);
        });
        let store = cx.update(|cx| LspStore::try_global(cx).unwrap());
        let notices: Rc<RefCell<Vec<String>>> = Rc::default();
        let seen = notices.clone();
        cx.update(|cx| {
            cx.subscribe(&store, move |_, event: &LspEvent, _| {
                if let LspEvent::Notice { text, .. } = event {
                    seen.borrow_mut().push(text.clone());
                }
            })
            .detach();
        });
        (store, notices)
    }

    fn open(cx: &mut TestAppContext, store: &Entity<LspStore>, name: &str) -> Entity<Buffer> {
        let dir = std::env::temp_dir().join(format!("neu-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, "fn main() {}\n").unwrap();
        cx.update(|cx| {
            let buffer = Buffer::open(&path, cx).unwrap();
            store.update(cx, |s, cx| s.attach(&buffer, cx));
            buffer
        })
    }

    #[gpui::test]
    fn a_missing_server_is_noticed_once_per_language(cx: &mut TestAppContext) {
        let (store, notices) = setup(cx, &["definitely-not-installed-lsp"]);
        let _a = open(cx, &store, "a.rs");
        let _b = open(cx, &store, "b.rs");
        assert_eq!(notices.borrow().len(), 1);
        assert!(notices.borrow()[0].contains("No language server for Rust"));
        assert!(store.read_with(cx, |s, _| s.status().is_empty()));
    }

    #[gpui::test]
    fn task_problems_show_up_without_a_server_and_are_replaced(cx: &mut TestAppContext) {
        let (store, _notices) = setup(cx, &["definitely-not-installed-lsp"]);
        let buffer = open(cx, &store, "t.rs");
        let path = buffer.read_with(cx, |b, _| b.path().unwrap().to_path_buf());
        let problem = |message: &str| TaskProblem {
            path: path.clone(),
            line: 1,
            col: 4,
            len: 4,
            severity: Severity::Error,
            message: message.into(),
        };
        store.update(cx, |s, cx| s.set_task_problems(vec![problem("first")], cx));
        let diags = store.read_with(cx, |s, _| s.diagnostics(buffer.entity_id()).to_vec());
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].range, 3..7);
        assert_eq!(diags[0].message, "first");
        assert_eq!(store.read_with(cx, |s, _| s.counts()), (1, 0));
        // a rerun replaces them, an empty run clears them
        store.update(cx, |s, cx| s.set_task_problems(vec![problem("second")], cx));
        let diags = store.read_with(cx, |s, _| s.diagnostics(buffer.entity_id()).to_vec());
        assert_eq!(diags[0].message, "second");
        store.update(cx, |s, cx| s.set_task_problems(Vec::new(), cx));
        assert!(store.read_with(cx, |s, _| s.diagnostics(buffer.entity_id()).is_empty()));
        assert_eq!(store.read_with(cx, |s, _| s.counts()), (0, 0));
    }

    #[gpui::test]
    fn test_failures_follow_edits_and_clear_when_the_test_passes(cx: &mut TestAppContext) {
        let (store, _notices) = setup(cx, &["definitely-not-installed-lsp"]);
        let buffer = open(cx, &store, "f.rs");
        let path = buffer.read_with(cx, |b, _| b.path().unwrap().to_path_buf());
        // a two line file so a line can be added above the failure
        buffer.update(cx, |b, cx| {
            b.replace_ranges(&[(12..12, "\nlet x = 1;".to_string())], cx)
        });
        let failure = |test: &str, line: usize| TestFailure {
            path: path.clone(),
            test: test.into(),
            line,
            col: 1,
            message: "boom".into(),
            left: Some("1".into()),
            right: Some("2".into()),
        };
        store.update(cx, |s, cx| {
            s.update_test_failures(vec![failure("a", 2), failure("b", 1)], &[], cx)
        });
        let diags = store.read_with(cx, |s, _| s.diagnostics(buffer.entity_id()).to_vec());
        assert_eq!(diags.len(), 2);
        assert!(diags.iter().all(|d| d.source.as_deref() == Some("test")));
        assert_eq!(diags[1].code.as_deref(), Some("a"));
        assert_eq!(diags[1].message, "boom\nleft: 1\nright: 2");
        assert_eq!(store.read_with(cx, |s, _| s.counts()), (2, 0));
        // a line inserted at the top drops b (its line is touched) and moves a down
        buffer.update(cx, |b, cx| {
            b.replace_ranges(&[(0..0, "// new\n".to_string())], cx)
        });
        let lines: Vec<usize> = store.read_with(cx, |s, _| {
            s.test_failures().iter().map(|f| f.line).collect()
        });
        assert_eq!(lines, [3]);
        buffer.update(cx, |b, cx| {
            b.replace_ranges(&[(21..21, "x".to_string())], cx)
        });
        let kept: Vec<String> = store.read_with(cx, |s, _| {
            s.test_failures().iter().map(|f| f.test.clone()).collect()
        });
        assert!(kept.is_empty());
        // a passing run clears the rest
        store.update(cx, |s, cx| {
            s.update_test_failures(vec![failure("a", 3)], &[], cx)
        });
        assert_eq!(store.read_with(cx, |s, _| s.counts()), (1, 0));
        store.update(cx, |s, cx| {
            s.update_test_failures(Vec::new(), &["a".to_string()], cx)
        });
        assert!(store.read_with(cx, |s, _| s.diagnostics(buffer.entity_id()).is_empty()));
        assert_eq!(store.read_with(cx, |s, _| s.counts()), (0, 0));
    }

    #[gpui::test]
    fn a_crashing_server_restarts_three_times_then_stops(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (store, notices) = setup(cx, &["/bin/sh", "-c", "exit 3"]);
        let _buffer = open(cx, &store, "c.rs");
        let state = |cx: &mut TestAppContext| {
            store.read_with(cx, |s, _| s.status().first().map(|s| s.state))
        };
        let mut failed = false;
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(50));
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_secs(3));
            if state(cx) == Some(ServerState::Failed) {
                failed = true;
                break;
            }
        }
        assert!(
            failed,
            "state {:?}, notices {:?}",
            state(cx),
            notices.borrow()
        );
        let notices = notices.borrow();
        assert_eq!(
            notices.iter().filter(|n| n.contains("restarting")).count(),
            3,
            "{notices:?}"
        );
        assert!(notices.last().unwrap().contains("not restarted"));
    }

    // a server that accepts workspace folders serves every root of the window as one process
    #[gpui::test]
    fn one_server_takes_several_roots_as_workspace_folders(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!("neu-lsp-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let (a, b) = (roots::canonical(&a), roots::canonical(&b));
        let log = dir.join("log.txt");
        // answers initialize with folder support and logs every notification it gets
        let script = dir.join("server.py");
        std::fs::write(
            &script,
            r#"
import sys, json
log = open(sys.argv[1], "a")
def read():
    length = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit(0)
        if line.strip() == b"":
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":")[1])
    return json.loads(sys.stdin.buffer.read(length))
def send(message):
    body = json.dumps(message).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()
while True:
    message = read()
    method = message.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": message["id"], "result": {"capabilities": {"textDocumentSync": 1, "workspace": {"workspaceFolders": {"supported": True, "changeNotifications": True}}}}})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": message["id"], "result": None})
    elif method == "workspace/didChangeWorkspaceFolders":
        event = message["params"]["event"]
        log.write("added %d removed %d\n" % (len(event["added"]), len(event["removed"])))
        log.flush()
    elif method == "exit":
        sys.exit(0)
"#,
        )
        .unwrap();
        let command = ["python3", script.to_str().unwrap(), log.to_str().unwrap()];
        let (store, _notices) = setup(cx, &command);
        let owner = cx.update(|cx| cx.new(|_| ()).entity_id());
        store.update(cx, |s, cx| {
            s.set_roots(owner, vec![a.clone(), b.clone()], cx)
        });
        let open_in = |cx: &mut TestAppContext, root: &Path| {
            let path = root.join("m.rs");
            std::fs::write(&path, "fn main() {}\n").unwrap();
            cx.update(|cx| {
                let buffer = Buffer::open(&path, cx).unwrap();
                store.update(cx, |s, cx| s.attach(&buffer, cx));
                buffer
            })
        };
        let _first = open_in(cx, &a);
        let ready = |cx: &mut TestAppContext| {
            store.read_with(cx, |s, _| {
                s.status().first().map(|s| s.state) == Some(ServerState::Ready)
            })
        };
        for _ in 0..200 {
            if ready(cx) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
            cx.run_until_parked();
        }
        assert!(ready(cx), "the fake server never got ready");
        let _second = open_in(cx, &b);
        // one server, both folders
        assert_eq!(
            store.read_with(cx, |s, _| s.server_folders("rust")),
            vec![vec![a.clone(), b.clone()]]
        );
        // leaving a root tells the server and keeps the other
        store.update(cx, |s, cx| s.set_roots(owner, vec![a.clone()], cx));
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(50));
            cx.run_until_parked();
            if std::fs::read_to_string(&log).is_ok_and(|t| t.lines().count() == 2) {
                break;
            }
        }
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(text, "added 1 removed 0\nadded 0 removed 1\n");
        assert_eq!(
            store.read_with(cx, |s, _| s.server_folders("rust")),
            vec![vec![a.clone()]]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
