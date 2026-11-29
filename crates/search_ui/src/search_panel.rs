use std::{
    collections::HashSet,
    ops::Range,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use editor::{
    Buffer, CloseFind, LineInput, LineInputEvent, ToggleCaseSensitive, ToggleRegex, ToggleWholeWord,
};
use futures::StreamExt;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    HighlightStyle, InteractiveElement, IntoElement, KeyBinding, MouseButton, ParentElement,
    Pixels, PromptLevel, Render, StatefulInteractiveElement, StrikethroughStyle, Styled,
    StyledText, Subscription, Task, UniformListScrollHandle, Window, actions, div, prelude::*, px,
    svg, uniform_list,
};
use search::{FileMatches, LineMatch, MAX_MATCHES, Query, Replacer, Summary, char_edits};
use theme::Theme;

use crate::ui::{reveal_row, toggle_button};

actions!(
    search_panel,
    [
        RunSearch,
        NextField,
        PrevField,
        FocusResults,
        FocusQuery,
        SelectPrevResult,
        SelectNextResult,
        OpenResult,
        CollapseResult,
        ExpandResult,
        ReplaceAllMatches
    ]
);

pub fn init(cx: &mut App) {
    let input = Some("SearchInput");
    let results = Some("SearchResults");
    cx.bind_keys([
        KeyBinding::new("enter", RunSearch, input),
        KeyBinding::new("down", FocusResults, input),
        KeyBinding::new("tab", NextField, input),
        KeyBinding::new("shift-tab", PrevField, input),
        KeyBinding::new("cmd-alt-enter", ReplaceAllMatches, input),
        KeyBinding::new("up", SelectPrevResult, results),
        KeyBinding::new("down", SelectNextResult, results),
        KeyBinding::new("enter", OpenResult, results),
        KeyBinding::new("left", CollapseResult, results),
        KeyBinding::new("right", ExpandResult, results),
        KeyBinding::new("escape", CloseFind, results),
        KeyBinding::new("cmd-f", FocusQuery, results),
    ]);
}

const ROW_HEIGHT: f32 = 22.;
const DEBOUNCE: Duration = Duration::from_millis(150);
// results reach the list in batches this far apart while a search runs
const BATCH: Duration = Duration::from_millis(40);

pub enum SearchEvent {
    Open {
        path: PathBuf,
        line: usize,
        col: usize,
        // length of the match in chars
        len: usize,
    },
    // escape pressed, give the focus back to the editors
    Leave,
}

impl EventEmitter<SearchEvent> for SearchPanel {}

