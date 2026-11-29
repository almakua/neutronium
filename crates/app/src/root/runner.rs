// tasks and tests: detection, running in terminals, problems and results
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use editor::{
    Editor, Mark, PickerItem, PickerSource, PickerSpec, RunRequest, Severity, TaskProblem,
    TestFailure, TestMarks,
};
use gpui::{App, AppContext, Context, Entity, EntityId, Subscription, WeakEntity, Window};
use tasks::{Lang, Level, Outcome, Scope, TestCase, TestRun};
use terminal::{TaskFinished, TaskSpec, Terminal, task_key};
use workspace::{Item as _, Open};

use super::{Root, SidebarTab};
use crate::{
    RerunTask, RerunTests, RunAllTests, RunTask, RunTestAtCursor, RunTestsInFile, ShowTests,
    StopTask, state,
    tests_panel::{TestEntry, TestsEvent, TestsPanel, failed_count, merge},
};

// every test run shares one terminal tab
const TESTS_LABEL: &str = "tests";

static NEXT_REPORT: AtomicU64 = AtomicU64::new(1);

// a test run waiting for its output
#[derive(Clone)]
pub(super) struct PendingTest {
    run: TestRun,
    scope: Scope,
    file: PathBuf,
    // the whole project was run, so older results are dropped
    all: bool,
}

// a task and the root it was found in
#[derive(Clone)]
pub(super) struct RootTask {
    root: PathBuf,
    task: tasks::Task,
}

#[derive(Default)]
pub(super) struct RunnerState {
    tasks: Vec<RootTask>,
    // why the task files of each root could not be read
    errors: HashMap<PathBuf, String>,
    detecting: Option<gpui::Task<()>>,
    last_task: Option<RootTask>,
    last_test: Option<PendingTest>,
    pending: HashMap<String, PendingTest>,
    entries: Vec<TestEntry>,
    panel: Option<Entity<TestsPanel>>,
    panel_subscription: Option<Subscription>,
}

// what the output of a run says
pub(super) struct Analysis {
    problems: Vec<TaskProblem>,
    tests: Option<Vec<TestEntry>>,
    // failed cargo tests with their places and the names that passed
    failures: Option<(Vec<TestFailure>, Vec<String>)>,
}

fn severity(level: Level) -> Severity {
    match level {
        Level::Error => Severity::Error,
        Level::Warning => Severity::Warning,
        Level::Info => Severity::Info,
    }
}

// the identifier at a 1 based column, so the mark covers the name and not one char
fn word_len(text: &str, line: usize, col: usize) -> usize {
    let Some(row) = text.lines().nth(line.saturating_sub(1)) else {
        return 1;
    };
    let len = row
        .chars()
        .skip(col.saturating_sub(1))
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .take(60)
        .count();
    len.max(1)
}

// problems of the output against files on disk, and the test results when it was a test run
pub(super) fn analyze(spec: &TaskSpec, output: &str, test: Option<&PendingTest>) -> Analysis {
    let lines: Vec<String> = output.lines().map(str::to_string).collect();
    let mut texts: HashMap<PathBuf, String> = HashMap::new();
    let cargo_test = test.is_some_and(|t| t.run.framework == tasks::Framework::Cargo);
    let problems = tasks::scan(spec.matcher, &lines)
        .into_iter()
        .filter_map(|p| {
            let path = tasks::resolve(&p.path, &spec.cwd, &spec.root)?;
            let text = texts
                .entry(path.clone())
                .or_insert_with(|| std::fs::read_to_string(&path).unwrap_or_default());
            Some(TaskProblem {
                len: word_len(text, p.line, p.col),
                path,
                line: p.line,
                col: p.col,
                severity: severity(p.level),
                message: p.message,
            })
        })
        // the card of a failed test replaces the plain panic problem
        .filter(|p: &TaskProblem| !(cargo_test && p.message.starts_with("panicked")))
        .collect();
    let failures = cargo_test.then(|| {
        let report = tasks::parse_report(output);
        crate::testdiag::failures_of(&report, &spec.cwd, std::slice::from_ref(&spec.root))
    });
    let tests = test.map(|test| {
        let json = test.run.json_out.as_ref().and_then(|path| {
            let text = std::fs::read_to_string(path).ok();
            let _ = std::fs::remove_file(path);
            text
        });
        let results = tasks::parse(test.run.framework, output, json.as_deref());
        let default = (!test.all).then_some(test.file.as_path());
        tasks::place(test.run.framework, &spec.root, default, results)
            .into_iter()
            .map(|p| TestEntry {
                file: p.file,
                id: p.local_id,
                outcome: p.result.outcome,
                duration_ms: p.result.duration_ms,
                output: p.result.output,
            })
            .collect()
    });
    Analysis {
        problems,
        tests,
        failures,
    }
}

// the language a root is most likely tested in
fn root_lang(root: &Path) -> Option<Lang> {
    let has = |name: &str| root.join(name).exists();
    if has("Cargo.toml") {
        Some(Lang::Rust)
    } else if has("go.mod") {
        Some(Lang::Go)
    } else if has("package.json") {
        Some(Lang::Js)
    } else if has("pyproject.toml") || has("pytest.ini") || has("setup.py") {
        Some(Lang::Python)
    } else {
        None
    }
}

