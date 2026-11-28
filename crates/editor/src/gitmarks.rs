use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, Global, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Styled, div, prelude::*, px,
};
use theme::Theme;

use crate::{
    Editor,
    edit::Plan,
    history::EditKind,
    selection::{Selection, SelectionSet},
};

const DEBOUNCE: Duration = Duration::from_millis(200);
// files bigger than this get no gutter markers
const MAX_BYTES: usize = 2 * 1024 * 1024;

// emitted whenever the repository changed, editors re-read the index
pub struct GitEpoch;

impl EventEmitter<()> for GitEpoch {}

struct EpochHandle(Entity<GitEpoch>);

impl Global for EpochHandle {}

pub(crate) fn init(cx: &mut App) {
    let epoch = cx.new(|_| GitEpoch);
    cx.set_global(EpochHandle(epoch));
}

// tells every editor that the index or HEAD moved
pub fn git_changed(cx: &mut App) {
    if let Some(handle) = cx.try_global::<EpochHandle>() {
        let epoch = handle.0.clone();
        epoch.update(cx, |_, cx| cx.emit(()));
    }
}

pub(crate) fn epoch(cx: &App) -> Option<Entity<GitEpoch>> {
    cx.try_global::<EpochHandle>().map(|h| h.0.clone())
}

// changes of the buffer against the index, shown in the gutter
pub(crate) struct GitMarks {
    pub workdir: PathBuf,
    pub rel: PathBuf,
    pub index: Arc<String>,
    pub hunks: Vec<git::Hunk>,
    // hunk whose popover is open
    pub popover: Option<usize>,
}

