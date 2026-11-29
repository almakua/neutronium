use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
};

use editor::scroll_lock::{Axis, AxisLock};
use git::{DiffMode, FileDiff, Item as LayoutItem, Row, RowKind};
use gpui::{
    AnyElement, App, AppContext, Bounds, Context, DispatchPhase, Entity, FocusHandle, Focusable,
    HighlightStyle, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, PromptLevel,
    Render, ScrollStrategy, ScrollWheelEvent, SharedString, StatefulInteractiveElement, Styled,
    StyledText, Subscription, Task, TouchPhase, UniformListScrollHandle, Window, actions, canvas,
    div, prelude::*, px, uniform_list,
};
use theme::{Config, Theme};
use workspace::Item;

use crate::{
    model::{GitEvent, GitModel},
    ui::{icon_button, text_button},
};

actions!(diff_view, [ToggleInline, NextHunk, PrevHunk]);

pub fn init(cx: &mut App) {
    let ctx = Some("DiffView");
    cx.bind_keys([
        gpui::KeyBinding::new("alt-u", ToggleInline, ctx),
        gpui::KeyBinding::new("alt-down", NextHunk, ctx),
        gpui::KeyBinding::new("alt-up", PrevHunk, ctx),
    ]);
}

type LineStyles = Vec<Vec<(Range<usize>, Hsla)>>;
type WordRanges = (Vec<Range<usize>>, Vec<Range<usize>>);

const CONTEXT: usize = 3;
// beyond this a file gets no syntax colors, parsing would take too long
const MAX_HIGHLIGHT: usize = 1_500_000;
// safety cap for minified files, lines are scrolled sideways rather than cut
const MAX_LINE_CHARS: usize = 20_000;
// extra room after the longest line when scrolled to the end
const SCROLL_PADDING: f32 = 32.;

struct Loaded {
    diff: FileDiff,
    old_lines: Vec<Range<usize>>,
    new_lines: Vec<Range<usize>>,
    old_styles: LineStyles,
    new_styles: LineStyles,
    // display columns of each line (tabs expanded, capped), for the scroll range
    old_cols: Vec<usize>,
    new_cols: Vec<usize>,
    side_rows: Vec<Row>,
    inline_rows: Vec<Row>,
}

fn line_ranges(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for line in git::split_lines(text) {
        out.push(start..start + line.len());
        start += line.len() + 1;
    }
    out
}

fn line_cols(text: &str, ranges: &[Range<usize>]) -> Vec<usize> {
    ranges
        .iter()
        .map(|r| {
            let line = &text[r.clone()];
            let line = line.strip_suffix('\r').unwrap_or(line);
            (line.chars().count() + 3 * line.matches('\t').count()).min(MAX_LINE_CHARS)
        })
        .collect()
}

// how far the code can scroll sideways given the longest line and the visible width
pub(crate) fn max_scroll(content: f32, avail: f32) -> f32 {
    (content + SCROLL_PADDING - avail).max(0.)
}

// tabs become four spaces, ranges are shifted to match
fn expand_tabs(line: &str) -> String {
    line.replace('\t', "    ")
}

fn remap(line: &str, byte: usize) -> usize {
    byte + 3 * line[..byte.min(line.len())].matches('\t').count()
}

// syntax colors and word level backgrounds merged into non overlapping runs
pub(crate) fn style_runs(
    len: usize,
    syntax: &[(Range<usize>, Hsla)],
    words: &[Range<usize>],
    word_bg: Hsla,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut cuts = vec![0, len];
    for (r, _) in syntax {
        cuts.push(r.start.min(len));
        cuts.push(r.end.min(len));
    }
    for r in words {
        cuts.push(r.start.min(len));
        cuts.push(r.end.min(len));
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut out = Vec::new();
    for pair in cuts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if a >= b {
            continue;
        }
        let color = syntax
            .iter()
            .find(|(r, _)| r.start <= a && b <= r.end)
            .map(|(_, c)| *c);
        let background_color = words
            .iter()
            .any(|r| r.start <= a && b <= r.end)
            .then_some(word_bg);
        if color.is_some() || background_color.is_some() {
            out.push((
                a..b,
                HighlightStyle {
                    color,
                    background_color,
                    ..Default::default()
                },
            ));
        }
    }
    out
}