// a picker action that runs on the window once the picker is gone
pub(super) fn later(
    window: &Window,
    this: WeakEntity<Root>,
    run: impl Fn(&mut Root, &mut Window, &mut Context<Root>) + 'static,
) -> Rc<dyn Fn(&mut App)> {
    let handle = window.window_handle();
    let run = Rc::new(run);
    Rc::new(move |cx: &mut App| {
        let (this, run) = (this.clone(), run.clone());
        cx.defer(move |cx| {
            handle
                .update(cx, |_, window, cx| {
                    this.update(cx, |root, cx| run(root, window, cx)).ok();
                })
                .ok();
        });
    })
}

impl Root {
    pub(super) fn notice(&mut self, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        let entry = (text.into(), error);
        if !self.lsp_notices.contains(&entry) {
            self.lsp_notices.push(entry);
            if self.lsp_notices.len() > 3 {
                self.lsp_notices.remove(0);
            }
        }
        cx.notify();
    }

    // detection and the tests panel of the roots, results of roots that left are dropped
    pub(super) fn setup_runner(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let roots = self.roots.clone();
        match &self.runner.panel {
            Some(panel) => panel.update(cx, |p, cx| p.set_roots(roots.clone(), cx)),
            None => {
                let panel = cx.new(|cx| TestsPanel::new(roots.clone(), cx));
                self.runner.panel_subscription =
                    Some(cx.subscribe_in(&panel, window, Self::on_tests_event));
                self.runner.panel = Some(panel);
            }
        }
        self.runner.entries.retain(|e| {
            e.file
                .as_ref()
                .is_some_and(|f| roots::root_for(&roots, f).is_some())
        });
        if let Some(panel) = &self.runner.panel {
            let entries = self.runner.entries.clone();
            panel.update(cx, |p, cx| p.set_entries(entries, cx));
        }
        self.publish_marks(cx);
        self.refresh_tasks(cx);
    }

    // the name a task goes by in tabs and lists: the root is added when there are several
    fn task_name(&self, root: &Path, task: &tasks::Task) -> String {
        if self.roots.len() > 1 {
            format!("{} ({})", task.label, roots::folder_name(root))
        } else {
            task.label.clone()
        }
    }

    // the root a path belongs to, the first one for files outside every root
    fn root_of(&self, path: &Path) -> Option<PathBuf> {
        roots::root_for(&self.roots, path)
            .map(Path::to_path_buf)
            .or_else(|| self.roots.first().cloned())
    }

    pub(super) fn tests_panel(&self) -> Option<Entity<TestsPanel>> {
        self.runner.panel.clone()
    }

    pub(super) fn failed_tests(&self) -> usize {
        failed_count(&self.runner.entries)
    }

