use std::{
    ops::Range,
    path::{Path, PathBuf},
};

use gpui::{
    App, ClickEvent, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    UniformListScrollHandle, Window, div, prelude::*, px, svg, uniform_list,
};
use tasks::Outcome;
use theme::Theme;

const ROW_HEIGHT: f32 = 24.;
// lines of a failure shown under its test
const OUTPUT_LINES: usize = 8;

// one test of the last runs
#[derive(Clone, Debug, PartialEq)]
pub struct TestEntry {
    pub file: Option<PathBuf>,
    // the name inside its file
    pub id: String,
    pub outcome: Outcome,
    pub duration_ms: Option<f64>,
    pub output: String,
}

pub enum TestsEvent {
    Open { path: PathBuf, id: String },
    RunAll,
    RerunLast,
    RunFile(PathBuf),
    RunTest { path: PathBuf, id: String },
}

impl EventEmitter<TestsEvent> for TestsPanel {}

enum Row {
    // the name of a root, only when the window has several
    Root(String),
    Group {
        file: Option<PathBuf>,
        passed: usize,
        failed: usize,
    },
    Test(usize),
    Output(String),
}

// results of the last test runs grouped by file
pub struct TestsPanel {
    roots: Vec<PathBuf>,
    entries: Vec<TestEntry>,
    only_failed: bool,
    running: bool,
    // what the panel says when it has nothing to list
    note: Option<String>,
    rows: Vec<Row>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

// the results of a run on top of the ones kept: same test replaces, new ones are added
pub fn merge(entries: &mut Vec<TestEntry>, fresh: Vec<TestEntry>) {
    for entry in fresh {
        match entries
            .iter_mut()
            .find(|e| e.file == entry.file && e.id == entry.id)
        {
            Some(old) => *old = entry,
            None => entries.push(entry),
        }
    }
}

pub fn failed_count(entries: &[TestEntry]) -> usize {
    entries
        .iter()
        .filter(|e| e.outcome == Outcome::Failed)
        .count()
}

impl TestsPanel {
    pub fn new(roots: Vec<PathBuf>, cx: &mut Context<Self>) -> Self {
        Self {
            roots,
            entries: Vec::new(),
            only_failed: false,
            running: false,
            note: None,
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    pub fn set_roots(&mut self, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.roots = roots;
        self.rebuild();
        cx.notify();
    }

    pub fn set_entries(&mut self, entries: Vec<TestEntry>, cx: &mut Context<Self>) {
        self.entries = entries;
        self.rebuild();
        cx.notify();
    }

    pub fn set_running(&mut self, running: bool, cx: &mut Context<Self>) {
        self.running = running;
        cx.notify();
    }

    pub fn set_note(&mut self, note: Option<String>, cx: &mut Context<Self>) {
        self.note = note;
        cx.notify();
    }

    fn rebuild(&mut self) {
        let mut order: Vec<Option<PathBuf>> = Vec::new();
        for entry in &self.entries {
            if !order.contains(&entry.file) {
                order.push(entry.file.clone());
            }
        }
        // files group under their root, in the order of the roots
        let root_of = |file: &Option<PathBuf>| {
            file.as_deref()
                .and_then(|f| roots::index_for(&self.roots, f))
                .unwrap_or(usize::MAX)
        };
        order.sort_by(|a, b| (root_of(a), a).cmp(&(root_of(b), b)));
        let multi = self.roots.len() > 1;
        let mut rows = Vec::new();
        let mut current_root = None;
        for file in order {
            let in_file: Vec<usize> = (0..self.entries.len())
                .filter(|&ix| self.entries[ix].file == file)
                .collect();
            let count = |outcome| {
                in_file
                    .iter()
                    .filter(|&&ix| self.entries[ix].outcome == outcome)
                    .count()
            };
            let (passed, failed) = (count(Outcome::Passed), count(Outcome::Failed));
            let shown: Vec<usize> = in_file
                .into_iter()
                .filter(|&ix| !self.only_failed || self.entries[ix].outcome == Outcome::Failed)
                .collect();
            if shown.is_empty() {
                continue;
            }
            let root = root_of(&file);
            if multi && current_root != Some(root) {
                current_root = Some(root);
                rows.push(Row::Root(
                    self.roots
                        .get(root)
                        .map_or_else(|| "other".to_string(), |r| roots::folder_name(r)),
                ));
            }
            rows.push(Row::Group {
                file,
                passed,
                failed,
            });
            for ix in shown {
                rows.push(Row::Test(ix));
                let entry = &self.entries[ix];
                if entry.outcome == Outcome::Failed {
                    rows.extend(
                        entry
                            .output
                            .lines()
                            .filter(|l| !l.trim().is_empty())
                            .take(OUTPUT_LINES)
                            .map(|l| Row::Output(l.to_string())),
                    );
                }
            }
        }
        self.rows = rows;
    }

    fn relative(&self, file: &Path) -> String {
        let root = roots::root_for(&self.roots, file);
        file.strip_prefix(root.unwrap_or(Path::new("")))
            .unwrap_or(file)
            .display()
            .to_string()
    }

    fn summary(&self) -> String {
        let count = |outcome| self.entries.iter().filter(|e| e.outcome == outcome).count();
        let (passed, failed, skipped) = (
            count(Outcome::Passed),
            count(Outcome::Failed),
            count(Outcome::Skipped),
        );
        if self.running {
            return "Running".into();
        }
        if self.entries.is_empty() {
            return self
                .note
                .clone()
                .unwrap_or_else(|| "No test runs yet".into());
        }
        let mut text = format!("{passed} passed, {failed} failed");
        if skipped > 0 {
            text.push_str(&format!(", {skipped} skipped"));
        }
        text
    }

    fn button(
        id: &'static str,
        icon: &'static str,
        theme: &Theme,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(22.))
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(theme.hover))
            .on_click(on_click)
            .child(svg().path(icon).size(px(14.)).text_color(theme.muted_fg))
    }