pub struct DiffView {
    model: Entity<GitModel>,
    // absolute path of the file
    path: PathBuf,
    rel: PathBuf,
    mode: DiffMode,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    loaded: Option<Loaded>,
    error: Option<SharedString>,
    inline: bool,
    // starts of the folds the user opened
    expanded: HashSet<usize>,
    current: Option<usize>,
    words: HashMap<(usize, usize), Rc<WordRanges>>,
    load_task: Option<Task<()>>,
    // shared sideways scroll of the code in both halves
    scroll_x: Pixels,
    scroll_lock: AxisLock,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    // longest line and the width left for code, from the last render
    max_scroll: Pixels,
    _subscription: Subscription,
    // syntax colors are baked into the loaded lines, so a new theme loads them again
    _theme_subscription: Subscription,
}

impl DiffView {
    pub fn new(
        model: Entity<GitModel>,
        path: PathBuf,
        mode: DiffMode,
        cx: &mut Context<Self>,
    ) -> Self {
        let rel = model
            .read(cx)
            .workdir()
            .and_then(|w| path.strip_prefix(w).ok())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| path.clone());
        let subscription = cx.subscribe(&model, |this, _, event: &GitEvent, cx| match event {
            GitEvent::Changed => {
                // a commit diff never changes
                if !matches!(this.mode, DiffMode::Commit(_)) || this.loaded.is_none() {
                    this.reload(cx);
                }
            }
        });
        let mut this = Self {
            model,
            path,
            rel,
            mode,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            loaded: None,
            error: None,
            inline: false,
            expanded: HashSet::new(),
            current: None,
            words: HashMap::new(),
            load_task: None,
            scroll_x: px(0.),
            scroll_lock: AxisLock::default(),
            bounds: Rc::default(),
            max_scroll: px(0.),
            _subscription: subscription,
            _theme_subscription: cx.observe_global::<Theme>(|this, cx| this.reload(cx)),
        };
        this.reload(cx);
        this
    }

    // the text a session keeps for a mode
    pub fn mode_text(mode: DiffMode) -> String {
        match mode {
            DiffMode::Unstaged => "unstaged".into(),
            DiffMode::Staged => "staged".into(),
            DiffMode::Commit(oid) => format!("commit:{oid}"),
        }
    }

    pub fn mode_from_text(text: &str) -> Option<DiffMode> {
        match text {
            "unstaged" => Some(DiffMode::Unstaged),
            "staged" => Some(DiffMode::Staged),
            other => other
                .strip_prefix("commit:")
                .and_then(|oid| git::Oid::from_str(oid).ok())
                .map(DiffMode::Commit),
        }
    }

    pub fn key(path: &Path, mode: DiffMode) -> String {
        format!("diff:{mode:?}:{}", path.display())
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(workdir) = self.model.read(cx).workdir().map(Path::to_path_buf) else {
            return;
        };
        let (mode, path) = (self.mode, self.path.clone());
        // the model may have learned its workdir after this view was made
        let rel = path
            .strip_prefix(&workdir)
            .map_or_else(|_| self.rel.clone(), Path::to_path_buf);
        if rel.is_absolute() {
            self.error = Some("The file is outside the repository".into());
            cx.notify();
            return;
        }
        self.rel = rel.clone();
        let colors = cx.global::<Theme>().syntax.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let repo = git::Repo::discover(&workdir).ok_or("not a repository")?;
                    let diff = repo.diff_file(&rel, mode)?;
                    let style = |text: &str| {
                        if text.len() > MAX_HIGHLIGHT {
                            Vec::new()
                        } else {
                            editor::highlight_lines(&path, text, &colors)
                        }
                    };
                    let (old_styles, new_styles) = (style(&diff.old), style(&diff.new));
                    let old_lines = line_ranges(&diff.old);
                    let new_lines = line_ranges(&diff.new);
                    let old_cols = line_cols(&diff.old, &old_lines);
                    let new_cols = line_cols(&diff.new, &new_lines);
                    let side_rows =
                        git::side_by_side(old_lines.len(), new_lines.len(), &diff.hunks);
                    let inline_rows = git::unified(old_lines.len(), new_lines.len(), &diff.hunks);
                    Ok::<_, String>(Loaded {
                        diff,
                        old_lines,
                        new_lines,
                        old_styles,
                        new_styles,
                        old_cols,
                        new_cols,
                        side_rows,
                        inline_rows,
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(loaded) => {
                        let same = this.loaded.as_ref().is_some_and(|l| l.diff == loaded.diff);
                        if !same {
                            this.loaded = Some(loaded);
                            this.words.clear();
                            this.expanded.clear();
                            this.current = None;
                        } else if let Some(shown) = this.loaded.as_mut() {
                            // same text, but a new theme means new colors
                            shown.old_styles = loaded.old_styles;
                            shown.new_styles = loaded.new_styles;
                        }
                        this.error = None;
                    }
                    Err(err) => this.error = Some(err.into()),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn rows(&self) -> &[Row] {
        match &self.loaded {
            Some(l) if self.inline => &l.inline_rows,
            Some(l) => &l.side_rows,
            None => &[],
        }
    }

    fn items(&self) -> Vec<LayoutItem> {
        git::layout(self.rows(), CONTEXT, &self.expanded)
    }

    fn jump(&mut self, forward: bool, cx: &mut Context<Self>) {
        let items = self.items();
        let positions = git::hunk_positions(&items, self.rows());
        if positions.is_empty() {
            return;
        }
        let next = match (self.current, forward) {
            (None, true) => 0,
            (None, false) => positions.len() - 1,
            (Some(c), true) => (c + 1) % positions.len(),
            (Some(c), false) => (c + positions.len() - 1) % positions.len(),
        };
        self.current = Some(next);
        self.scroll
            .scroll_to_item(positions[next].saturating_sub(2), ScrollStrategy::Top);
        cx.notify();
    }

    fn toggle_inline(&mut self, cx: &mut Context<Self>) {
        self.inline = !self.inline;
        self.scroll_x = px(0.);
        self.expanded.clear();
        self.current = None;
        cx.notify();
    }

    // horizontal gestures move the code sideways and keep the list from scrolling vertically
    fn scroll_wheel(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let line_height = px(20.);
        let mut delta = event.delta.pixel_delta(line_height);
        if event.modifiers.shift && delta.x == px(0.) {
            delta = gpui::point(delta.y, px(0.));
        }
        let axis = self.scroll_lock.event(
            matches!(event.touch_phase, TouchPhase::Started),
            matches!(event.touch_phase, TouchPhase::Ended),
            delta.x.into(),
            delta.y.into(),
        );
        if axis != Axis::Horizontal {
            return;
        }
        self.scroll_x = (self.scroll_x - delta.x).clamp(px(0.), self.max_scroll);
        cx.stop_propagation();
        cx.notify();
    }

    // the old and new line a row's change pairs up with, for word highlights
    fn partner(&self, row: &Row) -> Option<(usize, usize)> {
        let loaded = self.loaded.as_ref()?;
        match (row.left, row.right) {
            (Some(l), Some(r)) if row.kind == RowKind::Changed => Some((l, r)),
            (Some(l), None) => {
                let hunk = &loaded.diff.hunks[row.hunk?];
                let k = l.checked_sub(hunk.old_pos())?;
                (k < hunk.added()).then(|| (l, hunk.new_pos() + k))
            }
            (None, Some(r)) => {
                let hunk = &loaded.diff.hunks[row.hunk?];
                let k = r.checked_sub(hunk.new_pos())?;
                (k < hunk.removed()).then(|| (hunk.old_pos() + k, r))
            }
            _ => None,
        }
    }

    fn word_ranges(&mut self, pair: (usize, usize)) -> Rc<WordRanges> {
        if let Some(found) = self.words.get(&pair) {
            return found.clone();
        }
        let ranges = match &self.loaded {
            Some(l) => {
                let old = &l.diff.old[l.old_lines[pair.0].clone()];
                let new = &l.diff.new[l.new_lines[pair.1].clone()];
                Rc::new(git::word_diff(old, new))
            }
            None => Rc::default(),
        };
        self.words.insert(pair, ranges.clone());
        ranges
    }

    // hunk actions

    fn hunk_patch(&self, hunk: usize) -> Option<String> {
        let loaded = self.loaded.as_ref()?;
        Some(git::hunk_patch(
            &self.rel.to_string_lossy(),
            loaded.diff.hunks.get(hunk)?,
        ))
    }

    fn untracked(&self) -> bool {
        self.mode == DiffMode::Unstaged && self.loaded.as_ref().is_some_and(|l| l.diff.old_missing)
    }

    fn stage_hunk(&mut self, hunk: usize, cx: &mut Context<Self>) {
        let Some(patch) = self.hunk_patch(hunk) else {
            return;
        };
        let rel = self.rel.to_string_lossy().into_owned();
        let whole_file = self.untracked();
        self.model.update(cx, |m, cx| {
            m.run(
                "Staging",
                move |dir| {
                    if whole_file {
                        git::stage(&dir, &[rel])
                    } else {
                        git::apply_patch(&dir, &patch, true, false)
                    }
                },
                cx,
            )
        });
    }

    fn unstage_hunk(&mut self, hunk: usize, cx: &mut Context<Self>) {
        let Some(patch) = self.hunk_patch(hunk) else {
            return;
        };
        self.model.update(cx, |m, cx| {
            m.run(
                "Unstaging",
                move |dir| git::apply_patch(&dir, &patch, true, true),
                cx,
            )
        });
    }

    fn discard_hunk(&mut self, hunk: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(patch) = self.hunk_patch(hunk) else {
            return;
        };
        let rel = self.rel.to_string_lossy().into_owned();
        let whole_file = self.untracked();
        let answer = window.prompt(
            PromptLevel::Warning,
            if whole_file {
                "Delete this untracked file?"
            } else {
                "Discard this change?"
            },
            Some("The change will be lost and cannot be restored."),
            &["Discard", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if !matches!(answer.await, Ok(0)) {
                return;
            }
            this.update(cx, |this, cx| {
                this.model.update(cx, |m, cx| {
                    m.run(
                        "Discarding",
                        move |dir| {
                            if whole_file {
                                git::discard(&dir, &rel, true)
                            } else {
                                git::apply_patch(&dir, &patch, false, true)
                            }
                        },
                        cx,
                    )
                })
            })
            .ok();
        })
        .detach();
    }

    // rendering

    fn code_cell(
        &self,
        text: &str,
        styles: &[(Range<usize>, Hsla)],
        words: &[Range<usize>],
        word_bg: Hsla,
    ) -> StyledText {
        let text = text.strip_suffix('\r').unwrap_or(text);
        let expanded = expand_tabs(text);
        let remapped: Vec<(Range<usize>, Hsla)> = styles
            .iter()
            .filter(|(r, _)| r.start <= text.len())
            .map(|(r, c)| (remap(text, r.start)..remap(text, r.end.min(text.len())), *c))
            .collect();
        let word_runs: Vec<Range<usize>> = words
            .iter()
            .map(|r| remap(text, r.start)..remap(text, r.end.min(text.len())))
            .collect();
        // very long lines are cut, the cut must land on a char boundary
        let cut = expanded
            .char_indices()
            .nth(MAX_LINE_CHARS)
            .map_or(expanded.len(), |(i, _)| i);
        let runs = style_runs(cut, &remapped, &word_runs, word_bg);
        StyledText::new(expanded[..cut].to_string()).with_highlights(runs)
    }

    fn render_item(
        &mut self,
        pos: usize,
        item: LayoutItem,
        number_w: gpui::Pixels,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match item {
            LayoutItem::Fold { start, end } => div()
                .id(("fold", pos))
                .w_full()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .gap_1()
                .cursor_pointer()
                .bg(theme.mantle)
                .text_color(theme.muted_fg)
                .hover(|s| s.text_color(theme.fg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.expanded.insert(start);
                    cx.notify();
                }))
                .child(format!("{} unchanged lines, click to expand", end - start))
                .into_any_element(),
            LayoutItem::Row(ix) => self.render_row(ix, number_w, theme, cx),
        }
    }

    fn render_row(
        &mut self,
        ix: usize,
        number_w: gpui::Pixels,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = self.rows()[ix];
        let first_of_hunk = row.hunk.is_some() && (ix == 0 || self.rows()[ix - 1].hunk != row.hunk);
        let words = self.partner(&row).map(|pair| self.word_ranges(pair));
        let Some(loaded) = &self.loaded else {
            return div().into_any_element();
        };
        let (empty_a, empty_b): (Vec<Range<usize>>, Vec<Range<usize>>) = (Vec::new(), Vec::new());
        let (old_words, new_words) = match &words {
            Some(w) => (&w.0, &w.1),
            None => (&empty_a, &empty_b),
        };

        let old_cell = row.left.map(|l| {
            let text = &loaded.diff.old[loaded.old_lines[l].clone()];
            let styles = loaded.old_styles.get(l).map_or(&[][..], Vec::as_slice);
            self.code_cell(text, styles, old_words, theme.diff_removed_word)
        });
        let new_cell = row.right.map(|r| {
            let text = &loaded.diff.new[loaded.new_lines[r].clone()];
            let styles = loaded.new_styles.get(r).map_or(&[][..], Vec::as_slice);
            self.code_cell(text, styles, new_words, theme.diff_added_word)
        });

        let removed_bg = matches!(row.kind, RowKind::Removed | RowKind::Changed);
        let added_bg = matches!(row.kind, RowKind::Added | RowKind::Changed);
        let number = |n: Option<usize>| {
            div()
                .flex_none()
                .w(number_w)
                .pr_2()
                .text_right()
                .text_color(theme.muted_fg)
                .children(n.map(|n| (n + 1).to_string()))
        };
        // the text sits in an absolute child so the scroll offset moves it inside the clip
        let scroll_x = self.scroll_x;
        let code = |cell: Option<StyledText>| {
            div().flex_1().min_w_0().relative().overflow_hidden().child(
                div()
                    .absolute()
                    .top_0()
                    .left(-scroll_x)
                    .whitespace_nowrap()
                    .children(cell),
            )
        };

        let body = if self.inline {
            let (bg, sign) = match row.kind {
                RowKind::Removed => (Some(theme.diff_removed_bg), "-"),
                RowKind::Added => (Some(theme.diff_added_bg), "+"),
                _ => (None, " "),
            };
            div()
                .size_full()
                .flex()
                .when_some(bg, |d, bg| d.bg(bg))
                .child(number(row.left))
                .child(number(row.right))
                .child(
                    div()
                        .flex_none()
                        .w(px(14.))
                        .text_color(theme.muted_fg)
                        .child(sign),
                )
                .child(code(old_cell.or(new_cell)))
        } else {
            let half =
                |bg: Option<Hsla>, missing: bool, n: Option<usize>, cell: Option<StyledText>| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .when_some(bg, |d, bg| d.bg(bg))
                        .when(missing, |d| d.bg(theme.hover))
                        .child(number(n))
                        .child(code(cell))
                };
            div()
                .size_full()
                .flex()
                .child(half(
                    removed_bg.then_some(theme.diff_removed_bg),
                    row.left.is_none(),
                    row.left,
                    old_cell,
                ))
                .child(div().flex_none().w(px(1.)).h_full().bg(theme.surface0))
                .child(half(
                    added_bg.then_some(theme.diff_added_bg),
                    row.right.is_none(),
                    row.right,
                    new_cell,
                ))
        };

        let actions = match (first_of_hunk, row.hunk) {
            (true, Some(hunk)) => Some(self.render_hunk_actions(hunk, theme, cx)),
            _ => None,
        };
        div()
            .relative()
            .size_full()
            .child(body)
            .children(actions)
            .into_any_element()
    }

    fn render_hunk_actions(
        &mut self,
        hunk: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut bar = div()
            .absolute()
            .top(px(1.))
            .right(px(8.))
            .flex()
            .gap_1()
            .px_1()
            .rounded(px(4.))
            .bg(theme.mantle)
            .border_1()
            .border_color(theme.surface0);
        match self.mode {
            DiffMode::Unstaged => {
                let label = if self.untracked() {
                    "Stage file"
                } else {
                    "Stage hunk"
                };
                bar = bar
                    .child(text_button(
                        ("stage-hunk", hunk),
                        label,
                        true,
                        theme,
                        cx.listener(move |this, _, _, cx| this.stage_hunk(hunk, cx)),
                    ))
                    .child(text_button(
                        ("discard-hunk", hunk),
                        "Discard",
                        true,
                        theme,
                        cx.listener(move |this, _, window, cx| this.discard_hunk(hunk, window, cx)),
                    ));
            }
            DiffMode::Staged => {
                bar = bar.child(text_button(
                    ("unstage-hunk", hunk),
                    "Unstage hunk",
                    true,
                    theme,
                    cx.listener(move |this, _, _, cx| this.unstage_hunk(hunk, cx)),
                ));
            }
            DiffMode::Commit(_) => return div().into_any_element(),
        }
        bar.into_any_element()
    }

    fn mode_label(&self) -> String {
        match self.mode {
            DiffMode::Unstaged => "Working tree".into(),
            DiffMode::Staged => "Staged".into(),
            DiffMode::Commit(oid) => format!("Commit {}", &oid.to_string()[..7]),
        }
    }

    fn render_toolbar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (added, removed) = self.loaded.as_ref().map_or((0, 0), |l| {
            l.diff
                .hunks
                .iter()
                .fold((0, 0), |(a, r), h| (a + h.added(), r + h.removed()))
        });
        let hunks = self.loaded.as_ref().map_or(0, |l| l.diff.hunks.len());
        let counter = match self.current {
            Some(c) => format!("{}/{hunks}", c + 1),
            None => format!("{hunks} hunks"),
        };
        div()
            .flex_none()
            .h(px(32.))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .border_b_1()
            .border_color(theme.surface0)
            .bg(theme.mantle)
            .text_xs()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.fg)
                    .child(self.rel.display().to_string()),
            )
            .child(div().text_color(theme.muted_fg).child(self.mode_label()))
            .child(div().text_color(theme.git_added).child(format!("+{added}")))
            .child(
                div()
                    .text_color(theme.git_deleted)
                    .child(format!("-{removed}")),
            )
            .child(div().text_color(theme.muted_fg).child(counter))
            .child(icon_button(
                "prev-hunk",
                "icons/arrow-up.svg",
                theme,
                cx.listener(|this, _, _, cx| this.jump(false, cx)),
            ))
            .child(icon_button(
                "next-hunk",
                "icons/arrow-down.svg",
                theme,
                cx.listener(|this, _, _, cx| this.jump(true, cx)),
            ))
            .child(icon_button(
                "toggle-inline",
                if self.inline {
                    "icons/columns.svg"
                } else {
                    "icons/rows.svg"
                },
                theme,
                cx.listener(|this, _, _, cx| this.toggle_inline(cx)),
            ))
    }
}