    // reads the manifests again in the background
    pub(super) fn refresh_tasks(&mut self, cx: &mut Context<Self>) {
        if self.roots.is_empty() {
            self.runner.tasks.clear();
            return;
        }
        let roots = self.roots.clone();
        self.runner.detecting = Some(cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    roots
                        .into_iter()
                        .map(|root| {
                            let (tasks, error) = tasks::all(&root);
                            (root, tasks, error)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                let mut list = Vec::new();
                let mut errors = HashMap::new();
                for (root, tasks, error) in found {
                    list.extend(tasks.into_iter().map(|task| RootTask {
                        root: root.clone(),
                        task,
                    }));
                    if let Some(err) = error {
                        if this.runner.errors.get(&root) != Some(&err) {
                            this.notice(err.clone(), true, cx);
                        }
                        errors.insert(root, err);
                    }
                }
                this.runner.tasks = list;
                this.runner.errors = errors;
                this.runner.detecting = None;
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn paths_changed_for_tasks(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if paths.iter().any(|p| tasks::is_manifest(p)) {
            self.refresh_tasks(cx);
        }
    }

    // the variables of the focused editor
    fn var_context(&self, cx: &App) -> tasks::VarContext {
        let item = self.workspace.read(cx).file_item(cx);
        let file = item.and_then(|i| i.path(cx));
        tasks::VarContext {
            root: file
                .as_deref()
                .and_then(|f| self.root_of(f))
                .or_else(|| self.roots.first().cloned()),
            file,
            line: item
                .and_then(|i| i.cursor_position(cx))
                .map(|(line, _)| line),
            selected_text: item.and_then(|i| i.selected_text(cx)),
        }
    }

    // the terminal of a task tab, running or not
    fn task_terminal(&self, label: &str, cx: &App) -> Option<Entity<Terminal>> {
        let item = self.workspace.read(cx).item_by_key(&task_key(label), cx)?;
        item.to_any().downcast::<Terminal>().ok()
    }

    // the editor in front, if the focused item is one
    fn active_editor(&self, cx: &App) -> Option<Entity<Editor>> {
        let item = self.workspace.read(cx).file_item(cx)?;
        item.to_any().downcast::<Editor>().ok()
    }

    // tasks

    pub(super) fn run_task_picker(
        &mut self,
        _: &RunTask,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.roots.is_empty() {
            self.notice("Open a folder to run tasks", false, cx);
            return;
        }
        self.refresh_tasks(cx);
        if self.runner.tasks.is_empty() {
            self.notice("No tasks found in this folder", false, cx);
            return;
        }
        let recent = state::current(cx).recent_tasks;
        let mut list = self.runner.tasks.clone();
        list.sort_by_key(|t| {
            let name = self.task_name(&t.root, &t.task);
            recent.iter().position(|l| *l == name)
        });
        let this = cx.weak_entity();
        let multi = self.roots.len() > 1;
        let items = list
            .into_iter()
            .map(|entry| {
                let badge = entry.task.source.badge();
                PickerItem {
                    label: entry.task.label.clone(),
                    detail: Some(entry.task.shell_line()),
                    hint: Some(if multi {
                        format!("{badge} {}", roots::folder_name(&entry.root))
                    } else {
                        badge.to_string()
                    }),
                    accept: later(window, this.clone(), {
                        let entry = entry.clone();
                        move |root, window, cx| {
                            root.start_task(
                                entry.root.clone(),
                                entry.task.clone(),
                                None,
                                window,
                                cx,
                            )
                        }
                    }),
                }
            })
            .collect();
        let spec = PickerSpec {
            placeholder: "Run task".into(),
            source: PickerSource::Static(items),
        };
        self.show_list_picker(spec, window, cx);
    }

    pub(super) fn rerun_task(
        &mut self,
        _: &RerunTask,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.runner.last_task.clone() {
            Some(last) => self.start_task(last.root, last.task, None, window, cx),
            None => self.notice("No task has run yet", false, cx),
        }
    }

    // the task that is in front, else the last one that ran
    pub(super) fn stop_task(&mut self, _: &StopTask, _: &mut Window, cx: &mut Context<Self>) {
        let front = self
            .workspace
            .read(cx)
            .active_item()
            .and_then(|i| i.to_any().downcast::<Terminal>().ok())
            .filter(|t| t.read(cx).task_spec().is_some());
        let last = self
            .runner
            .last_task
            .as_ref()
            .map(|t| self.task_name(&t.root, &t.task.clone()))
            .or_else(|| Some(TESTS_LABEL.to_string()))
            .and_then(|label| self.task_terminal(&label, cx));
        match front.or(last) {
            Some(terminal) => terminal.read(cx).stop_task(),
            None => self.notice("No task is running", false, cx),
        }
    }

    // runs a task in its terminal tab, a new pane next to the files when it has none yet
    pub(super) fn start_task(
        &mut self,
        folder: PathBuf,
        task: tasks::Task,
        test: Option<PendingTest>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let env = |name: &str| std::env::var(name).ok();
        let expanded = match tasks::expand_task(&task, &self.var_context(cx), &env) {
            Ok(task) => task,
            Err(err) => {
                self.notice(format!("Task {}: {err}", task.label), true, cx);
                return;
            }
        };
        let label = if test.is_some() {
            TESTS_LABEL.to_string()
        } else {
            self.task_name(&folder, &task)
        };
        let spec = TaskSpec {
            label: label.clone(),
            line: expanded.shell_line(),
            cwd: expanded.working_dir(&folder),
            root: folder,
            env: expanded.env.clone(),
            matcher: expanded.matcher,
        };
        if test.is_none() {
            state::update(cx, |s| {
                state::push_recent(&mut s.recent_tasks, label.clone())
            });
            self.runner.last_task = Some(RootTask {
                root: spec.root.clone(),
                task,
            });
        }
        match &test {
            Some(test) => {
                self.runner.last_test = Some(test.clone());
                self.runner.pending.insert(label.clone(), test.clone());
                if let Some(panel) = &self.runner.panel {
                    panel.update(cx, |p, cx| p.set_running(true, cx));
                }
            }
            None => {
                self.runner.pending.remove(&label);
            }
        }
        // the problems of the last run go away with it
        if let Some(store) = &self.lsp {
            store.update(cx, |s, cx| s.set_task_problems(Vec::new(), cx));
        }
        if let Some(terminal) = self.task_terminal(&label, cx) {
            let result = terminal.update(cx, |t, cx| t.rerun(spec, cx));
            if let Err(err) = result {
                self.notice(format!("Cannot run {label}: {err}"), true, cx);
                return;
            }
            let key = task_key(&label);
            self.workspace.update(cx, |ws, cx| {
                ws.focus_key(&key, window, cx);
            });
            return;
        }
        let terminal = match Terminal::spawn_task(spec, cx) {
            Ok(terminal) => terminal,
            Err(err) => {
                self.notice(format!("Cannot run {label}: {err}"), true, cx);
                return;
            }
        };
        self.watch_terminal(&terminal, window, cx);
        cx.subscribe_in(&terminal, window, Self::on_task_finished)
            .detach();
        let item: Box<dyn workspace::ItemHandle> = Box::new(terminal);
        self.workspace
            .update(cx, |ws, cx| ws.open_beside_files(item, window, cx));
    }

    fn on_task_finished(
        &mut self,
        _: &Entity<Terminal>,
        event: &TaskFinished,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spec = event.spec.clone();
        let output = event.output.clone();
        let code = event.code;
        let test = self.runner.pending.remove(&spec.label);
        cx.spawn(async move |this, cx| {
            let work = {
                let (spec, test) = (spec.clone(), test.clone());
                cx.background_spawn(async move { analyze(&spec, &output, test.as_ref()) })
            };
            let analysis = work.await;
            this.update(cx, |this, cx| {
                this.apply_analysis(analysis, code, test.as_ref(), cx)
            })
            .ok();
        })
        .detach();
    }

    fn apply_analysis(
        &mut self,
        analysis: Analysis,
        code: i32,
        test: Option<&PendingTest>,
        cx: &mut Context<Self>,
    ) {
        if let Some(store) = &self.lsp {
            store.update(cx, |s, cx| s.set_task_problems(analysis.problems, cx));
            if let Some((failed, passed)) = analysis.failures {
                store.update(cx, |s, cx| s.update_test_failures(failed, &passed, cx));
            }
        }
        let (Some(test), Some(fresh)) = (test, analysis.tests) else {
            return;
        };
        let note = fresh
            .is_empty()
            .then(|| format!("No test results, the run ended with code {code}"));
        if test.all {
            self.runner.entries.clear();
        }
        merge(&mut self.runner.entries, fresh);
        let entries = self.runner.entries.clone();
        if let Some(panel) = &self.runner.panel {
            panel.update(cx, |p, cx| {
                p.set_running(false, cx);
                p.set_note(note, cx);
                p.set_entries(entries, cx);
            });
        }
        self.publish_marks(cx);
        cx.notify();
    }

    // gives the gutters the last result of every test
    fn publish_marks(&self, cx: &mut Context<Self>) {
        let mut marks: HashMap<PathBuf, HashMap<String, Mark>> = HashMap::new();
        for e in &self.runner.entries {
            let mark = match e.outcome {
                Outcome::Passed => Mark::Passed,
                Outcome::Failed => Mark::Failed,
                Outcome::Skipped => continue,
            };
            if let Some(file) = &e.file {
                marks
                    .entry(file.clone())
                    .or_default()
                    .insert(e.id.clone(), mark);
            }
        }
        cx.set_global(TestMarks(marks));
        cx.refresh_windows();
    }

    // tests

    pub(super) fn show_tests(&mut self, _: &ShowTests, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = true;
        state::update(cx, |s| s.sidebar_visible = true);
        self.sidebar_tab = SidebarTab::Tests;
        self.schedule_session(cx);
        cx.notify();
    }

    // builds and starts the command for a scope
    fn run_scope(
        &mut self,
        scope: Scope,
        file: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.root_of(&file) else {
            self.notice("Open a folder to run tests", false, cx);
            return;
        };
        let lang = Lang::from_path(&file).or_else(|| root_lang(&folder));
        let Some(lang) = lang else {
            self.notice("No tests found for this file", false, cx);
            return;
        };
        let report = std::env::temp_dir().join(format!(
            "neutronium-tests-{}-{}.json",
            std::process::id(),
            NEXT_REPORT.fetch_add(1, Ordering::Relaxed)
        ));
        let all = scope == Scope::All;
        match tasks::build(lang, &scope, &file, &folder, &report) {
            Ok(run) => {
                let task = run.task.clone();
                let test = PendingTest {
                    run,
                    scope,
                    file,
                    all,
                };
                self.start_task(folder, task, Some(test), window, cx);
            }
            Err(err) => self.notice(err, true, cx),
        }
    }

    pub(super) fn run_test_at_cursor(
        &mut self,
        _: &RunTestAtCursor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self.active_editor(cx).and_then(|editor| {
            let editor = editor.read(cx);
            Some((editor.test_at_cursor(cx)?, editor.path(cx)?))
        });
        match found {
            Some((case, path)) => self.run_scope(Scope::Case(case), path, window, cx),
            None => self.notice("No test at the cursor", false, cx),
        }
    }

    pub(super) fn run_tests_in_file(
        &mut self,
        _: &RunTestsInFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self.active_editor(cx).and_then(|editor| {
            let editor = editor.read(cx);
            Some((editor.test_cases(cx), editor.path(cx)?))
        });
        match found {
            Some((cases, path)) => {
                let cases: Vec<TestCase> = cases
                    .into_iter()
                    .filter(|c| c.kind == tasks::CaseKind::Test)
                    .collect();
                self.run_scope(Scope::File(cases), path, window, cx)
            }
            None => self.notice("Open a test file first", false, cx),
        }
    }

    pub(super) fn run_all_tests(
        &mut self,
        _: &RunAllTests,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = self
            .workspace
            .read(cx)
            .file_item(cx)
            .and_then(|i| i.path(cx))
            .or_else(|| self.roots.first().cloned());
        match file {
            Some(file) => self.run_scope(Scope::All, file, window, cx),
            None => self.notice("Open a folder to run tests", false, cx),
        }
    }

    pub(super) fn rerun_tests(
        &mut self,
        _: &RerunTests,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.runner.last_test.clone() {
            Some(last) => self.run_scope(last.scope, last.file, window, cx),
            None => self.notice("No test has run yet", false, cx),
        }
    }

    // a run asked for from a gutter button
    pub(super) fn on_run_request(
        &mut self,
        _: &Entity<editor::RunBus>,
        request: &RunRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !window.is_window_active() {
            return;
        }
        match request.clone() {
            RunRequest::Run { path, case } => self.run_scope(Scope::Case(case), path, window, cx),
            RunRequest::Menu { path, case } => {
                let this = cx.weak_entity();
                let run = PickerItem {
                    label: format!("Run {}", case.id()),
                    detail: None,
                    hint: Some("test".into()),
                    accept: later(window, this.clone(), {
                        let (path, case) = (path.clone(), case.clone());
                        move |root, window, cx| {
                            root.run_scope(Scope::Case(case.clone()), path.clone(), window, cx)
                        }
                    }),
                };
                let debug = PickerItem {
                    label: format!("Debug {}", case.id()),
                    detail: Some("comes with the debugger".into()),
                    hint: Some("soon".into()),
                    accept: later(window, this, |root, _, cx| {
                        root.notice("Debugging comes with the debugger", false, cx)
                    }),
                };
                let spec = PickerSpec {
                    placeholder: "Test".into(),
                    source: PickerSource::Static(vec![run, debug]),
                };
                self.show_list_picker(spec, window, cx);
            }
        }
    }

    fn on_tests_event(
        &mut self,
        _: &Entity<TestsPanel>,
        event: &TestsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TestsEvent::Open { path, id } => {
                self.open_path(path, Open::Tab, None, true, window, cx);
                if let Some(editor) = self.active_editor(cx) {
                    editor.update(cx, |e, cx| {
                        e.go_to_test(id, cx);
                    });
                }
                self.focus_active_item(window, cx);
            }
            TestsEvent::RunAll => self.run_all_tests(&RunAllTests, window, cx),
            TestsEvent::RerunLast => self.rerun_tests(&RerunTests, window, cx),
            TestsEvent::RunFile(path) => {
                // without an editor the names come from the last results
                let cases: Vec<TestCase> = match Lang::from_path(path) {
                    Some(lang) => self
                        .runner
                        .entries
                        .iter()
                        .filter(|e| e.file.as_ref() == Some(path))
                        .map(|e| TestCase {
                            kind: tasks::CaseKind::Test,
                            lang,
                            name: e.id.clone(),
                            scope: Vec::new(),
                            line: 0,
                            end_line: 0,
                        })
                        .collect(),
                    None => Vec::new(),
                };
                self.run_scope(Scope::File(cases), path.clone(), window, cx)
            }
            TestsEvent::RunTest { path, id } => {
                let scope = Scope::Named {
                    id: id.clone(),
                    suite: false,
                };
                self.run_scope(scope, path.clone(), window, cx)
            }
        }
    }

    // right click on a tile: close, split, reveal and copy, plus stop and rerun for a task
    pub(super) fn tab_menu(&mut self, item: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = self.workspace.read(cx).item_by_id(item, cx) else {
            return;
        };
        let this = cx.weak_entity();
        let mut items = Vec::new();
        let task = handle
            .to_any()
            .downcast::<Terminal>()
            .ok()
            .and_then(|terminal| Some((terminal.read(cx).task_spec().cloned()?, terminal)));
        if let Some((spec, terminal)) = task {
            if terminal.read(cx).task_status() == Some(workspace::ItemStatus::Running) {
                let stopping = terminal.clone();
                items.push(PickerItem {
                    label: "Stop task".into(),
                    detail: Some(spec.label.clone()),
                    hint: None,
                    accept: Rc::new(move |cx: &mut App| stopping.read(cx).stop_task()),
                });
            }
            let label = spec.label.clone();
            items.push(PickerItem {
                label: "Rerun task".into(),
                detail: Some(spec.label.clone()),
                hint: None,
                accept: later(window, this.clone(), move |root, window, cx| {
                    root.rerun_labelled(&label, window, cx)
                }),
            });
        }
        let entry = |label: &str, run: fn(&mut Root, EntityId, &mut Window, &mut Context<Root>)| {
            PickerItem {
                label: label.to_string(),
                detail: None,
                hint: None,
                accept: later(window, this.clone(), move |root, window, cx| {
                    run(root, item, window, cx)
                }),
            }
        };
        items.push(entry("Close", |root, item, window, cx| {
            root.workspace
                .update(cx, |ws, cx| ws.request_close_item(item, window, cx))
        }));
        items.push(entry("Close others", |root, item, window, cx| {
            root.workspace
                .update(cx, |ws, cx| ws.request_close_others(item, window, cx))
        }));
        items.push(entry("Close to the right", |root, item, window, cx| {
            root.workspace
                .update(cx, |ws, cx| ws.request_close_after(item, window, cx))
        }));
        items.push(entry("Split right", |root, item, window, cx| {
            root.workspace
                .update(cx, |ws, cx| ws.split_item_of(item, window, cx))
        }));
        if handle.path(cx).is_some() {
            items.push(entry("Reveal in file tree", |root, item, window, cx| {
                if let Some(path) = root
                    .workspace
                    .read(cx)
                    .item_by_id(item, cx)
                    .and_then(|i| i.path(cx))
                {
                    root.reveal_path(&path, window, cx)
                }
            }));
            items.push(entry("Copy path", |root, item, _, cx| {
                if let Some(path) = root
                    .workspace
                    .read(cx)
                    .item_by_id(item, cx)
                    .and_then(|i| i.path(cx))
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                        path.display().to_string(),
                    ));
                }
            }));
        }
        let spec = PickerSpec {
            placeholder: handle.title(cx).to_string(),
            source: PickerSource::Static(items),
        };
        self.show_list_picker(spec, window, cx);
    }