    fn render_row(&self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let base = div()
            .id(("test-row", ix))
            .h(px(ROW_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .text_xs();
        match &self.rows[ix] {
            Row::Root(name) => base
                .bg(theme.hover)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .child(name.to_uppercase())
                .into_any_element(),
            Row::Group {
                file,
                passed,
                failed,
            } => {
                let label: SharedString = match file {
                    Some(file) => self.relative(file).into(),
                    None => "other".into(),
                };
                let run = file.clone();
                base.bg(theme.mantle)
                    .text_color(theme.fg)
                    .child(div().flex_1().min_w_0().overflow_hidden().child(label))
                    .child(
                        div()
                            .flex_none()
                            .text_color(if *failed > 0 {
                                theme.task_failed
                            } else {
                                theme.task_success
                            })
                            .child(format!("{passed}/{}", passed + failed)),
                    )
                    .when_some(run, |d, file| {
                        d.child(Self::button(
                            "run-file",
                            "icons/play.svg",
                            theme,
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(TestsEvent::RunFile(file.clone()))
                            }),
                        ))
                    })
                    .into_any_element()
            }
            Row::Test(entry) => {
                let e = &self.entries[*entry];
                let (glyph, color) = match e.outcome {
                    Outcome::Passed => ("\u{2713}", theme.task_success),
                    Outcome::Failed => ("\u{2717}", theme.task_failed),
                    Outcome::Skipped => ("\u{2212}", theme.muted_fg),
                };
                let target = e.file.clone().map(|f| (f, e.id.clone()));
                let open = target.clone();
                let duration = e.duration_ms.map(|ms| {
                    if ms >= 1000.0 {
                        format!("{:.1}s", ms / 1000.0)
                    } else {
                        format!("{ms:.0}ms")
                    }
                });
                base.pl_4()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.hover))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some((path, id)) = open.clone() {
                            cx.emit(TestsEvent::Open { path, id });
                        }
                    }))
                    .child(div().flex_none().text_color(color).child(glyph))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(e.id.clone()),
                    )
                    .children(
                        duration.map(|d| div().flex_none().text_color(theme.muted_fg).child(d)),
                    )
                    .when_some(target, |d, (path, id)| {
                        d.child(Self::button(
                            "run-test",
                            "icons/play.svg",
                            theme,
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(TestsEvent::RunTest {
                                    path: path.clone(),
                                    id: id.clone(),
                                });
                                cx.stop_propagation();
                            }),
                        ))
                    })
                    .into_any_element()
            }
            Row::Output(line) => base
                .pl(px(30.))
                .text_color(theme.muted_fg)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(line.clone()),
                )
                .into_any_element(),
        }
    }
}