struct FileResult {
    path: PathBuf,
    rel: String,
    matches: Vec<LineMatch>,
    collapsed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    File(usize),
    Match(usize, usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Idle,
    Searching,
    Done(Summary),
    Failed(String),
}

pub struct SearchPanel {
    roots: Vec<PathBuf>,
    // the only root searched, none for all of them
    filter: Option<usize>,
    // files already listed, so nested roots do not report one twice
    seen: HashSet<PathBuf>,
    query: Entity<LineInput>,
    replace: Entity<LineInput>,
    include: Entity<LineInput>,
    exclude: Entity<LineInput>,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
    show_replace: bool,
    focus: FocusHandle,
    files: Vec<FileResult>,
    rows: Vec<Row>,
    selected: Option<Row>,
    scroll: UniformListScrollHandle,
    state: State,
    // outcome of the last replace, shown until the next search
    notice: Option<String>,
    // built while the replace row is open, for the previews
    replacer: Option<Rc<Replacer>>,
    width: Pixels,
    cancel: Arc<AtomicBool>,
    task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl SearchPanel {
    pub fn new(roots: Vec<PathBuf>, width: Pixels, cx: &mut Context<Self>) -> Self {
        let input = |placeholder: &str, cx: &mut Context<Self>| {
            cx.new(|cx| LineInput::new("LineInput SearchInput", placeholder, cx))
        };
        let query = input("Search", cx);
        let replace = input("Replace", cx);
        let include = input("Files to include (*.rs, src)", cx);
        let exclude = input("Files to exclude", cx);
        let mut subscriptions = Vec::new();
        for field in [&query, &include, &exclude] {
            subscriptions.push(cx.subscribe(field, |this, _, _: &LineInputEvent, cx| {
                this.search_later(DEBOUNCE, cx)
            }));
        }
        subscriptions.push(cx.subscribe(&replace, |this, _, _: &LineInputEvent, cx| {
            this.update_replacer(cx);
            cx.notify();
        }));
        Self {
            roots,
            filter: None,
            seen: HashSet::new(),
            query,
            replace,
            include,
            exclude,
            case_sensitive: false,
            whole_word: false,
            regex: false,
            show_replace: false,
            focus: cx.focus_handle(),
            files: Vec::new(),
            rows: Vec::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            state: State::Idle,
            notice: None,
            replacer: None,
            width,
            cancel: Arc::new(AtomicBool::new(false)),
            task: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_width(&mut self, width: Pixels) {
        self.width = width;
    }

    // the folders to search, a running or finished search is done again
    pub fn set_roots(&mut self, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.roots == roots {
            return;
        }
        self.roots = roots;
        if self.filter.is_some_and(|ix| ix >= self.roots.len()) {
            self.filter = None;
        }
        if !self.query.read(cx).text().is_empty() {
            self.search_later(Duration::ZERO, cx);
        }
        cx.notify();
    }

    fn selected_roots(&self) -> Vec<PathBuf> {
        match self.filter {
            Some(ix) => self.roots.get(ix).cloned().into_iter().collect(),
            None => self.roots.clone(),
        }
    }

    // focuses the query, optionally replacing it with the editor's selection
    pub fn focus_query(
        &mut self,
        prefill: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = self.query.read(cx).focus_handle(cx);
        match prefill.filter(|t| !t.is_empty() && !t.contains('\n')) {
            Some(text) => self.query.update(cx, |q, cx| {
                q.set_text(&text, cx);
                q.select_all(cx);
            }),
            None => self.query.update(cx, |q, cx| q.select_all(cx)),
        }
        window.focus(&handle);
    }

    fn current_query(&self, cx: &App) -> Query {
        Query {
            pattern: self.query.read(cx).text(),
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            regex: self.regex,
            include: self.include.read(cx).text(),
            exclude: self.exclude.read(cx).text(),
        }
    }

    fn update_replacer(&mut self, cx: &App) {
        self.replacer = self
            .show_replace
            .then(|| {
                let with = self.replace.read(cx).text();
                Replacer::new(&self.current_query(cx), &with)
                    .ok()
                    .map(Rc::new)
            })
            .flatten();
    }

    // search

    fn search_later(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.notice = None;
        self.update_replacer(cx);
        let query = self.current_query(cx);
        self.files.clear();
        self.seen.clear();
        self.rows.clear();
        self.selected = None;
        if query.pattern.is_empty() {
            self.state = State::Idle;
            self.task = None;
            cx.notify();
            return;
        }
        if let Err(err) = search::build_regex(&query) {
            self.state = State::Failed(err);
            self.task = None;
            cx.notify();
            return;
        }
        self.state = State::Searching;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        let roots = self.selected_roots();
        self.task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let (tx, mut rx) = futures::channel::mpsc::unbounded::<FileMatches>();
            let worker = cx.background_spawn(async move {
                // the roots are walked one after the other, the results add up
                let mut total = Summary {
                    matches: 0,
                    files: 0,
                    truncated: false,
                    cancelled: false,
                };
                for root in &roots {
                    let summary = search::search(root, &query, &cancel, &|file| {
                        let _ = tx.unbounded_send(file);
                    })?;
                    total.matches += summary.matches;
                    total.files += summary.files;
                    total.truncated |= summary.truncated;
                    total.cancelled |= summary.cancelled;
                    if summary.truncated || summary.cancelled {
                        break;
                    }
                }
                Ok(total)
            });
            while let Some(first) = rx.next().await {
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                let alive = this
                    .update(cx, |this, cx| {
                        for file in batch {
                            this.push_file(file);
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    return;
                }
                cx.background_executor().timer(BATCH).await;
            }
            let result = worker.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(summary) if !summary.cancelled => {
                        this.files.sort_by(|a, b| a.rel.cmp(&b.rel));
                        this.rebuild_rows();
                        this.state = State::Done(summary);
                    }
                    Ok(_) => {}
                    Err(err) => this.state = State::Failed(err),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn push_file(&mut self, file: FileMatches) {
        if !self.seen.insert(file.path.clone()) {
            return;
        }
        let root = roots::index_for(&self.roots, &file.path);
        let rel = root
            .and_then(|ix| file.path.strip_prefix(&self.roots[ix]).ok())
            .unwrap_or(&file.path)
            .to_string_lossy()
            .into_owned();
        // with several roots the root name leads the path
        let rel = match root.filter(|_| self.roots.len() > 1) {
            Some(ix) => format!("{}/{rel}", roots::folder_name(&self.roots[ix])),
            None => rel,
        };
        self.files.push(FileResult {
            path: file.path,
            rel,
            matches: file.matches,
            collapsed: false,
        });
        self.rebuild_rows();
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        for (i, file) in self.files.iter().enumerate() {
            self.rows.push(Row::File(i));
            if !file.collapsed {
                self.rows
                    .extend((0..file.matches.len()).map(|j| Row::Match(i, j)));
            }
        }
    }

    // toggles

    fn toggle(&mut self, flag: impl FnOnce(&mut Self), cx: &mut Context<Self>) {
        flag(self);
        self.search_later(Duration::ZERO, cx);
    }

    fn toggle_replace(&mut self, cx: &mut Context<Self>) {
        self.show_replace = !self.show_replace;
        self.update_replacer(cx);
        cx.notify();
    }

    // navigation

    fn fields(&self) -> Vec<Entity<LineInput>> {
        let mut fields = vec![self.query.clone()];
        if self.show_replace {
            fields.push(self.replace.clone());
        }
        fields.push(self.include.clone());
        fields.push(self.exclude.clone());
        fields
    }

    fn cycle_field(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let fields = self.fields();
        let current = fields
            .iter()
            .position(|f| f.read(cx).focus_handle(cx).is_focused(window))
            .unwrap_or(0);
        let next = if forward {
            (current + 1) % fields.len()
        } else {
            (current + fields.len() - 1) % fields.len()
        };
        window.focus(&fields[next].read(cx).focus_handle(cx));
    }

    fn position(&self, row: Row) -> Option<usize> {
        self.rows.iter().position(|r| *r == row)
    }

    fn select_row(&mut self, row: Row, cx: &mut Context<Self>) {
        self.selected = Some(row);
        if let Some(ix) = self.position(row) {
            reveal_row(&self.scroll, ix, ROW_HEIGHT);
        }
        cx.notify();
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.selected.and_then(|r| self.position(r));
        let next = match (current, forward) {
            (None, true) => 0,
            (None, false) => return,
            (Some(ix), true) => (ix + 1).min(self.rows.len().saturating_sub(1)),
            (Some(0), false) => {
                // above the first row is the query again
                window.focus(&self.query.read(cx).focus_handle(cx));
                return;
            }
            (Some(ix), false) => ix - 1,
        };
        if let Some(row) = self.rows.get(next).copied() {
            self.select_row(row, cx);
        }
    }

    fn open_row(&mut self, row: Row, cx: &mut Context<Self>) {
        self.selected = Some(row);
        match row {
            Row::File(i) => {
                if let Some(file) = self.files.get_mut(i) {
                    file.collapsed = !file.collapsed;
                    self.rebuild_rows();
                }
            }
            Row::Match(i, j) => {
                let Some(file) = self.files.get(i) else {
                    return;
                };
                let Some(m) = file.matches.get(j) else { return };
                cx.emit(SearchEvent::Open {
                    path: file.path.clone(),
                    line: m.line,
                    col: m.col,
                    len: m.text[m.range.clone()].chars().count(),
                });
            }
        }
        cx.notify();
    }

    fn set_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        let file = match self.selected {
            Some(Row::File(i) | Row::Match(i, _)) => i,
            None => return,
        };
        if self.files[file].collapsed == collapsed {
            return;
        }
        self.files[file].collapsed = collapsed;
        self.rebuild_rows();
        // a collapsed file hides its matches, so the header takes the selection
        self.selected = Some(Row::File(file));
        cx.notify();
    }

    // replace

    fn match_counts(&self, only: Option<usize>) -> (usize, usize) {
        self.files
            .iter()
            .enumerate()
            .filter(|(i, _)| only.is_none_or(|o| o == *i))
            .fold((0, 0), |(m, f), (_, file)| (m + file.matches.len(), f + 1))
    }

    fn confirm_replace(
        &mut self,
        only: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (matches, files) = self.match_counts(only);
        if matches == 0 {
            return;
        }
        let paths: Vec<PathBuf> = self
            .files
            .iter()
            .enumerate()
            .filter(|(i, _)| only.is_none_or(|o| o == *i))
            .map(|(_, f)| f.path.clone())
            .collect();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!(
                "Replace {matches} match{} in {files} file{}?",
                if matches == 1 { "" } else { "es" },
                if files == 1 { "" } else { "s" },
            ),
            Some("Open files are edited in their buffers, the others are written to disk."),
            &["Replace", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                this.update(cx, |this, cx| this.replace_in(paths, cx)).ok();
            }
        })
        .detach();
    }

    // open buffers take the edit as an undoable step, the rest is rewritten on disk
    fn replace_in(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let with = self.replace.read(cx).text();
        let replacer = match Replacer::new(&self.current_query(cx), &with) {
            Ok(r) => r,
            Err(err) => {
                self.notice = Some(err);
                return cx.notify();
            }
        };
        let (mut replaced, mut touched) = (0, 0);
        let mut on_disk = Vec::new();
        for path in paths {
            match Buffer::find_open(&path, cx) {
                Some(buffer) => {
                    let count = buffer.update(cx, |buffer, cx| {
                        let text = buffer.content();
                        let edits = replacer.edits(&text);
                        let chars = char_edits(&text, &edits);
                        buffer.replace_ranges(&chars, cx);
                        edits.len()
                    });
                    if count > 0 {
                        replaced += count;
                        touched += 1;
                    }
                }
                None => on_disk.push(path),
            }
        }
        self.cancel.store(true, Ordering::Relaxed);
        self.task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    let (mut count, mut files, mut failed) = (0, 0, 0);
                    for path in on_disk {
                        let Ok(text) = std::fs::read_to_string(&path) else {
                            failed += 1;
                            continue;
                        };
                        let (new, n) = replacer.apply(&text);
                        if n == 0 {
                            continue;
                        }
                        if std::fs::write(&path, new).is_ok() {
                            count += n;
                            files += 1;
                        } else {
                            failed += 1;
                        }
                    }
                    (count, files, failed)
                })
                .await;
            this.update(cx, |this, cx| {
                let (count, files, failed) = outcome;
                let (total, touched) = (replaced + count, touched + files);
                let mut text = format!(
                    "Replaced {total} match{} in {touched} file{}",
                    if total == 1 { "" } else { "es" },
                    if touched == 1 { "" } else { "s" },
                );
                if failed > 0 {
                    text.push_str(&format!(", {failed} could not be written"));
                }
                this.search_later(Duration::ZERO, cx);
                this.notice = Some(text);
            })
            .ok();
        }));
    }

    // rendering

    // one chip per root plus "All", only when there is a choice
    fn root_chips(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if self.roots.len() < 2 {
            return None;
        }
        let chip = |id: usize,
                    label: String,
                    active: bool,
                    filter: Option<usize>,
                    cx: &mut Context<Self>| {
            div()
                .id(("root-chip", id))
                .flex_none()
                .max_w(px(110.))
                .truncate()
                .px_2()
                .rounded_full()
                .border_1()
                .border_color(if active { theme.accent } else { theme.surface0 })
                .when(active, |d| d.bg(theme.accent.opacity(0.2)))
                .text_xs()
                .text_color(if active { theme.fg } else { theme.muted_fg })
                .cursor_pointer()
                .hover(|s| s.bg(theme.hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter = filter;
                    this.search_later(Duration::ZERO, cx);
                }))
                .child(label)
        };
        let mut row = div().pl(px(22.)).flex().flex_wrap().gap(px(4.));
        row = row.child(chip(0, "All".into(), self.filter.is_none(), None, cx));
        for (ix, root) in self.roots.iter().enumerate() {
            row = row.child(chip(
                ix + 1,
                roots::folder_name(root),
                self.filter == Some(ix),
                Some(ix),
                cx,
            ));
        }
        Some(row)
    }

    fn status_text(&self) -> (String, bool) {
        let (matches, files) = self.match_counts(None);
        let plural = |n: usize, one: &str, many: &str| {
            if n == 1 {
                one.to_string()
            } else {
                many.to_string()
            }
        };
        match &self.state {
            State::Idle => (String::new(), false),
            State::Searching => (format!("Searching... {matches} found"), false),
            State::Failed(err) => (err.clone(), true),
            State::Done(summary) if summary.truncated => (
                format!(
                    "{MAX_MATCHES} results, the first ones only. Refine the query to see the rest"
                ),
                false,
            ),
            State::Done(_) if matches == 0 => ("No results".into(), false),
            State::Done(_) => (
                format!(
                    "{matches} {} in {files} {}",
                    plural(matches, "result", "results"),
                    plural(files, "file", "files")
                ),
                false,
            ),
        }
    }

    fn render_row(&mut self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let row = self.rows[ix];
        let selected = self.selected == Some(row);
        let base = div()
            .id(("result", ix))
            .h(px(ROW_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .text_xs()
            .when(selected, |d| d.bg(theme.selection))
            .when(!selected, |d| d.hover(|s| s.bg(theme.hover)))
            .on_click(cx.listener(move |this, _, _, cx| this.open_row(row, cx)));
        match row {
            Row::File(i) => {
                let file = &self.files[i];
                let name = file.rel.rsplit('/').next().unwrap_or(&file.rel).to_string();
                let dir = file
                    .rel
                    .strip_suffix(&name)
                    .unwrap_or("")
                    .trim_end_matches('/')
                    .to_string();
                let icon = files::file_icon(&name);
                let count = file.matches.len();
                let chevron = if file.collapsed {
                    "icons/chevron-right.svg"
                } else {
                    "icons/chevron-down.svg"
                };
                let replace = self.show_replace;
                base.group("file-row")
                    .pl_1()
                    .pr_2()
                    .child(
                        svg()
                            .path(chevron)
                            .size(px(12.))
                            .flex_none()
                            .text_color(theme.muted_fg),
                    )
                    .child(
                        svg()
                            .path(icon.path)
                            .size(px(13.))
                            .flex_none()
                            .text_color(gpui::rgb(icon.color)),
                    )
                    .child(div().flex_none().text_color(theme.fg).child(name))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.muted_fg)
                            .child(dir),
                    )
                    .when(replace, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .invisible()
                                .group_hover("file-row", |s| s.visible())
                                .child(
                                    div()
                                        .id(("replace-file", i))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(18.))
                                        .rounded(px(3.))
                                        .hover(|s| s.bg(theme.surface0))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.confirm_replace(Some(i), window, cx)
                                        }))
                                        .child(
                                            svg()
                                                .path("icons/replace.svg")
                                                .size(px(13.))
                                                .text_color(theme.fg),
                                        ),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .px_1()
                            .rounded_full()
                            .bg(theme.surface0)
                            .text_color(theme.fg)
                            .child(count.to_string()),
                    )
                    .into_any_element()
            }
            Row::Match(i, j) => {
                let m = &self.files[i].matches[j];
                let text = self.match_text(m, theme);
                base.pl(px(26.))
                    .pr_2()
                    .child(
                        div()
                            .flex_none()
                            .w(px(30.))
                            .text_right()
                            .text_color(theme.muted_fg)
                            .child(m.line.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(theme.fg)
                            .child(text),
                    )
                    .into_any_element()
            }
        }
    }

    // the line, trimmed for display, with the match marked (and its replacement when asked)
    fn match_text(&self, m: &LineMatch, theme: &Theme) -> StyledText {
        let (display, range) = display_line(&m.text, m.range.clone());
        let replaced = self
            .replacer
            .as_ref()
            .map(|r| r.preview(&m.text, m.range.clone()));
        match replaced {
            None => StyledText::new(display).with_highlights([(
                range,
                HighlightStyle {
                    background_color: Some(theme.find_match_active),
                    ..Default::default()
                },
            )]),
            Some(new) => {
                let old_end = range.end;
                let mut text = display.clone();
                text.insert_str(old_end, &new);
                let removed = HighlightStyle {
                    background_color: Some(theme.diff_removed_word),
                    strikethrough: Some(StrikethroughStyle {
                        thickness: px(1.),
                        color: Some(theme.git_deleted),
                    }),
                    ..Default::default()
                };
                let added = HighlightStyle {
                    background_color: Some(theme.diff_added_word),
                    ..Default::default()
                };
                let mut runs = vec![(range.clone(), removed)];
                if !new.is_empty() {
                    runs.push((old_end..old_end + new.len(), added));
                }
                StyledText::new(text).with_highlights(runs)
            }
        }
    }
}