    fn rerun_labelled(&mut self, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        if label == TESTS_LABEL {
            return self.rerun_tests(&RerunTests, window, cx);
        }
        let found = self
            .runner
            .tasks
            .iter()
            .find(|t| self.task_name(&t.root, &t.task) == label)
            .cloned();
        match found.or_else(|| self.runner.last_task.clone()) {
            Some(entry) => self.start_task(entry.root, entry.task, None, window, cx),
            None => self.notice("Task not found", false, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{reload, windows::WindowTarget};
    use gpui::TestAppContext;
    use std::{fs, rc::Rc, time::Duration};
    use theme::Theme;
    use workspace::ItemFactory;

    fn wait_for(
        vcx: &mut gpui::VisualTestContext,
        mut done: impl FnMut(&mut gpui::VisualTestContext) -> bool,
    ) -> bool {
        for _ in 0..800 {
            std::thread::sleep(Duration::from_millis(25));
            vcx.run_until_parked();
            if done(vcx) {
                return true;
            }
        }
        false
    }

    #[test]
    fn analysis_pairs_problems_with_files_and_reads_results() {
        let dir = std::env::temp_dir().join(format!("neu-analyze-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/a.rs"), "fn main() {\n    let value = 1;\n}\n").unwrap();
        fs::write(dir.join("Cargo.toml"), "[package]\nname = \"p\"\n").unwrap();
        fs::write(dir.join("src/lib.rs"), "").unwrap();
        let spec = TaskSpec {
            label: "t".into(),
            line: String::new(),
            cwd: dir.clone(),
            root: dir.clone(),
            env: Vec::new(),
            matcher: tasks::Matcher::Rust,
        };
        let output = "warning: unused variable: `value`\n --> src/a.rs:2:9\n\nerror: elsewhere\n --> missing.rs:1:1\n";
        let analysis = analyze(&spec, output, None);
        assert_eq!(analysis.problems.len(), 1);
        let problem = &analysis.problems[0];
        assert!(problem.path.ends_with("src/a.rs"));
        assert_eq!((problem.line, problem.col, problem.len), (2, 9, 5));
        assert_eq!(problem.severity, Severity::Warning);
        assert!(analysis.tests.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    // tasks run in a real terminal pane, reuse it on rerun, feed problems and test results
    #[gpui::test]
    async fn tasks_run_in_a_terminal_and_tests_report_back(cx: &mut TestAppContext) {
        let _guard = reload::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!("neu-run-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        fs::create_dir_all(dir.join(".neutronium")).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/lib.rs"), "fn f() {}\n").unwrap();
        fs::write(dir.join("Cargo.toml"), "[package]\nname = \"p\"\n").unwrap();
        fs::write(
            dir.join(".neutronium/tasks.toml"),
            "[[task]]\nlabel = \"boom\"\ncommand = \"printf 'error: bad\\\\n --> src/lib.rs:1:4\\\\n'; exit 2\"\nproblem_matcher = \"rustc\"\n",
        )
        .unwrap();
        let dir = fs::canonicalize(&dir).unwrap();
        unsafe { std::env::set_var("HOME", dir.join("home")) };
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            editor::init(cx);
            editor::init_lsp(cx);
            files::init(cx);
            git_ui::init(cx);
            search_ui::init(cx);
            terminal::init(cx);
        });
        let factory: ItemFactory = Rc::new(|_, cx| Box::new(Editor::empty(cx)));
        let root_dir = dir.clone();
        let (root, vcx) = cx.add_window_view(|window, cx| {
            Root::new(
                WindowTarget::folder(root_dir),
                Vec::new(),
                factory,
                window,
                cx,
            )
        });
        let ws = root.read_with(vcx, |r, _| r.workspace.clone());
        let store = root.read_with(vcx, |r, _| r.lsp.clone()).unwrap();
        root.update_in(vcx, |r, w, cx| {
            r.open_path(&dir.join("src/lib.rs"), Open::Tab, None, true, w, cx)
        });

        // the user task is detected
        assert!(wait_for(vcx, |vcx| root.read_with(vcx, |r, _| {
            r.runner.tasks.iter().any(|t| t.task.label == "boom")
        })));
        let task = root.read_with(vcx, |r, _| {
            r.runner
                .tasks
                .iter()
                .find(|t| t.task.label == "boom")
                .cloned()
                .unwrap()
        });

        // it runs in a pane next to the editor and ends as failed with its problem collected
        root.update_in(vcx, |r, w, cx| {
            r.start_task(task.root.clone(), task.task.clone(), None, w, cx)
        });
        assert_eq!(ws.read_with(vcx, |ws, _| ws.pane_ids().len()), 2);
        let status = |vcx: &mut gpui::VisualTestContext| {
            ws.read_with(vcx, |ws, cx| {
                ws.item_by_key(&task_key("boom"), cx)
                    .and_then(|i| i.status(cx))
            })
        };
        assert!(wait_for(vcx, |vcx| status(vcx)
            == Some(workspace::ItemStatus::Failed(2))));
        assert!(wait_for(vcx, |vcx| {
            store.read_with(vcx, |s, _| s.counts()) == (1, 0)
        }));
        let diag = store.read_with(vcx, |s, _| s.all_diagnostics());
        assert_eq!(diag[0].1.message, "bad");
        assert_eq!(diag[0].1.range.start.line, 0);

        // a rerun reuses the terminal tab and clears the problems while it runs
        root.update_in(vcx, |r, w, cx| r.rerun_task(&RerunTask, w, cx));
        assert_eq!(ws.read_with(vcx, |ws, _| ws.pane_ids().len()), 2);
        assert_eq!(store.read_with(vcx, |s, _| s.counts()), (0, 0));
        assert!(wait_for(vcx, |vcx| status(vcx)
            == Some(workspace::ItemStatus::Failed(2))));
        assert!(wait_for(vcx, |vcx| {
            store.read_with(vcx, |s, _| s.counts()) == (1, 0)
        }));

        // a test run is parsed into results, marks and the failed count
        let script = "printf '     Running unittests src/lib.rs (target/x)\\ntest tests::ok ... ok\\ntest tests::bad ... FAILED\\n\\nfailures:\\n\\n---- tests::bad stdout ----\\nboom\\n\\nfailures:\\n    tests::bad\\n'; exit 101";
        let mut fake =
            tasks::Task::new("t", tasks::Source::Cargo, tasks::Matcher::Rust, script, &[]);
        fake.label = "test x".into();
        let run = TestRun {
            task: fake.clone(),
            framework: tasks::Framework::Cargo,
            json_out: None,
        };
        let pending = PendingTest {
            run,
            scope: Scope::All,
            file: dir.join("src/lib.rs"),
            all: true,
        };
        root.update_in(vcx, |r, w, cx| {
            r.start_task(dir.clone(), fake, Some(pending), w, cx)
        });
        let failed = wait_for(vcx, |vcx| root.read_with(vcx, |r, _| r.failed_tests()) == 1);
        let entries = root.read_with(vcx, |r, _| r.runner.entries.clone());
        let screen = ws.read_with(vcx, |ws, cx| {
            let item = ws.item_by_key(&task_key(TESTS_LABEL), cx).unwrap();
            item.to_any()
                .downcast::<Terminal>()
                .unwrap()
                .read(cx)
                .output_text()
        });
        assert!(failed, "{entries:?}\n{screen}");
        assert_eq!(entries.len(), 2);
        assert!(
            entries
                .iter()
                .any(|e| e.id == "tests::bad" && e.output == "boom")
        );
        assert!(entries[0].file.as_ref().unwrap().ends_with("src/lib.rs"));
        let mark = vcx.update(|_, cx| {
            let file = dir.join("src/lib.rs");
            cx.try_global::<TestMarks>().unwrap().0[&file]["tests::bad"]
        });
        assert_eq!(mark, Mark::Failed);
        // the test terminal is a single shared tab
        assert!(ws.read_with(vcx, |ws, cx| {
            ws.item_by_key(&task_key(TESTS_LABEL), cx).is_some()
        }));

        let _ = fs::remove_dir_all(&dir);
    }

    // the whole flow on a real cargo project: build, compile error, single test, failing test
    #[gpui::test]
    #[ignore = "runs cargo"]
    async fn cargo_project_end_to_end(cx: &mut TestAppContext) {
        let _guard = reload::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        cx.executor().allow_parking();
        let real_home = std::env::var("HOME").unwrap();
        unsafe {
            std::env::set_var("RUSTUP_HOME", format!("{real_home}/.rustup"));
            std::env::set_var("CARGO_HOME", format!("{real_home}/.cargo"));
        }
        let dir = std::env::temp_dir().join(format!("neu-e2e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"fix\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let good = "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn adds() {\n        assert_eq!(add(1, 2), 3);\n    }\n\n    #[test]\n    fn breaks() {\n        assert_eq!(add(1, 1), 3);\n    }\n}\n";
        let lib = dir.join("src/lib.rs");
        fs::write(&lib, good).unwrap();
        let dir = fs::canonicalize(&dir).unwrap();
        let lib = dir.join("src/lib.rs");
        unsafe { std::env::set_var("HOME", dir.join("home")) };
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            editor::init(cx);
            editor::init_lsp(cx);
            files::init(cx);
            git_ui::init(cx);
            search_ui::init(cx);
            terminal::init(cx);
        });
        let factory: ItemFactory = Rc::new(|_, cx| Box::new(Editor::empty(cx)));
        let root_dir = dir.clone();
        let (root, vcx) = cx.add_window_view(|window, cx| {
            Root::new(
                WindowTarget::folder(root_dir),
                Vec::new(),
                factory,
                window,
                cx,
            )
        });
        let ws = root.read_with(vcx, |r, _| r.workspace.clone());
        let store = root.read_with(vcx, |r, _| r.lsp.clone()).unwrap();
        let status = |vcx: &mut gpui::VisualTestContext, label: &str| {
            ws.read_with(vcx, |ws, cx| {
                ws.item_by_key(&task_key(label), cx)
                    .and_then(|i| i.status(cx))
            })
        };
        let task_named = |vcx: &mut gpui::VisualTestContext, label: &str| {
            root.read_with(vcx, |r, _| {
                r.runner
                    .tasks
                    .iter()
                    .find(|t| t.task.label == label)
                    .cloned()
            })
        };
        assert!(wait_for(vcx, |vcx| task_named(vcx, "cargo build").is_some()));

        // a clean build succeeds
        let build = task_named(vcx, "cargo build").unwrap();
        root.update_in(vcx, |r, w, cx| {
            r.start_task(build.root.clone(), build.task.clone(), None, w, cx)
        });
        assert!(wait_for(vcx, |vcx| status(vcx, "cargo build")
            == Some(workspace::ItemStatus::Success)));

        // a type error ends the build and lands in the diagnostics with its location
        fs::write(&lib, good.replace("a + b", "a + \"b\"")).unwrap();
        root.update_in(vcx, |r, w, cx| {
            r.start_task(build.root.clone(), build.task.clone(), None, w, cx)
        });
        assert!(wait_for(vcx, |vcx| matches!(
            status(vcx, "cargo build"),
            Some(workspace::ItemStatus::Failed(_))
        )));
        assert!(wait_for(vcx, |vcx| store
            .read_with(vcx, |s, _| s.counts().0)
            >= 1));
        let diags = store.read_with(vcx, |s, _| s.all_diagnostics());
        assert_eq!(diags[0].0, lib);
        assert_eq!(diags[0].1.range.start.line, 1);
        fs::write(&lib, good).unwrap();

        // one test from the cursor runs alone and shows its result
        root.update_in(vcx, |r, w, cx| {
            r.open_path(&lib, Open::Tab, None, true, w, cx)
        });
        vcx.run_until_parked();
        let editor = root.read_with(vcx, |r, cx| r.active_editor(cx)).unwrap();
        assert!(wait_for(vcx, |vcx| editor
            .read_with(vcx, |e, cx| e.test_cases(cx).len())
            == 3));
        editor.update_in(vcx, |e, _, cx| e.go_to(11, 1, cx));
        root.update_in(vcx, |r, w, cx| {
            r.run_test_at_cursor(&RunTestAtCursor, w, cx)
        });
        assert!(wait_for(vcx, |vcx| root
            .read_with(vcx, |r, _| r.runner.entries.len())
            == 1));
        let entries = root.read_with(vcx, |r, _| r.runner.entries.clone());
        assert_eq!(entries[0].id, "tests::adds");
        assert_eq!(entries[0].outcome, Outcome::Passed);
        assert_eq!(entries[0].file.as_deref(), Some(lib.as_path()));

        // the failing one reports its output and a problem at the assert
        editor.update_in(vcx, |e, _, cx| e.go_to(16, 1, cx));
        root.update_in(vcx, |r, w, cx| {
            r.run_test_at_cursor(&RunTestAtCursor, w, cx)
        });
        let failed = wait_for(vcx, |vcx| root.read_with(vcx, |r, _| r.failed_tests()) == 1);
        let entries = root.read_with(vcx, |r, _| r.runner.entries.clone());
        let screen = ws.read_with(vcx, |ws, cx| {
            let item = ws.item_by_key(&task_key(TESTS_LABEL), cx).unwrap();
            item.to_any()
                .downcast::<Terminal>()
                .unwrap()
                .read(cx)
                .output_text()
        });
        assert!(failed, "{entries:?}\n{screen}");
        assert_eq!(entries.len(), 2);
        let bad = entries.iter().find(|e| e.id == "tests::breaks").unwrap();
        assert!(bad.output.contains("left: 2"), "{}", bad.output);
        assert!(wait_for(vcx, |vcx| store
            .read_with(vcx, |s, _| s.counts().0)
            >= 1));
        let _ = fs::remove_dir_all(&dir);
    }
}