impl Editor {
    // finds the repository of the file, reads its staged text and computes the markers
    pub(crate) fn load_git(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.buffer.read(cx).path().map(Path::to_path_buf) else {
            return;
        };
        let text = self.buffer_string(cx);
        if text.len() > MAX_BYTES {
            self.marks = None;
            return;
        }
        self.marks_task = Some(cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    let repo = git::Repo::discover(path.parent()?)?;
                    let rel = path.strip_prefix(repo.workdir()).ok()?.to_path_buf();
                    let index = repo.index_text(&rel)?;
                    let hunks = git::diff_texts(&index, &text);
                    Some((repo.workdir().to_path_buf(), rel, index, hunks))
                })
                .await;
            this.update(cx, |this, cx| {
                this.marks = found.map(|(workdir, rel, index, hunks)| GitMarks {
                    workdir,
                    rel,
                    index: Arc::new(index),
                    hunks,
                    popover: None,
                });
                cx.notify();
            })
            .ok();
        }));
    }

    // recomputes the markers shortly after the last edit
    pub(crate) fn schedule_marks(&mut self, cx: &mut Context<Self>) {
        let Some(marks) = &mut self.marks else { return };
        marks.popover = None;
        let index = marks.index.clone();
        self.marks_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let Ok(text) = this.update(cx, |this, cx| this.buffer_string(cx)) else {
                return;
            };
            if text.len() > MAX_BYTES {
                return;
            }
            let hunks = cx
                .background_spawn(async move { git::diff_texts(&index, &text) })
                .await;
            this.update(cx, |this, cx| {
                if let Some(marks) = &mut this.marks {
                    marks.hunks = hunks;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub(crate) fn buffer_string(&self, cx: &App) -> String {
        let text = self.buffer.read(cx).text();
        text.text_for_range(0..text.len())
    }

    // hunk covering a 0 based line, with its position in the list
    pub(crate) fn hunk_at_line(&self, line: usize) -> Option<usize> {
        let marks = self.marks.as_ref()?;
        let ix = marks
            .hunks
            .partition_point(|h| h.new_pos() + h.added().max(1) <= line);
        let hunk = marks.hunks.get(ix)?;
        let covers = if hunk.added() > 0 {
            hunk.new_pos() <= line
        } else {
            hunk.new_pos() == line
        };
        covers.then_some(ix)
    }

    pub(crate) fn open_popover(&mut self, hunk: usize, cx: &mut Context<Self>) {
        if let Some(marks) = &mut self.marks {
            marks.popover = if marks.popover == Some(hunk) {
                None
            } else {
                Some(hunk)
            };
            cx.notify();
        }
    }

    pub(crate) fn close_popover(&mut self, cx: &mut Context<Self>) {
        if let Some(marks) = &mut self.marks
            && marks.popover.take().is_some()
        {
            cx.notify();
        }
    }

    // puts the staged lines of the hunk back into the buffer
    pub(crate) fn revert_hunk(&mut self, hunk: usize, cx: &mut Context<Self>) {
        let Some(h) = self.marks.as_ref().and_then(|m| m.hunks.get(hunk)).cloned() else {
            return;
        };
        let text = self.text(cx);
        let line_count = text.line_count();
        let start_line = h.new_pos().min(line_count);
        let end_line = (h.new_pos() + h.added()).min(line_count);
        let start = text.line_start(start_line);
        let end = if end_line >= line_count {
            text.len()
        } else {
            text.line_start(end_line)
        };
        let mut restored: String = h
            .lines
            .iter()
            .filter(|l| l.kind == git::LineKind::Removed)
            .map(|l| format!("{}\n", l.text))
            .collect();
        // the replaced range ran to the end of a file without a final newline
        if end == text.len() && end > start && text.char_at(end - 1) != Some('\n') {
            restored.pop();
        }
        let plan = Plan {
            edits: vec![(start..end, restored)],
            selections: SelectionSet::single(Selection::cursor(start)),
            kind: EditKind::Other,
        };
        self.apply_plan(plan, cx);
        self.close_popover(cx);
    }

    // stages the hunk by applying it to the index, the buffer does not need to be saved
    pub(crate) fn stage_hunk(&mut self, hunk: usize, cx: &mut Context<Self>) {
        let Some(marks) = &self.marks else { return };
        let Some(h) = marks.hunks.get(hunk).cloned() else {
            return;
        };
        let workdir = marks.workdir.clone();
        let patch = git::hunk_patch(&marks.rel.to_string_lossy(), &h);
        self.close_popover(cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { git::apply_patch(&workdir, &patch, true, false) })
                .await;
            if let Err(err) = result {
                eprintln!("cannot stage the hunk: {err}");
            }
            cx.update(git_changed).ok();
            this.update(cx, |this, cx| this.load_git(cx)).ok();
        })
        .detach();
    }

    // conflict blocks of the buffer, cached per version
    pub(crate) fn conflict_blocks(&mut self, cx: &App) -> Vec<crate::conflicts::Conflict> {
        let buffer = self.buffer.read(cx);
        let version = buffer.version();
        if let Some((v, blocks)) = &self.conflicts
            && *v == version
        {
            return blocks.clone();
        }
        let text = buffer.text();
        let blocks = if self.mini.is_some() {
            Vec::new()
        } else {
            let lines: Vec<String> = (0..text.line_count()).map(|i| text.line(i)).collect();
            crate::conflicts::find(lines.iter().map(String::as_str))
        };
        self.conflicts = Some((version, blocks.clone()));
        blocks
    }

    // replaces a conflict block with one side, the other, or both
    pub(crate) fn accept_conflict(
        &mut self,
        start_line: usize,
        accept: crate::conflicts::Accept,
        cx: &mut Context<Self>,
    ) {
        let Some(block) = self
            .conflict_blocks(cx)
            .into_iter()
            .find(|c| c.start == start_line)
        else {
            return;
        };
        let text = self.text(cx);
        let owned: Vec<String> = (0..text.line_count()).map(|i| text.line(i)).collect();
        let lines: Vec<&str> = owned.iter().map(String::as_str).collect();
        let mut replacement: String = crate::conflicts::resolve(&lines, block, accept)
            .iter()
            .map(|l| format!("{l}\n"))
            .collect();
        let from = text.line_start(block.start);
        let to = if block.end + 1 >= text.line_count() {
            text.len()
        } else {
            text.line_start(block.end + 1)
        };
        if to == text.len() && text.char_at(to.saturating_sub(1)) != Some('\n') {
            replacement.pop();
        }
        let plan = Plan {
            edits: vec![(from..to, replacement)],
            selections: SelectionSet::single(Selection::cursor(from)),
            kind: EditKind::Other,
        };
        self.apply_plan(plan, cx);
    }

    // thin bar or triangle at the left edge of a gutter row
    pub(crate) fn gutter_marker(
        &self,
        line: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ix = self.hunk_at_line(line)?;
        let hunk = &self.marks.as_ref()?.hunks[ix];
        let lh = self.line_height;
        let (color, deleted) = if hunk.added() == 0 {
            (theme.git_deleted, true)
        } else if hunk.removed() == 0 {
            (theme.git_added, false)
        } else {
            (theme.git_modified, false)
        };
        let marker = div()
            .id(("gutter-marker", line))
            .absolute()
            .top_0()
            .left_0()
            .w(px(8.))
            .h(lh)
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_popover(ix, cx);
                }),
            );
        Some(if deleted {
            marker
                .child(
                    div()
                        .absolute()
                        .top(px(-5.))
                        .left(px(-1.))
                        .text_size(px(10.))
                        .text_color(color)
                        .child("\u{25b6}"),
                )
                .into_any_element()
        } else {
            marker
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left(px(2.))
                        .w(px(3.))
                        .h(lh)
                        .bg(color),
                )
                .into_any_element()
        })
    }

    // the popover with the change and its revert and stage buttons
    pub(crate) fn render_popover(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let marks = self.marks.as_ref()?;
        let ix = marks.popover?;
        let hunk = marks.hunks.get(ix)?;
        let lh = self.line_height;
        let offset = self.scroll.0.borrow().base_handle.offset().y;
        let text = self.text(cx);
        let line = hunk.new_pos().min(text.line_count().saturating_sub(1));
        let (row, _) = self.wrap.offset_to_row(&text, text.line_start(line));
        let top = lh * (row as f32 + hunk.added().max(1) as f32) + offset;
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded(px(4.))
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .cursor_pointer()
                .hover(|s| s.bg(theme.hover))
                .child(label)
        };
        let lines = hunk.lines.iter().filter_map(|line| {
            let (sign, bg) = match line.kind {
                git::LineKind::Removed => ("-", theme.diff_removed_bg),
                git::LineKind::Added => ("+", theme.diff_added_bg),
                _ => return None,
            };
            Some(
                div()
                    .px_2()
                    .bg(bg)
                    .whitespace_nowrap()
                    .child(format!("{sign} {}", line.text)),
            )
        });
        Some(
            div()
                .absolute()
                .top(top.max(px(0.)))
                .left(self.gutter_w)
                .max_w(px(640.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.panel_bg)
                .shadow_md()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .p_1()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            button("hunk-revert", "Revert").on_click(
                                cx.listener(move |this, _, _, cx| this.revert_hunk(ix, cx)),
                            ),
                        )
                        .child(
                            button("hunk-stage", "Stage").on_click(
                                cx.listener(move |this, _, _, cx| this.stage_hunk(ix, cx)),
                            ),
                        ),
                )
                .child(div().max_h(px(240.)).overflow_hidden().children(lines))
                .into_any_element(),
        )
    }
}