impl Focusable for TestsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TestsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let count = self.rows.len();
        let list = cx.processor(|this: &mut Self, range: Range<usize>, _, cx| {
            let theme = cx.global::<Theme>().clone();
            range
                .map(|ix| this.render_row(ix, &theme, cx))
                .collect::<Vec<_>>()
        });
        let only_failed = self.only_failed;
        div()
            .id("tests-panel")
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_xs()
                            .text_color(if failed_count(&self.entries) > 0 && !self.running {
                                theme.task_failed
                            } else {
                                theme.muted_fg
                            })
                            .child(self.summary()),
                    )
                    .child(
                        div()
                            .id("only-failed")
                            .flex_none()
                            .px_2()
                            .h(px(22.))
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_xs()
                            .border_1()
                            .border_color(if only_failed {
                                theme.accent
                            } else {
                                gpui::transparent_black()
                            })
                            .text_color(if only_failed {
                                theme.accent
                            } else {
                                theme.muted_fg
                            })
                            .hover(|s| s.bg(theme.hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.only_failed = !this.only_failed;
                                this.rebuild();
                                cx.notify();
                            }))
                            .child("Failed"),
                    )
                    .child(Self::button(
                        "rerun-last",
                        "icons/refresh.svg",
                        &theme,
                        cx.listener(|_, _, _, cx| cx.emit(TestsEvent::RerunLast)),
                    ))
                    .child(Self::button(
                        "run-all",
                        "icons/play.svg",
                        &theme,
                        cx.listener(|_, _, _, cx| cx.emit(TestsEvent::RunAll)),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(theme.surface0)
                    .child(
                        uniform_list("test-rows", count, list)
                            .size_full()
                            .track_scroll(self.scroll.clone()),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(file: &str, id: &str, outcome: Outcome) -> TestEntry {
        TestEntry {
            file: Some(file.into()),
            id: id.into(),
            outcome,
            duration_ms: None,
            output: if outcome == Outcome::Failed {
                "boom\n\nsecond line".into()
            } else {
                String::new()
            },
        }
    }

    #[test]
    fn merging_replaces_the_same_test_and_keeps_the_rest() {
        let mut kept = vec![
            entry("/r/a.rs", "one", Outcome::Failed),
            entry("/r/a.rs", "two", Outcome::Passed),
        ];
        merge(
            &mut kept,
            vec![
                entry("/r/a.rs", "one", Outcome::Passed),
                entry("/r/b.rs", "x", Outcome::Passed),
            ],
        );
        assert_eq!(kept.len(), 3);
        assert_eq!(kept[0].outcome, Outcome::Passed);
        assert_eq!(failed_count(&kept), 0);
    }

    #[gpui::test]
    fn rows_group_by_file_and_the_filter_keeps_failures(cx: &mut gpui::TestAppContext) {
        let panel = cx.new(|cx| TestsPanel::new(vec!["/r".into()], cx));
        panel.update(cx, |p, cx| {
            p.set_entries(
                vec![
                    entry("/r/b.rs", "x", Outcome::Passed),
                    entry("/r/a.rs", "one", Outcome::Failed),
                    entry("/r/a.rs", "two", Outcome::Passed),
                ],
                cx,
            )
        });
        // a.rs: header, two tests, the two lines of output of the failure; b.rs: header, one test
        assert_eq!(panel.read_with(cx, |p, _| p.rows.len()), 7);
        panel.update(cx, |p, cx| {
            p.only_failed = true;
            p.rebuild();
            cx.notify();
        });
        // header, the failed test and its output
        assert_eq!(panel.read_with(cx, |p, _| p.rows.len()), 4);
        assert_eq!(
            panel.read_with(cx, |p, _| p.summary()),
            "2 passed, 1 failed"
        );
    }

    #[gpui::test]
    fn several_roots_get_a_header_each(cx: &mut gpui::TestAppContext) {
        let panel = cx.new(|cx| TestsPanel::new(vec!["/a".into(), "/b".into()], cx));
        panel.update(cx, |p, cx| {
            p.set_entries(
                vec![
                    entry("/b/x.rs", "one", Outcome::Passed),
                    entry("/a/y.rs", "two", Outcome::Passed),
                ],
                cx,
            )
        });
        // a: root, group, test; b: root, group, test
        assert_eq!(panel.read_with(cx, |p, _| p.rows.len()), 6);
        assert!(panel.read_with(cx, |p, _| matches!(&p.rows[0], Row::Root(n) if n == "a")));
        assert_eq!(
            panel.read_with(cx, |p, _| p.relative(Path::new("/b/x.rs"))),
            "x.rs"
        );
    }
}