// leading blanks are dropped and long lines start a little before the match
fn display_line(text: &str, range: Range<usize>) -> (String, Range<usize>) {
    let blanks = text.len() - text.trim_start().len();
    let mut start = blanks.min(range.start);
    if range.start - start > 40 {
        start = range.start - 30;
        while !text.is_char_boundary(start) {
            start -= 1;
        }
    }
    let prefix = if start > blanks.min(range.start) {
        "\u{2026}"
    } else {
        ""
    };
    let shown = format!("{prefix}{}", &text[start..]);
    let shift = prefix.len();
    (
        shown,
        range.start - start + shift..range.end - start + shift,
    )
}

impl Focusable for SearchPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SearchPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let width: f32 = self.width.into();
        let inner = (width - 16. - 22.).max(100.);
        let query_w = (inner - 3. * 24. - 3. * 4.).max(60.);
        self.query.update(cx, |i, _| i.set_width(px(query_w)));
        self.replace
            .update(cx, |i, _| i.set_width(px((inner - 28.).max(60.))));
        self.include.update(cx, |i, _| i.set_width(px(inner)));
        self.exclude.update(cx, |i, _| i.set_width(px(inner)));

        let (status, is_error) = self.status_text();
        let status = self.notice.clone().unwrap_or(status);
        let count = self.rows.len();
        let list = cx.processor(|this: &mut Self, range: Range<usize>, _, cx| {
            let theme = cx.global::<Theme>().clone();
            range
                .map(|ix| this.render_row(ix, &theme, cx))
                .collect::<Vec<_>>()
        });
        let (case, word, regex) = (self.case_sensitive, self.whole_word, self.regex);
        let show_replace = self.show_replace;
        let has_matches = !self.files.is_empty();

        let query_row = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .id("toggle-replace")
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(18.))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.hover))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_replace(cx)))
                    .child(
                        svg()
                            .path(if show_replace {
                                "icons/chevron-down.svg"
                            } else {
                                "icons/chevron-right.svg"
                            })
                            .size(px(12.))
                            .text_color(theme.muted_fg),
                    ),
            )
            .child(self.query.clone())
            .child(toggle_button(
                "toggle-case",
                "icons/case.svg",
                case,
                &theme,
                cx.listener(|this, _, _, cx| {
                    this.toggle(|s| s.case_sensitive = !s.case_sensitive, cx)
                }),
            ))
            .child(toggle_button(
                "toggle-word",
                "icons/whole-word.svg",
                word,
                &theme,
                cx.listener(|this, _, _, cx| this.toggle(|s| s.whole_word = !s.whole_word, cx)),
            ))
            .child(toggle_button(
                "toggle-regex",
                "icons/regex.svg",
                regex,
                &theme,
                cx.listener(|this, _, _, cx| this.toggle(|s| s.regex = !s.regex, cx)),
            ));
        let replace_row = show_replace.then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .pl(px(22.))
                .child(self.replace.clone())
                .child(
                    div()
                        .id("replace-all")
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(24.))
                        .rounded(px(4.))
                        .when(has_matches, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(theme.hover))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_replace(None, window, cx)
                                }))
                        })
                        .child(svg().path("icons/replace.svg").size(px(15.)).text_color(
                            if has_matches {
                                theme.fg
                            } else {
                                theme.muted_fg.opacity(0.5)
                            },
                        )),
                )
        });

        div()
            .id("search-panel")
            .key_context("SearchPanel")
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &ToggleCaseSensitive, _, cx| {
                this.toggle(|s| s.case_sensitive = !s.case_sensitive, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleWholeWord, _, cx| {
                this.toggle(|s| s.whole_word = !s.whole_word, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ToggleRegex, _, cx| this.toggle(|s| s.regex = !s.regex, cx)),
            )
            .on_action(
                cx.listener(|this, _: &RunSearch, _, cx| this.search_later(Duration::ZERO, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NextField, window, cx| this.cycle_field(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PrevField, window, cx| this.cycle_field(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &ReplaceAllMatches, window, cx| {
                if this.show_replace {
                    this.confirm_replace(None, window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &FocusResults, window, cx| {
                window.focus(&this.focus);
                if this.selected.is_none()
                    && let Some(first) = this.rows.first().copied()
                {
                    this.select_row(first, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &FocusQuery, window, cx| this.focus_query(None, window, cx)),
            )
            .on_action(cx.listener(|_, _: &CloseFind, _, cx| cx.emit(SearchEvent::Leave)))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .p_2()
                    .child(query_row)
                    .children(replace_row)
                    .child(div().pl(px(22.)).child(self.include.clone()))
                    .child(div().pl(px(22.)).child(self.exclude.clone()))
                    .children(self.root_chips(&theme, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .pb_1()
                    .text_xs()
                    .text_color(if is_error {
                        theme.git_deleted
                    } else {
                        theme.muted_fg
                    })
                    .child(if status.is_empty() && matches!(self.state, State::Idle) {
                        "Type to search in files".to_string()
                    } else {
                        status
                    }),
            )
            .child(
                div()
                    .id("search-results")
                    .key_context("SearchResults")
                    .track_focus(&self.focus)
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(theme.surface0)
                    .on_action(cx.listener(|this, _: &SelectNextResult, window, cx| {
                        this.step(true, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &SelectPrevResult, window, cx| {
                        this.step(false, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &OpenResult, _, cx| {
                        if let Some(row) = this.selected {
                            this.open_row(row, cx)
                        }
                    }))
                    .on_action(
                        cx.listener(|this, _: &CollapseResult, _, cx| this.set_collapsed(true, cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &ExpandResult, _, cx| this.set_collapsed(false, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, _| window.focus(&this.focus)),
                    )
                    .child(
                        uniform_list("search-rows", count, list)
                            .size_full()
                            .track_scroll(self.scroll.clone()),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_trims_blanks_and_keeps_the_range() {
        let (text, range) = display_line("    let x = 1;", 8..9);
        assert_eq!(text, "let x = 1;");
        assert_eq!(&text[range], "x");
    }

    #[test]
    fn long_lines_start_before_the_match() {
        let line = format!("{}needle tail", "a".repeat(100));
        let start = 100;
        let (text, range) = display_line(&line, start..start + 6);
        assert!(text.starts_with('\u{2026}'));
        assert_eq!(&text[range], "needle");
        assert!(text.len() < line.len());
    }
}

#[cfg(test)]
mod view_tests {
    use super::*;
    use crate::testing::{fixture, init, settle};
    use gpui::TestAppContext;
    use std::{cell::RefCell, fs};

    fn open<'a>(
        dir: &std::path::Path,
        cx: &'a mut TestAppContext,
    ) -> (Entity<SearchPanel>, &'a mut gpui::VisualTestContext) {
        init(cx);
        let root = dir.to_path_buf();
        let (panel, vcx) = cx.add_window_view(|_, cx| SearchPanel::new(vec![root], px(300.), cx));
        (panel, vcx)
    }

    fn type_query(panel: &Entity<SearchPanel>, text: &str, vcx: &mut gpui::VisualTestContext) {
        panel.update(vcx, |p, cx| {
            p.query.update(cx, |q, cx| q.set_text(text, cx))
        });
        settle(vcx);
    }

    fn found(
        panel: &Entity<SearchPanel>,
        vcx: &mut gpui::VisualTestContext,
    ) -> Vec<(String, usize)> {
        panel.read_with(vcx, |p, _| {
            p.files
                .iter()
                .map(|f| (f.rel.clone(), f.matches.len()))
                .collect()
        })
    }

    #[gpui::test]
    async fn streams_results_grouped_by_file(cx: &mut TestAppContext) {
        let dir = fixture("panel");
        let (panel, vcx) = open(&dir, cx);
        type_query(&panel, "needle", vcx);
        // sorted when done, the gitignored target folder is skipped
        assert_eq!(
            found(&panel, vcx),
            [
                ("README.md".into(), 1),
                ("src/lib.rs".into(), 1),
                ("src/main.rs".into(), 1)
            ]
        );
        let state = panel.read_with(vcx, |p, _| p.state.clone());
        assert!(matches!(state, State::Done(s) if s.matches == 3 && s.files == 3));
        // file headers and their matches are flattened into rows
        assert_eq!(panel.read_with(vcx, |p, _| p.rows.len()), 6);
        panel.update(vcx, |p, cx| {
            p.selected = Some(Row::File(0));
            p.set_collapsed(true, cx)
        });
        assert_eq!(panel.read_with(vcx, |p, _| p.rows.len()), 5);

        // toggles and globs narrow the search
        panel.update(vcx, |p, cx| p.toggle(|s| s.case_sensitive = true, cx));
        panel.update(vcx, |p, cx| {
            p.query.update(cx, |q, cx| q.set_text("Needle", cx))
        });
        settle(vcx);
        assert!(found(&panel, vcx).is_empty());
        panel.update(vcx, |p, cx| {
            p.case_sensitive = false;
            p.include.update(cx, |i, cx| i.set_text("*.rs", cx));
        });
        settle(vcx);
        let names: Vec<String> = found(&panel, vcx).into_iter().map(|f| f.0).collect();
        assert_eq!(names, ["src/lib.rs", "src/main.rs"]);
        // a bad regex is reported instead of searching
        panel.update(vcx, |p, cx| {
            p.regex = true;
            p.query.update(cx, |q, cx| q.set_text("(", cx))
        });
        settle(vcx);
        assert!(panel.read_with(vcx, |p, _| matches!(p.state, State::Failed(_))));
        let _ = fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn keyboard_selects_and_opens_a_match(cx: &mut TestAppContext) {
        let dir = fixture("panel-keys");
        let (panel, vcx) = open(&dir, cx);
        let opened = std::rc::Rc::new(RefCell::new(Vec::new()));
        let log = opened.clone();
        vcx.update(|_, cx| {
            cx.subscribe(&panel, move |_, event: &SearchEvent, _| {
                if let SearchEvent::Open {
                    path,
                    line,
                    col,
                    len,
                } = event
                {
                    log.borrow_mut().push((path.clone(), *line, *col, *len));
                }
            })
            .detach();
        });
        type_query(&panel, "needle", vcx);
        vcx.update(|window, cx| {
            let handle = panel.read(cx).query.read(cx).focus_handle(cx);
            window.focus(&handle);
        });
        // down moves from the query into the results: first row, then the first match
        vcx.simulate_keystrokes("down down enter");
        let seen = opened.borrow().clone();
        assert_eq!(seen, [(dir.join("README.md"), 1, 3, 6)]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn replace_edits_open_buffers_and_files_on_disk(cx: &mut TestAppContext) {
        let dir = fixture("panel-replace");
        let (panel, vcx) = open(&dir, cx);
        let buffer = vcx.update(|_, cx| Buffer::open(&dir.join("src/main.rs"), cx).unwrap());
        panel.update(vcx, |p, cx| {
            p.show_replace = true;
            p.replace.update(cx, |r, cx| r.set_text("pin", cx));
        });
        type_query(&panel, "needle", vcx);
        let paths: Vec<PathBuf> =
            panel.read_with(vcx, |p, _| p.files.iter().map(|f| f.path.clone()).collect());
        panel.update(vcx, |p, cx| p.replace_in(paths, cx));
        settle(vcx);
        // the open buffer changed but is not saved, the others were written
        assert!(buffer.read_with(vcx, |b, _| b.content().contains("let pin = 1")));
        assert!(
            fs::read_to_string(dir.join("src/main.rs"))
                .unwrap()
                .contains("needle")
        );
        assert_eq!(
            fs::read_to_string(dir.join("README.md")).unwrap(),
            "a pin in a haystack\n"
        );
        assert!(
            fs::read_to_string(dir.join("src/lib.rs"))
                .unwrap()
                .contains("pub fn pin()")
        );
        // the ignored folder was never touched
        assert_eq!(
            fs::read_to_string(dir.join("target/out.rs")).unwrap(),
            "needle\n"
        );
        let notice = panel.read_with(vcx, |p, _| p.notice.clone());
        assert_eq!(notice.as_deref(), Some("Replaced 3 matches in 3 files"));
        // buffer edits are one undo step
        buffer.update(vcx, |b, cx| {
            b.undo(None, cx);
        });
        assert!(buffer.read_with(vcx, |b, _| b.content().contains("let needle = 1")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn replace_uses_capture_groups_and_previews(cx: &mut TestAppContext) {
        let dir = fixture("panel-groups");
        fs::write(dir.join("src/lib.rs"), "fn a_b() {}\n").unwrap();
        let (panel, vcx) = open(&dir, cx);
        panel.update(vcx, |p, cx| {
            p.show_replace = true;
            p.regex = true;
            p.replace.update(cx, |r, cx| r.set_text("$2_$1", cx));
        });
        type_query(&panel, r"fn (\w)_(\w)", vcx);
        let preview = panel.read_with(vcx, |p, _| {
            let m = &p.files[0].matches[0];
            p.replacer
                .as_ref()
                .unwrap()
                .preview(&m.text, m.range.clone())
        });
        assert_eq!(preview, "b_a");
        panel.update(vcx, |p, cx| p.replace_in(vec![dir.join("src/lib.rs")], cx));
        settle(vcx);
        assert_eq!(
            fs::read_to_string(dir.join("src/lib.rs")).unwrap(),
            "b_a() {}\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn several_roots_are_searched_with_a_filter(cx: &mut TestAppContext) {
        let (one, two) = (fixture("multi-one"), fixture("multi-two"));
        init(cx);
        let roots = vec![one.clone(), two.clone()];
        let (panel, vcx) = cx.add_window_view(|_, cx| SearchPanel::new(roots, px(300.), cx));
        type_query(&panel, "needle", vcx);
        let (a, b) = (roots::folder_name(&one), roots::folder_name(&two));
        // the root name leads each path
        let names: Vec<String> = found(&panel, vcx).into_iter().map(|f| f.0).collect();
        assert_eq!(names.len(), 6);
        assert!(names.contains(&format!("{a}/src/lib.rs")));
        assert!(names.contains(&format!("{b}/README.md")));
        // the chip narrows the search to one root
        panel.update(vcx, |p, cx| {
            p.filter = Some(1);
            p.search_later(Duration::ZERO, cx);
        });
        settle(vcx);
        let names: Vec<String> = found(&panel, vcx).into_iter().map(|f| f.0).collect();
        assert_eq!(names.len(), 3);
        assert!(names.iter().all(|n| n.starts_with(&format!("{b}/"))));
        let _ = fs::remove_dir_all(&one);
        let _ = fs::remove_dir_all(&two);
    }
}