impl Item for DiffView {
    fn title(&self, _: &App) -> SharedString {
        let name = self
            .rel
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match self.mode {
            DiffMode::Unstaged => format!("{name} (changes)").into(),
            DiffMode::Staged => format!("{name} (staged)").into(),
            DiffMode::Commit(oid) => format!("{name} @ {}", &oid.to_string()[..7]).into(),
        }
    }

    fn view_key(&self) -> Option<String> {
        Some(Self::key(&self.path, self.mode))
    }

    fn working_dir(&self, _: &App) -> Option<PathBuf> {
        self.path.parent().map(Path::to_path_buf)
    }

    fn saved(&self, _: &App) -> Option<workspace::SavedItem> {
        Some(workspace::SavedItem::Diff {
            path: self.path.clone(),
            mode: Self::mode_text(self.mode),
        })
    }

    fn duplicate(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<Entity<Self>> {
        let (model, path, mode) = (self.model.clone(), self.path.clone(), self.mode);
        Some(cx.new(|cx| DiffView::new(model, path, mode, cx)))
    }
}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let config = cx.try_global::<Config>().cloned().unwrap_or_default();
        let size = px(config.font_size);
        let line_height = (size * 1.5).round();
        let font_id = window
            .text_system()
            .resolve_font(&theme::fonts::with_symbols(config.font_family.clone()));
        let char_w = window
            .text_system()
            .ch_advance(font_id, size)
            .unwrap_or(px(8.));
        let max_line = self
            .loaded
            .as_ref()
            .map_or(0, |l| l.old_lines.len().max(l.new_lines.len()));
        let number_w = char_w * (max_line.to_string().len().max(3) as f32) + px(14.);