impl Editor {
    // "Accept ours | theirs | both" shown on the opening marker of a conflict
    pub(crate) fn conflict_actions(
        &self,
        start: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::conflicts::Accept;
        let button =
            |id: &'static str, label: &'static str, accept: Accept, cx: &mut Context<Self>| {
                div()
                    .id((id, start))
                    .px_1()
                    .rounded(px(3.))
                    .cursor_pointer()
                    .text_color(theme.accent)
                    .hover(|s| s.bg(theme.hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.accept_conflict(start, accept, cx);
                        }),
                    )
                    .child(label)
            };
        div()
            .absolute()
            .top_0()
            .right(px(12.))
            .h(self.line_height)
            .flex()
            .items_center()
            .gap_1()
            .text_xs()
            .child(button("accept-ours", "Accept ours", Accept::Ours, cx))
            .child(button("accept-theirs", "Accept theirs", Accept::Theirs, cx))
            .child(button("accept-both", "Accept both", Accept::Both, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conflicts::Accept;
    use gpui::TestAppContext;
    use std::{fs, time::Duration};

    fn repo() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("neu-marks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dir = fs::canonicalize(dir).unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.name", "T"],
            vec!["config", "user.email", "t@t.t"],
            vec!["config", "commit.gpgsign", "false"],
        ] {
            git::run(&dir, &args, None).unwrap();
        }
        fs::write(dir.join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
        git::run(&dir, &["add", "-A"], None).unwrap();
        git::run(&dir, &["commit", "-q", "-m", "init"], None).unwrap();
        dir
    }

    fn settle(cx: &mut TestAppContext) {
        for _ in 0..3 {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    async fn markers_follow_edits_and_hunks_revert_and_stage(cx: &mut TestAppContext) {
        let dir = repo();
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::init(cx);
        });
        let path = dir.join("a.txt");
        let editor = cx.update(|cx| Editor::open(&path, cx).unwrap());
        settle(cx);
        assert!(editor.read_with(cx, |e, _| {
            e.marks.as_ref().is_some_and(|m| m.hunks.is_empty())
        }));

        // typing at the top changes the first line, a deletion sits between lines
        editor.update(cx, |e, cx| e.set_content("ONE\ntwo\nfour\n", cx));
        settle(cx);
        let hunks = editor.read_with(cx, |e, _| e.marks.as_ref().unwrap().hunks.clone());
        assert_eq!(hunks.len(), 2);
        assert_eq!(editor.read_with(cx, |e, _| e.hunk_at_line(0)), Some(0));
        assert_eq!(editor.read_with(cx, |e, _| e.hunk_at_line(1)), None);
        assert_eq!(editor.read_with(cx, |e, _| e.hunk_at_line(2)), Some(1));

        // revert the deletion: "three" comes back
        editor.update(cx, |e, cx| e.revert_hunk(1, cx));
        settle(cx);
        assert_eq!(
            editor.read_with(cx, |e, cx| e.content(cx)),
            "ONE\ntwo\nthree\nfour\n"
        );

        // stage the first hunk without saving the file
        editor.update(cx, |e, cx| e.stage_hunk(0, cx));
        settle(cx);
        let staged = git::run(&dir, &["diff", "--cached"], None).unwrap();
        assert!(staged.contains("+ONE"), "{staged}");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "one\ntwo\nthree\nfour\n"
        );
        // the index now matches the buffer, so no markers are left
        assert!(editor.read_with(cx, |e, _| e.marks.as_ref().unwrap().hunks.is_empty()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn conflicts_are_accepted_per_side(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::init(cx);
        });
        let source = "top\n<<<<<<< HEAD\nmine\n=======\nyours\n>>>>>>> topic\nbottom\n";
        for (accept, expected) in [
            (Accept::Ours, "top\nmine\nbottom\n"),
            (Accept::Theirs, "top\nyours\nbottom\n"),
            (Accept::Both, "top\nmine\nyours\nbottom\n"),
        ] {
            let editor = cx.update(Editor::empty);
            editor.update(cx, |e, cx| e.set_content(source, cx));
            let blocks = editor.update(cx, |e, cx| e.conflict_blocks(cx));
            assert_eq!(blocks.len(), 1);
            editor.update(cx, |e, cx| e.accept_conflict(1, accept, cx));
            assert_eq!(editor.read_with(cx, |e, cx| e.content(cx)), expected);
            assert!(editor.update(cx, |e, cx| e.conflict_blocks(cx)).is_empty());
        }
    }
}
