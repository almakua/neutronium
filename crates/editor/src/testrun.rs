use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, Global, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Styled, div, px,
};
use tasks::{CaseKind, TestCase};
use theme::Theme;

use crate::{
    Editor,
    selection::{Selection, SelectionSet},
};

// the gutter button of a test was used
#[derive(Clone, Debug)]
pub enum RunRequest {
    Run { path: PathBuf, case: TestCase },
    // right click: the owner offers run and debug
    Menu { path: PathBuf, case: TestCase },
}

// where editors report test run requests, the app listens
pub struct RunBus;

impl EventEmitter<RunRequest> for RunBus {}

struct GlobalBus(Entity<RunBus>);

impl Global for GlobalBus {}

pub fn run_bus(cx: &mut App) -> Entity<RunBus> {
    if let Some(bus) = cx.try_global::<GlobalBus>() {
        return bus.0.clone();
    }
    let bus = cx.new(|_| RunBus);
    cx.set_global(GlobalBus(bus.clone()));
    bus
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Passed,
    Failed,
}

// the last result of tests by file and name inside the file, set by the app
#[derive(Default)]
pub struct TestMarks(pub HashMap<PathBuf, HashMap<String, Mark>>);

impl Global for TestMarks {}

impl Editor {
    // the tests and test groups found in the file
    pub fn test_cases(&self, cx: &App) -> Vec<TestCase> {
        if self.mini.is_some() {
            return Vec::new();
        }
        self.buffer.read(cx).syntax().tests().to_vec()
    }

    // the innermost test around the cursor, else the innermost group
    pub fn test_at_cursor(&self, cx: &App) -> Option<TestCase> {
        let text = self.buffer.read(cx).text();
        let (line, _) = text.point(self.selections.primary().head);
        let cases = self.test_cases(cx);
        let around = |kind: CaseKind| {
            cases
                .iter()
                .filter(|c| c.kind == kind && c.line <= line && line <= c.end_line)
                .max_by_key(|c| c.line)
                .cloned()
        };
        around(CaseKind::Test).or_else(|| around(CaseKind::Suite))
    }

    // moves the cursor to the test with this name inside the file
    pub fn go_to_test(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(case) = self.test_cases(cx).into_iter().find(|c| c.id() == id) else {
            return false;
        };
        let text = self.text(cx);
        let line = case.line.min(text.line_count().saturating_sub(1));
        self.center_reveal = true;
        self.set_selections(
            SelectionSet::single(Selection::cursor(text.line_start(line))),
            cx,
        );
        true
    }

    fn request_run(&mut self, case: TestCase, menu: bool, cx: &mut Context<Self>) {
        let Some(path) = self.buffer.read(cx).path().map(Path::to_path_buf) else {
            return;
        };
        let request = if menu {
            RunRequest::Menu { path, case }
        } else {
            RunRequest::Run { path, case }
        };
        let bus = run_bus(cx);
        bus.update(cx, |_, cx| cx.emit(request));
    }

    // the run button of a line that starts a test: a play sign, or the last result
    pub(crate) fn test_gutter(
        &self,
        line: usize,
        tests: &[TestCase],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let case = tests.iter().find(|c| c.line == line)?.clone();
        let mark = self
            .buffer
            .read(cx)
            .path()
            .and_then(|path| cx.try_global::<TestMarks>()?.0.get(path)?.get(&case.id()))
            .copied();
        let (glyph, color) = match mark {
            None => ("\u{25b6}", theme.accent),
            Some(Mark::Passed) => ("\u{2713}", theme.task_success),
            Some(Mark::Failed) => ("\u{2717}", theme.task_failed),
        };
        let menu_case = case.clone();
        Some(
            div()
                .id(("test-run", line))
                .absolute()
                .top_0()
                .left(px(24.))
                .w(px(14.))
                .cursor_pointer()
                .text_size(px(9.))
                .text_color(color)
                .child(glyph)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.request_run(case.clone(), false, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.request_run(menu_case.clone(), true, cx);
                    }),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn editor(cx: &mut TestAppContext, name: &str, source: &str) -> Entity<Editor> {
        let dir = std::env::temp_dir().join(format!("neu-testrun-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, source).unwrap();
        cx.update(|cx| {
            cx.set_global(theme::Theme::dark());
            Editor::open(&path, cx).unwrap()
        })
    }

    const SRC: &str = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {\n        assert!(true);\n    }\n\n    #[test]\n    fn subs() {}\n}\n";

    #[gpui::test]
    async fn tests_are_found_and_the_cursor_picks_one(cx: &mut TestAppContext) {
        let editor = editor(cx, "a.rs", SRC);
        cx.run_until_parked();
        let ids = editor.read_with(cx, |e, cx| {
            e.test_cases(cx).iter().map(|c| c.id()).collect::<Vec<_>>()
        });
        assert_eq!(ids, ["tests", "tests::adds", "tests::subs"]);
        editor.update(cx, |e, cx| e.go_to(5, 1, cx));
        let at = editor.read_with(cx, |e, cx| e.test_at_cursor(cx).map(|c| c.id()));
        assert_eq!(at.as_deref(), Some("tests::adds"));
        // outside every test the group is picked
        editor.update(cx, |e, cx| e.go_to(7, 1, cx));
        let at = editor.read_with(cx, |e, cx| e.test_at_cursor(cx).map(|c| c.id()));
        assert_eq!(at.as_deref(), Some("tests"));
        editor.update(cx, |e, cx| assert!(e.go_to_test("tests::subs", cx)));
        let line = editor.read_with(cx, |e, cx| e.text(cx).point(e.selections.primary().head).0);
        assert_eq!(line, 8);
        editor.update(cx, |e, cx| assert!(!e.go_to_test("nope", cx)));
    }

    #[gpui::test]
    async fn the_gutter_button_reports_on_the_bus(cx: &mut TestAppContext) {
        let editor = editor(cx, "b.rs", SRC);
        cx.run_until_parked();
        let seen: std::rc::Rc<std::cell::RefCell<Vec<String>>> = Default::default();
        let log = seen.clone();
        cx.update(|cx| {
            let bus = run_bus(cx);
            cx.subscribe(&bus, move |_, event: &RunRequest, _| {
                if let RunRequest::Run { case, .. } = event {
                    log.borrow_mut().push(case.id());
                }
            })
            .detach();
        });
        let case = editor.read_with(cx, |e, cx| e.test_cases(cx)[1].clone());
        editor.update(cx, |e, cx| e.request_run(case, false, cx));
        assert_eq!(*seen.borrow(), ["tests::adds"]);
    }
}