        let items = Rc::new(self.items());
        // sideways range from the longest line shown and the width one code column gets
        let longest = self.loaded.as_ref().map_or(0, |l| {
            let rows = self.rows();
            items
                .iter()
                .filter_map(|item| match item {
                    LayoutItem::Row(ix) => Some(rows[*ix]),
                    LayoutItem::Fold { .. } => None,
                })
                .flat_map(|r| {
                    [
                        r.left.map(|i| l.old_cols[i]),
                        r.right.map(|i| l.new_cols[i]),
                    ]
                })
                .flatten()
                .max()
                .unwrap_or(0)
        });
        let width: f32 = self.bounds.get().size.width.into();
        let numbers: f32 = number_w.into();
        let avail = if self.inline {
            width - 2. * numbers - 14.
        } else {
            (width - 1.) / 2. - numbers
        };
        let char_px: f32 = char_w.into();
        self.max_scroll = px(max_scroll(longest as f32 * char_px, avail));
        self.scroll_x = self.scroll_x.clamp(px(0.), self.max_scroll);
        let list_items = items.clone();
        let list = cx.processor(move |this: &mut Self, range: Range<usize>, _, cx| {
            let theme = cx.global::<Theme>().clone();
            let number_w = number_w;
            range
                .map(|pos| {
                    let element = this.render_item(pos, list_items[pos], number_w, &theme, cx);
                    div()
                        .h(line_height)
                        .w_full()
                        .child(element)
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        });

        let body = if let Some(error) = &self.error {
            div()
                .p_4()
                .text_color(theme.git_deleted)
                .child(error.clone())
                .into_any_element()
        } else if let Some(loaded) = &self.loaded {
            if loaded.diff.binary {
                div()
                    .p_4()
                    .text_color(theme.muted_fg)
                    .child("Binary file")
                    .into_any_element()
            } else if loaded.diff.hunks.is_empty() {
                div()
                    .p_4()
                    .text_color(theme.muted_fg)
                    .child("No changes")
                    .into_any_element()
            } else {
                uniform_list("diff-rows", items.len(), list)
                    .size_full()
                    .track_scroll(self.scroll.clone())
                    .into_any_element()
            }
        } else {
            div()
                .p_4()
                .text_color(theme.muted_fg)
                .child("Loading...")
                .into_any_element()
        };

        let bounds_cell = self.bounds.clone();
        let entity = cx.entity();
        let wheel_area = canvas(
            |bounds, _, _| bounds,
            move |bounds, _, window, _| {
                let changed = bounds_cell.get().size != bounds.size;
                bounds_cell.set(bounds);
                let wheel = entity.clone();
                window.on_mouse_event(move |event: &ScrollWheelEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && bounds.contains(&event.position) {
                        wheel.update(cx, |this, cx| this.scroll_wheel(event, cx));
                    }
                });
                // the scroll range depends on the width: lay out again when it changed
                if changed {
                    window.on_next_frame({
                        let entity = entity.clone();
                        move |_, cx| entity.update(cx, |_, cx| cx.notify())
                    });
                }
            },
        )
        .absolute()
        .size_full();

        div()
            .key_context("DiffView")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ToggleInline, _, cx| this.toggle_inline(cx)))
            .on_action(cx.listener(|this, _: &NextHunk, _, cx| this.jump(true, cx)))
            .on_action(cx.listener(|this, _: &PrevHunk, _, cx| this.jump(false, cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.mantle)
            .text_color(theme.fg)
            .font_family(config.font_family.clone())
            .text_size(size)
            .line_height(line_height)
            .child(self.render_toolbar(&theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(wheel_area)
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::rgb;

    #[test]
    fn merges_syntax_and_word_runs() {
        let red: Hsla = rgb(0xff0000).into();
        let bg: Hsla = rgb(0x00ff00).into();
        let word = 2..6;
        let runs = style_runs(10, &[(0..4, red)], std::slice::from_ref(&word), bg);
        let spans: Vec<Range<usize>> = runs.iter().map(|(r, _)| r.clone()).collect();
        assert_eq!(spans, vec![0..2, 2..4, 4..6]);
        assert_eq!(runs[0].1.color, Some(red));
        assert_eq!(runs[0].1.background_color, None);
        assert_eq!(runs[1].1.color, Some(red));
        assert_eq!(runs[1].1.background_color, Some(bg));
        assert_eq!(runs[2].1.color, None);
        assert_eq!(runs[2].1.background_color, Some(bg));
    }

    #[test]
    fn scroll_range_covers_the_longest_line() {
        // content fits: no scrolling
        assert_eq!(max_scroll(100., 300.), 0.);
        // otherwise the overflow plus the end padding
        assert_eq!(max_scroll(500., 300.), 200. + SCROLL_PADDING);
    }

    #[test]
    fn line_columns_expand_tabs() {
        let text = "\tab\nabc\r\n";
        let ranges = line_ranges(text);
        assert_eq!(line_cols(text, &ranges), vec![6, 3]);
    }

    #[test]
    fn tabs_shift_ranges() {
        let line = "\tfn x";
        assert_eq!(expand_tabs(line), "    fn x");
        assert_eq!(remap(line, 1), 4);
        assert_eq!(remap(line, 3), 6);
        assert_eq!(remap("abc", 2), 2);
    }

    #[test]
    fn line_ranges_follow_git_lines() {
        let text = "ab\n\ncd";
        let ranges = line_ranges(text);
        assert_eq!(ranges, vec![0..2, 3..3, 4..6]);
        assert_eq!(&text[ranges[2].clone()], "cd");
    }
}

#[cfg(test)]
mod mode_tests {
    use super::*;

    #[test]
    fn modes_survive_a_session() {
        let oid = git::Oid::from_str("0123456789abcdef0123456789abcdef01234567").unwrap();
        for mode in [DiffMode::Unstaged, DiffMode::Staged, DiffMode::Commit(oid)] {
            assert_eq!(
                DiffView::mode_from_text(&DiffView::mode_text(mode)),
                Some(mode)
            );
        }
        assert_eq!(DiffView::mode_from_text("commit:nope"), None);
        assert_eq!(DiffView::mode_from_text("other"), None);
    }
}

#[cfg(test)]
mod view_tests {
    use super::*;
    use crate::testing::{fixture, git, init_theme, settle};
    use gpui::TestAppContext;

    fn open(
        dir: &Path,
        file: &str,
        mode: DiffMode,
        cx: &mut TestAppContext,
    ) -> (Entity<GitModel>, Entity<DiffView>) {
        init_theme(cx);
        let root = dir.to_path_buf();
        let model = cx.new(|cx| GitModel::new(root, cx));
        settle(cx);
        let m = model.clone();
        let path = dir.join(file);
        let (view, _) = cx.add_window_view(|_, cx| DiffView::new(m, path, mode, cx));
        settle(cx);
        (model, view)
    }

    #[gpui::test]
    async fn loads_hunks_aligns_rows_and_toggles_modes(cx: &mut TestAppContext) {
        let dir = fixture("diff");
        let (_, view) = open(&dir, "main.rs", DiffMode::Unstaged, cx);
        let (hunks, side, inline, items) = view.read_with(cx, |v, _| {
            let l = v.loaded.as_ref().unwrap();
            (
                l.diff.hunks.len(),
                l.side_rows.len(),
                l.inline_rows.len(),
                v.items().len(),
            )
        });
        assert_eq!(hunks, 2);
        // a changed line is one row side by side and two rows inline
        assert_eq!(side, 20);
        assert_eq!(inline, 22);
        // two hunks 16 lines apart: the gap between them folds
        assert!(items < side);
        view.update(cx, |v, cx| v.toggle_inline(cx));
        settle(cx);
        assert!(view.read_with(cx, |v, _| v.inline && !v.items().is_empty()));
        view.update(cx, |v, cx| {
            v.jump(true, cx);
            v.jump(true, cx);
            v.jump(true, cx);
        });
        // wraps around after the last hunk
        assert_eq!(view.read_with(cx, |v, _| v.current), Some(0));
        view.update(cx, |v, cx| {
            let fold = v.items().into_iter().find_map(|i| match i {
                LayoutItem::Fold { start, .. } => Some(start),
                _ => None,
            });
            v.expanded.insert(fold.unwrap());
            cx.notify();
        });
        settle(cx);
        assert_eq!(view.read_with(cx, |v, _| v.items().len()), 22);
        let word = view.update(cx, |v, _| {
            let row = v
                .rows()
                .iter()
                .find(|r| r.kind == RowKind::Removed)
                .copied()
                .unwrap();
            let pair = v.partner(&row).unwrap();
            v.word_ranges(pair)
        });
        assert!(!word.0.is_empty() && !word.1.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn hunk_actions_stage_unstage_and_discard(cx: &mut TestAppContext) {
        let dir = fixture("hunks");
        let (_, view) = open(&dir, "main.rs", DiffMode::Unstaged, cx);
        view.update(cx, |v, cx| v.stage_hunk(0, cx));
        settle(cx);
        assert!(git(&dir, &["diff", "--cached", "--stat"]).contains("main.rs"));
        // the view follows: one hunk left in the working tree
        assert_eq!(
            view.read_with(cx, |v, _| v.loaded.as_ref().unwrap().diff.hunks.len()),
            1
        );

        let (_, staged) = open(&dir, "main.rs", DiffMode::Staged, cx);
        staged.update(cx, |v, cx| v.unstage_hunk(0, cx));
        settle(cx);
        assert!(git(&dir, &["diff", "--cached", "--stat"]).trim().is_empty());

        view.update(cx, |v, cx| v.reload(cx));
        settle(cx);
        let (_, unstaged) = open(&dir, "main.rs", DiffMode::Unstaged, cx);
        let count = unstaged.read_with(cx, |v, _| v.loaded.as_ref().unwrap().diff.hunks.len());
        assert_eq!(count, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn untracked_and_commit_diffs(cx: &mut TestAppContext) {
        let dir = fixture("diffs");
        let (_, fresh) = open(&dir, "fresh.txt", DiffMode::Unstaged, cx);
        assert!(fresh.read_with(cx, |v, _| {
            let l = v.loaded.as_ref().unwrap();
            l.diff.old_missing && l.diff.hunks.len() == 1 && v.untracked()
        }));
        fresh.update(cx, |v, cx| v.stage_hunk(0, cx));
        settle(cx);
        assert!(git(&dir, &["diff", "--cached", "--name-only"]).contains("fresh.txt"));

        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "second"]);
        let head = git(&dir, &["rev-parse", "HEAD"]);
        let oid = git::Oid::from_str(head.trim()).unwrap();
        let (_, commit) = open(&dir, "main.rs", DiffMode::Commit(oid), cx);
        assert_eq!(
            commit.read_with(cx, |v, _| v.loaded.as_ref().unwrap().diff.hunks.len()),
            2
        );
        let title = commit.read_with(cx, |v, cx| v.title(cx).to_string());
        assert!(title.starts_with("main.rs @ "));
        // a file that does not exist reports an empty diff rather than failing
        let (_, none) = open(&dir, "nope.txt", DiffMode::Unstaged, cx);
        assert!(none.read_with(cx, |v, _| v.loaded.as_ref().unwrap().diff.hunks.is_empty()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
