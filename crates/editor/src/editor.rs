use std::{
    cell::Cell,
    io::Result as IoResult,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use gpui::{
    App, AppContext, Bounds, ClipboardItem, Context, Entity, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, Pixels, Point, SharedString, Subscription, Task, UTF16Selection,
    Window, point, px,
};
use theme::Config;
use workspace::Item;

use crate::{
    Buffer, BufferEvent, Text,
    actions::*,
    comment::toggle_comment,
    edit::{self, Plan, Unit},
    find_bar::FindState,
    motion,
    mouse::Drag,
    selection::{Selection, SelectionSet},
    wrap::WrapMap,
};

// the tether chip of the header was clicked, the app focuses the terminal block
pub struct TetherFocus;

impl EventEmitter<TetherFocus> for Editor {}

impl Editor {
    // sets or clears the label of the tether chip in the pane header
    pub fn set_tether(&mut self, label: Option<String>, cx: &mut Context<Self>) {
        if self.tether != label {
            self.tether = label;
            cx.notify();
        }
    }
}

// buffer version, cursor offset and the pair found there
pub(crate) type BracketCache = (u64, usize, Option<(usize, usize)>);

pub const BLINK_PERIOD: Duration = Duration::from_millis(500);
const BLINK_TOGGLES: usize = 20;

pub struct Editor {
    pub(crate) focus_handle: FocusHandle,
    pub(crate) buffer: Entity<Buffer>,
    pub(crate) selections: SelectionSet,
    // IME composition range, char offsets
    pub(crate) marked: Option<Range<usize>>,
    pub(crate) scroll: gpui::UniformListScrollHandle,
    pub(crate) scroll_x: Pixels,
    pub(crate) scroll_lock: crate::scroll_lock::AxisLock,
    pub(crate) wrap: WrapMap,
    pub(crate) soft_wrap: bool,
    // `tethered · zsh block 3`, set while the editor belongs to a terminal block
    pub(crate) tether: Option<String>,
    // bounds of the text view and glyph metrics, refreshed every frame
    pub(crate) bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) char_w: Pixels,
    pub(crate) gutter_w: Pixels,
    pub(crate) line_height: Pixels,
    pub(crate) max_line_w: Pixels,
    pub(crate) font_family: SharedString,
    pub(crate) font_size: Pixels,
    reveal: bool,
    // the next reveal puts the cursor row in the middle of the view
    pub(crate) center_reveal: bool,
    pub(crate) drag: Option<Drag>,
    pub(crate) mouse: Point<Pixels>,
    pub(crate) autoscroll: Option<Task<()>>,
    pub(crate) blink_visible: bool,
    blink_task: Option<Task<()>>,
    pub(crate) focused: bool,
    window_active: bool,
    pub(crate) hooked: bool,
    pub(crate) find: Option<FindState>,
    pub(crate) syntax_epoch: u64,
    pub(crate) highlight_cache: Option<crate::render::HighlightCache>,
    pub(crate) bracket_cache: Option<BracketCache>,
    pub(crate) subscriptions: Vec<Subscription>,
    // changes against the index for the gutter
    pub(crate) marks: Option<crate::gitmarks::GitMarks>,
    pub(crate) marks_task: Option<Task<()>>,
    // placeholder of a small embedded editor, such as the commit message box
    pub(crate) mini: Option<SharedString>,
    // modal editing, present while vim mode is on for this editor
    pub(crate) vim: Option<Box<crate::vimmode::VimState>>,
    pub(crate) vim_matches: Option<crate::vimmode::SearchCache>,
    pub(crate) conflicts: Option<(u64, Vec<crate::conflicts::Conflict>)>,
    pub(crate) lsp: crate::intel::LspView,
    // the config last applied, to see what a reload changed
    config_seen: Config,
}

impl Editor {
    pub fn empty(cx: &mut App) -> Entity<Self> {
        let buffer = cx.new(|_| Buffer::default());
        cx.new(|cx| Self::from_buffer(buffer, cx))
    }

    // opens the file, sharing the buffer with any other view of it
    pub fn open(path: &Path, cx: &mut App) -> IoResult<Entity<Self>> {
        let buffer = Buffer::open(path, cx)?;
        Ok(cx.new(|cx| Self::from_buffer(buffer, cx)))
    }

    pub fn from_buffer(buffer: Entity<Buffer>, cx: &mut Context<Self>) -> Self {
        let config = cx.try_global::<Config>().cloned().unwrap_or_default();
        let subscription = cx.subscribe(&buffer, Self::on_buffer_event);
        let mut subscriptions = vec![subscription];
        if let Some(epoch) = crate::gitmarks::epoch(cx) {
            subscriptions.push(cx.subscribe(&epoch, |this, _, _, cx| this.load_git(cx)));
        }
        if let Some(store) = crate::intel::store(cx) {
            let buffer = buffer.clone();
            store.update(cx, |store, cx| store.attach(&buffer, cx));
            subscriptions.push(cx.subscribe(&store, Self::on_lsp_event));
        }
        let mut this = Self {
            focus_handle: cx.focus_handle(),
            buffer,
            selections: SelectionSet::default(),
            marked: None,
            scroll: gpui::UniformListScrollHandle::new(),
            scroll_x: px(0.),
            scroll_lock: Default::default(),
            wrap: WrapMap::default(),
            soft_wrap: config.soft_wrap,
            tether: None,
            bounds: Rc::default(),
            char_w: px(8.),
            gutter_w: px(48.),
            line_height: px(20.),
            max_line_w: px(0.),
            font_family: config.font_family.clone().into(),
            font_size: px(config.font_size),
            reveal: false,
            center_reveal: false,
            drag: None,
            mouse: point(px(0.), px(0.)),
            autoscroll: None,
            blink_visible: true,
            blink_task: None,
            focused: false,
            window_active: true,
            hooked: false,
            find: None,
            syntax_epoch: 0,
            highlight_cache: None,
            bracket_cache: None,
            subscriptions,
            marks: None,
            marks_task: None,
            mini: None,
            vim: None,
            vim_matches: None,
            conflicts: None,
            lsp: crate::intel::LspView::new(config.inlay_hints),
            config_seen: config,
        };
        let observer = cx.observe_global::<Config>(Self::on_config_changed);
        this.subscriptions.push(observer);
        this.load_git(cx);
        this.sync_vim(cx);
        this
    }

    // a small editor without gutter that wraps lines, for messages and the like
    pub fn mini(placeholder: &str, cx: &mut App) -> Entity<Self> {
        let buffer = cx.new(|_| Buffer::default());
        cx.new(|cx| {
            let mut editor = Self::from_buffer(buffer, cx);
            editor.mini = Some(placeholder.to_string().into());
            editor.soft_wrap = true;
            editor
        })
    }

    pub fn set_placeholder(&mut self, placeholder: &str, cx: &mut Context<Self>) {
        if self.mini.is_some() {
            self.mini = Some(placeholder.to_string().into());
            cx.notify();
        }
    }

    pub fn content(&self, cx: &App) -> String {
        self.buffer_string(cx)
    }

    // replaces everything with `text` and puts the cursor at its end
    pub fn set_content(&mut self, text: &str, cx: &mut Context<Self>) {
        let len = self.buffer.read(cx).text().len();
        let end = text.chars().count();
        let plan = Plan {
            edits: vec![(0..len, text.to_string())],
            selections: SelectionSet::single(Selection::cursor(end)),
            kind: crate::history::EditKind::Other,
        };
        self.apply_plan(plan, cx);
    }

    // moves the cursor to a 1 based line and column
    pub fn go_to(&mut self, line: usize, col: usize, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let line = line
            .saturating_sub(1)
            .min(text.line_count().saturating_sub(1));
        let col = col.saturating_sub(1).min(text.line_len(line));
        let at = text.line_start(line) + col;
        self.set_selections(SelectionSet::single(Selection::cursor(at)), cx);
    }

    // selects `len` chars from a 1 based line and column, optionally centered in the view
    pub fn select_at(
        &mut self,
        line: usize,
        col: usize,
        len: usize,
        center: bool,
        cx: &mut Context<Self>,
    ) {
        let text = self.text(cx);
        let line = line
            .saturating_sub(1)
            .min(text.line_count().saturating_sub(1));
        let start = text.line_start(line) + col.saturating_sub(1).min(text.line_len(line));
        let end = (start + len).min(text.len());
        self.center_reveal = center;
        self.set_selections(SelectionSet::single(Selection::new(start, end)), cx);
    }

    pub fn selected_text(&self, cx: &App) -> Option<String> {
        let text = self.buffer.read(cx).text();
        let selection = self.selections.primary();
        (!selection.is_empty()).then(|| text.text_for_range(selection.range()))
    }

    pub(crate) fn text(&self, cx: &App) -> Text {
        self.buffer.read(cx).text().clone()
    }

    fn on_buffer_event(
        &mut self,
        buffer: Entity<Buffer>,
        event: &BufferEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            BufferEvent::Edited { applied, origin } => {
                for a in applied {
                    self.vim_edited(&a.edits);
                }
                self.schedule_marks(cx);
                self.lsp_edited(applied, *origin != Some(cx.entity_id()), cx);
                let text = buffer.read(cx).text().clone();
                if applied.len() == 1 {
                    self.wrap.apply(&applied[0].lines, &text);
                } else {
                    self.wrap.rebuild(&text);
                }
                if *origin != Some(cx.entity_id()) {
                    for a in applied {
                        self.selections = self
                            .selections
                            .transform(&a.spans, crate::change::Bias::Before);
                    }
                    self.selections = self.selections.clamp(text.len());
                    self.marked = None;
                }
            }
            BufferEvent::Reparsed => self.syntax_epoch += 1,
            BufferEvent::Saved | BufferEvent::Meta => {
                if let Some(store) = crate::intel::store(cx) {
                    store.update(cx, |store, cx| store.attach(&buffer, cx));
                }
            }
        }
        cx.notify();
    }

    // state helpers

    pub(crate) fn set_selections(&mut self, selections: SelectionSet, cx: &mut Context<Self>) {
        self.selections = selections;
        self.marked = None;
        self.reveal = true;
        self.restart_blink(cx);
        self.lsp_selection_changed(cx);
        cx.notify();
    }

    pub(crate) fn request_reveal(&mut self) {
        self.reveal = true;
    }

    pub(crate) fn take_reveal(&mut self) -> bool {
        std::mem::take(&mut self.reveal)
    }

    pub(crate) fn visible_height(&self) -> Pixels {
        self.scroll
            .0
            .borrow()
            .last_item_size
            .map_or(px(0.), |s| s.item.height)
    }

    fn page_rows(&self) -> usize {
        let rows = (self.visible_height() / self.line_height) as usize;
        if rows == 0 {
            20
        } else {
            rows.saturating_sub(1).max(1)
        }
    }

    // width of the text area in columns, used by soft wrap
    pub(crate) fn text_cols(&self) -> Option<usize> {
        let width = self.bounds.get().size.width;
        if width <= px(0.) {
            return None;
        }
        let avail = width - self.gutter_w - px(16.);
        Some(((avail / self.char_w) as usize).max(8))
    }

    pub(crate) fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.blink_visible = true;
        self.blink_task = None;
        if !(self.focused && self.window_active) {
            return;
        }
        self.blink_task = Some(cx.spawn(async move |this, cx| {
            // solid for a period after input, then blink for a while, then stay solid
            cx.background_executor().timer(BLINK_PERIOD).await;
            for _ in 0..BLINK_TOGGLES {
                let toggled = this.update(cx, |this, cx| {
                    this.blink_visible = !this.blink_visible;
                    cx.notify();
                });
                if toggled.is_err() {
                    return;
                }
                cx.background_executor().timer(BLINK_PERIOD).await;
            }
            this.update(cx, |this, cx| {
                this.blink_visible = true;
                cx.notify();
            })
            .ok();
        }));
    }

    pub(crate) fn set_focus_state(&mut self, focused: bool, active: bool, cx: &mut Context<Self>) {
        self.focused = focused;
        self.window_active = active;
        self.restart_blink(cx);
        cx.notify();
    }

    // movement

    fn mv(
        &mut self,
        extend: bool,
        cx: &mut Context<Self>,
        f: impl Fn(&Text, &WrapMap, &Selection) -> Selection,
    ) {
        let text = self.text(cx);
        let new = self.selections.map(|s| {
            let moved = f(&text, &self.wrap, s);
            if extend {
                Selection {
                    anchor: s.anchor,
                    head: moved.head,
                    goal: moved.goal,
                }
            } else {
                Selection {
                    anchor: moved.head,
                    ..moved
                }
            }
        });
        self.set_selections(new, cx);
    }

    fn move_left(&mut self, extend: bool, cx: &mut Context<Self>) {
        let collapse = !extend;
        self.mv(extend, cx, move |text, _, s| {
            if collapse && !s.is_empty() {
                return Selection::cursor(s.start());
            }
            let mut to = s.head.saturating_sub(1);
            if to > 0 && text.char_at(to) == Some('\n') && text.char_at(to - 1) == Some('\r') {
                to -= 1;
            }
            Selection::cursor(to)
        });
    }

    fn move_right(&mut self, extend: bool, cx: &mut Context<Self>) {
        let collapse = !extend;
        self.mv(extend, cx, move |text, _, s| {
            if collapse && !s.is_empty() {
                return Selection::cursor(s.end());
            }
            let mut to = (s.head + 1).min(text.len());
            if text.char_at(s.head) == Some('\r') && text.char_at(s.head + 1) == Some('\n') {
                to = (to + 1).min(text.len());
            }
            Selection::cursor(to)
        });
    }

    fn move_rows(&mut self, rows: isize, extend: bool, cx: &mut Context<Self>) {
        self.mv(extend, cx, move |text, wrap, s| {
            let (to, goal) = wrap.move_vertical(text, s.head, s.goal, rows);
            Selection {
                anchor: to,
                head: to,
                goal: Some(goal),
            }
        });
    }

    fn move_word(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        self.mv(extend, cx, move |text, _, s| {
            let to = if forward {
                motion::word_right(text, s.head)
            } else {
                motion::word_left(text, s.head)
            };
            Selection::cursor(to)
        });
    }

    fn move_home(&mut self, extend: bool, cx: &mut Context<Self>) {
        self.mv(extend, cx, |text, _, s| {
            Selection::cursor(motion::smart_home(text, s.head))
        });
    }

    fn move_end(&mut self, extend: bool, cx: &mut Context<Self>) {
        self.mv(extend, cx, |text, _, s| {
            let line = text.point(s.head).0;
            Selection::cursor(text.line_end(line))
        });
    }

    fn move_doc(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        self.mv(extend, cx, move |text, _, _| {
            Selection::cursor(if end { text.len() } else { 0 })
        });
    }

    fn select_line(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let new = self.selections.map(|s| {
            let start = motion::line_range_at(&text, s.start()).start;
            let end = motion::line_range_at(
                &text,
                s.end().saturating_sub(usize::from(
                    s.end() > s.start() && s.end() == text.line_start(text.point(s.end()).0),
                )),
            )
            .end;
            Selection::new(start, end)
        });
        self.set_selections(new, cx);
    }

    fn add_cursor(&mut self, rows: isize, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let mut set = self.selections.clone();
        for s in self.selections.items() {
            let (row, x) = self.wrap.offset_to_row(&text, s.head);
            let Some(target) = self.wrap.step_rows(row, rows, self.wrap.row_count(&text)) else {
                continue;
            };
            let goal = s.goal.unwrap_or(x);
            let to = self.wrap.row_to_offset(&text, target, goal);
            set.add(Selection {
                anchor: to,
                head: to,
                goal: Some(goal),
            });
        }
        self.set_selections(set, cx);
    }

    fn select_next_occurrence(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let primary = self.selections.primary();
        if primary.is_empty() {
            if let Some(word) = motion::word_at(&text, primary.head) {
                let mut set = self.selections.clone();
                set.add(Selection::new(word.start, word.end));
                // an existing cursor inside the word is replaced by the word
                let items: Vec<Selection> = set
                    .items()
                    .iter()
                    .copied()
                    .filter(|s| s.is_empty() && !word.contains(&s.head) || !s.is_empty())
                    .collect();
                let primary = items.iter().position(|s| s.range() == word).unwrap_or(0);
                self.set_selections(SelectionSet::from_vec(items, primary), cx);
            }
            return;
        }
        let needle = text.text_for_range(primary.range());
        let haystack = text.text_for_range(0..text.len());
        let from = text.char_to_byte(self.selections.items().last().map_or(0, |s| s.end()));
        let to_range = |byte: usize| {
            let start = text.byte_to_char(byte);
            start..start + needle.chars().count()
        };
        let existing = |r: &Range<usize>| self.selections.items().iter().any(|s| s.range() == *r);
        let found = haystack[from..]
            .find(&needle)
            .map(|i| from + i)
            .into_iter()
            .chain(haystack[..from].find(&needle))
            .map(to_range)
            .find(|r| !existing(r));
        if let Some(range) = found {
            let mut set = self.selections.clone();
            set.add(Selection::new(range.start, range.end));
            self.set_selections(set, cx);
        }
    }

    // editing

    pub(crate) fn apply_plan(&mut self, plan: Plan, cx: &mut Context<Self>) {
        let before = self.selections.clone();
        let origin = cx.entity_id();
        let edits = plan.edits;
        if let Some(session) = &mut self.lsp.snippet {
            let spans: Vec<crate::change::ChangeSpan> = edits
                .iter()
                .map(|(r, t)| crate::change::ChangeSpan {
                    start: r.start,
                    old_len: r.end - r.start,
                    new_len: t.chars().count(),
                })
                .collect();
            session.transform(&spans);
        }
        let after = plan.selections;
        let kind = plan.kind;
        self.buffer.update(cx, |buffer, cx| {
            buffer.edit(&edits, &before, &after, kind, Some(origin), cx)
        });
        self.set_selections(after, cx);
    }

    fn edit_with(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&Text, &SelectionSet) -> Option<Plan>,
    ) {
        let text = self.text(cx);
        if let Some(plan) = f(&text, &self.selections) {
            self.apply_plan(plan, cx);
        }
    }

    pub(crate) fn undo(&mut self, cx: &mut Context<Self>) -> bool {
        let origin = cx.entity_id();
        let restored = self.buffer.update(cx, |b, cx| b.undo(Some(origin), cx));
        let done = restored.is_some();
        self.after_history(restored, cx);
        done
    }

    pub(crate) fn redo(&mut self, cx: &mut Context<Self>) -> bool {
        let origin = cx.entity_id();
        let restored = self.buffer.update(cx, |b, cx| b.redo(Some(origin), cx));
        let done = restored.is_some();
        self.after_history(restored, cx);
        done
    }

    fn after_history(&mut self, restored: Option<SelectionSet>, cx: &mut Context<Self>) {
        if let Some(selections) = restored {
            let len = self.buffer.read(cx).text().len();
            self.set_selections(selections.clamp(len), cx);
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        cx.write_to_clipboard(ClipboardItem::new_string(edit::copy_text(
            &text,
            &self.selections,
        )));
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(clip) = cx.read_from_clipboard().and_then(|c| c.text()) {
            let plan = edit::paste(&self.selections, &clip);
            self.apply_plan(plan, cx);
        }
    }

    fn toggle_comment(&mut self, cx: &mut Context<Self>) {
        let style = self
            .buffer
            .read(cx)
            .syntax()
            .language
            .and_then(|l| l.comment);
        let Some(style) = style else { return };
        self.edit_with(cx, |text, sels| toggle_comment(text, sels, style));
    }

    // applies what a config reload changed, leaving per editor toggles alone otherwise
    fn on_config_changed(&mut self, cx: &mut Context<Self>) {
        let new = cx.try_global::<Config>().cloned().unwrap_or_default();
        let old = std::mem::replace(&mut self.config_seen, new.clone());
        self.sync_vim(cx);
        if old.font_family != new.font_family {
            self.font_family = new.font_family.clone().into();
        }
        if old.font_size != new.font_size {
            self.font_size = px(new.font_size);
        }
        if self.mini.is_none() {
            if old.soft_wrap != new.soft_wrap && self.soft_wrap != new.soft_wrap {
                self.toggle_soft_wrap(cx);
            }
            if old.inlay_hints != new.inlay_hints && self.lsp.inlay_on != new.inlay_hints {
                self.toggle_inlay_hints(cx);
            }
        }
        cx.notify();
    }

    // 1 based line and column of the cursor and the first visible row, for session restore
    pub fn view_state(&self, cx: &App) -> (usize, usize, usize) {
        let (line, col) = self
            .buffer
            .read(cx)
            .text()
            .point(self.selections.primary().head);
        let offset = self.scroll.0.borrow().base_handle.offset().y;
        let top = (-offset / self.line_height).max(0.) as usize;
        (line + 1, col + 1, top)
    }

    // puts the cursor back and scrolls to `top` without moving the view to the cursor
    pub fn restore_view(&mut self, line: usize, col: usize, top: usize, cx: &mut Context<Self>) {
        self.go_to(line, col, cx);
        self.reveal = false;
        self.center_reveal = false;
        self.scroll.scroll_to_item(top, gpui::ScrollStrategy::Top);
    }

    pub(crate) fn toggle_soft_wrap(&mut self, cx: &mut Context<Self>) {
        self.soft_wrap = !self.soft_wrap;
        self.scroll_x = px(0.);
        self.request_reveal();
        cx.notify();
    }

    pub(crate) fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_hover(cx);
        if self.lsp.snippet.take().is_some() {
            return;
        }
        if self.selections.len() > 1 {
            let mut set = self.selections.clone();
            set.collapse_to_primary();
            self.set_selections(set, cx);
        } else if self.find.is_some() {
            self.close_find(window, cx);
        }
    }

    // saving

    fn write(&mut self, path: PathBuf, cx: &mut Context<Self>) -> bool {
        let saved = self.buffer.update(cx, |b, cx| b.save(&path, cx));
        match saved {
            Ok(()) => {
                Buffer::register(&self.buffer, &path, cx);
                true
            }
            Err(err) => {
                eprintln!("save failed: {err}");
                false
            }
        }
    }

    // formats first when the language wants it on save, bounded so saving never hangs
    pub(crate) fn save_task(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        if self.should_format_on_save(cx) {
            let format = self.format_task(Duration::from_secs(2), false, cx);
            return cx.spawn(async move |this, cx| {
                format.await;
                match this.update(cx, |this, cx| this.save_now(cx)) {
                    Ok(task) => task.await,
                    Err(_) => false,
                }
            });
        }
        self.save_now(cx)
    }

    fn save_now(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        if let Some(path) = self.buffer.read(cx).path().map(Path::to_path_buf) {
            return Task::ready(self.write(path, cx));
        }
        let dir = std::env::current_dir().unwrap_or_default();
        let picked = cx.prompt_for_new_path(&dir, None);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return false;
            };
            this.update(cx, |this, cx| this.write(path, cx))
                .unwrap_or(false)
        })
    }

    // action wiring

    pub(crate) fn register_actions<E: gpui::InteractiveElement>(
        el: E,
        cx: &mut Context<Self>,
    ) -> E {
        el.on_action(cx.listener(|this, _: &MoveLeft, _, cx| this.move_left(false, cx)))
            .on_action(cx.listener(|this, _: &MoveRight, _, cx| this.move_right(false, cx)))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_rows(-1, false, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_rows(1, false, cx)))
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| this.move_left(true, cx)))
            .on_action(cx.listener(|this, _: &SelectRight, _, cx| this.move_right(true, cx)))
            .on_action(cx.listener(|this, _: &SelectUp, _, cx| this.move_rows(-1, true, cx)))
            .on_action(cx.listener(|this, _: &SelectDown, _, cx| this.move_rows(1, true, cx)))
            .on_action(
                cx.listener(|this, _: &MoveWordLeft, _, cx| this.move_word(false, false, cx)),
            )
            .on_action(
                cx.listener(|this, _: &MoveWordRight, _, cx| this.move_word(true, false, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectWordLeft, _, cx| this.move_word(false, true, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectWordRight, _, cx| this.move_word(true, true, cx)),
            )
            .on_action(cx.listener(|this, _: &MoveHome, _, cx| this.move_home(false, cx)))
            .on_action(cx.listener(|this, _: &MoveEnd, _, cx| this.move_end(false, cx)))
            .on_action(cx.listener(|this, _: &SelectHome, _, cx| this.move_home(true, cx)))
            .on_action(cx.listener(|this, _: &SelectEnd, _, cx| this.move_end(true, cx)))
            .on_action(cx.listener(|this, _: &MoveToStart, _, cx| this.move_doc(false, false, cx)))
            .on_action(cx.listener(|this, _: &MoveToEnd, _, cx| this.move_doc(true, false, cx)))
            .on_action(cx.listener(|this, _: &SelectToStart, _, cx| this.move_doc(false, true, cx)))
            .on_action(cx.listener(|this, _: &SelectToEnd, _, cx| this.move_doc(true, true, cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| {
                this.move_rows(-(this.page_rows() as isize), false, cx)
            }))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| {
                this.move_rows(this.page_rows() as isize, false, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectPageUp, _, cx| {
                this.move_rows(-(this.page_rows() as isize), true, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectPageDown, _, cx| {
                this.move_rows(this.page_rows() as isize, true, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                let len = this.buffer.read(cx).text().len();
                this.set_selections(SelectionSet::single(Selection::new(0, len)), cx);
            }))
            .on_action(cx.listener(|this, _: &SelectLine, _, cx| this.select_line(cx)))
            .on_action(cx.listener(|this, _: &AddCursorAbove, _, cx| this.add_cursor(-1, cx)))
            .on_action(cx.listener(|this, _: &AddCursorBelow, _, cx| this.add_cursor(1, cx)))
            .on_action(
                cx.listener(|this, _: &SelectNextOccurrence, _, cx| {
                    this.select_next_occurrence(cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &CollapseSelection, window, cx| this.escape(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Backspace, _, cx| {
                this.edit_with(cx, |t, s| Some(edit::delete_back(t, s, Unit::Char)));
                this.completion_deleted(cx);
            }))
            .on_action(cx.listener(|this, _: &DeleteForward, _, cx| {
                this.edit_with(cx, |t, s| Some(edit::delete_forward(t, s, Unit::Char)))
            }))
            .on_action(cx.listener(|this, _: &DeleteWordLeft, _, cx| {
                this.edit_with(cx, |t, s| Some(edit::delete_back(t, s, Unit::Word)))
            }))
            .on_action(cx.listener(|this, _: &DeleteWordRight, _, cx| {
                this.edit_with(cx, |t, s| Some(edit::delete_forward(t, s, Unit::Word)))
            }))
            .on_action(cx.listener(|this, _: &DeleteToLineStart, _, cx| {
                this.edit_with(cx, |t, s| Some(edit::delete_back(t, s, Unit::Line)))
            }))
            .on_action(cx.listener(|this, _: &DeleteToLineEnd, _, cx| {
                this.edit_with(cx, |t, s| Some(edit::delete_forward(t, s, Unit::Line)))
            }))
            .on_action(cx.listener(|this, _: &Enter, _, cx| {
                this.edit_with(cx, |t, s| Some(edit::newline(t, s)))
            }))
            .on_action(cx.listener(|this, _: &Tab, _, cx| {
                if !this.snippet_tab(false, cx) {
                    this.edit_with(cx, |t, s| Some(edit::indent(t, s, false)))
                }
            }))
            .on_action(cx.listener(|this, _: &Outdent, _, cx| {
                if !this.snippet_tab(true, cx) {
                    this.edit_with(cx, |t, s| Some(edit::indent(t, s, true)))
                }
            }))
            .on_action(cx.listener(|this, _: &Undo, _, cx| {
                this.undo(cx);
            }))
            .on_action(cx.listener(|this, _: &Redo, _, cx| {
                this.redo(cx);
            }))
            .on_action(cx.listener(|this, _: &Copy, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &Cut, _, cx| {
                this.copy(cx);
                this.edit_with(cx, |t, s| Some(edit::cut(t, s)))
            }))
            .on_action(cx.listener(|this, _: &Paste, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &ToggleComment, _, cx| this.toggle_comment(cx)))
            .on_action(cx.listener(|this, _: &ToggleSoftWrap, _, cx| this.toggle_soft_wrap(cx)))
    }
}

impl Item for Editor {
    fn title(&self, cx: &App) -> SharedString {
        self.buffer
            .read(cx)
            .path()
            .and_then(|p| p.file_name())
            .map_or("untitled".into(), |n| {
                n.to_string_lossy().into_owned().into()
            })
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.buffer.read(cx).is_dirty()
    }

    fn path(&self, cx: &App) -> Option<PathBuf> {
        self.buffer.read(cx).path().map(Path::to_path_buf)
    }

    fn go_to(&mut self, line: usize, col: usize, len: usize, center: bool, cx: &mut Context<Self>) {
        self.select_at(line, col, len, center, cx);
    }

    fn selected_text(&self, cx: &App) -> Option<String> {
        Editor::selected_text(self, cx)
    }

    fn line_count(&self, cx: &App) -> Option<usize> {
        Some(self.buffer.read(cx).text().line_count())
    }

    fn language_name(&self, cx: &App) -> Option<String> {
        let buffer = self.buffer.read(cx);
        buffer
            .syntax()
            .language
            .map(|l| crate::language::display_name(l.name))
    }

    fn mode_text(&self, cx: &App) -> Option<String> {
        self.vim_status(cx)
    }

    fn cursor_position(&self, cx: &App) -> Option<(usize, usize)> {
        let (line, col) = self
            .buffer
            .read(cx)
            .text()
            .point(self.selections.primary().head);
        Some((line + 1, col + 1))
    }

    fn buffer_id(&self) -> Option<gpui::EntityId> {
        Some(self.buffer.entity_id())
    }

    fn disk_state(&self, cx: &App) -> workspace::DiskState {
        self.buffer.read(cx).disk_state()
    }

    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Task<bool> {
        self.save_task(cx)
    }

    // untitled buffers are not restored
    fn saved(&self, cx: &App) -> Option<workspace::SavedItem> {
        let path = self.buffer.read(cx).path()?.to_path_buf();
        let (line, col, top) = self.view_state(cx);
        Some(workspace::SavedItem::Editor {
            path,
            line,
            col,
            top,
        })
    }

    // a file backed editor can be viewed twice, an untitled one stays alone
    fn tether_label(&self, _: &App) -> Option<String> {
        self.tether.clone()
    }

    fn tether_focus(&mut self, cx: &mut Context<Self>) {
        cx.emit(TetherFocus);
    }

    fn duplicate(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<Entity<Self>> {
        self.buffer.read(cx).path()?;
        let buffer = self.buffer.clone();
        let selections = self.selections.clone();
        Some(cx.new(|cx| {
            let mut editor = Self::from_buffer(buffer, cx);
            editor.selections = selections;
            editor
        }))
    }
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

// input method

impl Editor {
    fn input_range(&self, text: &Text, range: Option<Range<usize>>) -> Option<Range<usize>> {
        let len = text.len();
        range
            .map(|r| {
                text.offset_from_utf16(r.start).min(len)..text.offset_from_utf16(r.end).min(len)
            })
            .or_else(|| self.marked.clone())
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.text(cx);
        let total = text.offset_to_utf16(text.len());
        let start = text.offset_from_utf16(range.start.min(total));
        let end = text.offset_from_utf16(range.end.min(total)).max(start);
        *adjusted_range = Some(text.offset_to_utf16(start)..text.offset_to_utf16(end));
        Some(text.text_for_range(start..end))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let text = self.text(cx);
        let s = self.selections.primary();
        Some(UTF16Selection {
            range: text.offset_to_utf16(s.start())..text.offset_to_utf16(s.end()),
            reversed: s.reversed(),
        })
    }

    fn marked_text_range(&self, _: &mut Window, cx: &mut Context<Self>) -> Option<Range<usize>> {
        let range = self.marked.as_ref()?;
        let text = self.buffer.read(cx).text();
        Some(text.offset_to_utf16(range.start)..text.offset_to_utf16(range.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.text(cx);
        match self.input_range(&text, range) {
            // composition or an explicit range: a plain replacement at one place
            Some(range) => {
                let end = range.start + new_text.chars().count();
                let plan = Plan {
                    edits: vec![(range, new_text.to_string())],
                    selections: SelectionSet::single(Selection::cursor(end)),
                    kind: crate::history::EditKind::Other,
                };
                self.apply_plan(plan, cx);
            }
            None => {
                let plan = edit::insert(&text, &self.selections, new_text, true);
                self.apply_plan(plan, cx);
                self.completion_typed(new_text, cx);
            }
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.text(cx);
        let range = self
            .input_range(&text, range)
            .unwrap_or_else(|| self.selections.primary().range());
        let start = range.start;
        let end = start + new_text.chars().count();
        let plan = Plan {
            edits: vec![(range, new_text.to_string())],
            selections: SelectionSet::single(Selection::cursor(end)),
            kind: crate::history::EditKind::Other,
        };
        let _ = window;
        self.apply_plan(plan, cx);
        if new_text.is_empty() {
            return;
        }
        self.marked = Some(start..end);
        if let Some(selected) = new_selected_range {
            let text = self.text(cx);
            let base = text.offset_to_utf16(start);
            let caret = text
                .offset_from_utf16(base + selected.end)
                .clamp(start, end);
            self.selections = SelectionSet::single(Selection::cursor(caret));
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // enough for the candidate window: the row of the range start
        let text = self.text(cx);
        let offset = text.offset_from_utf16(range.start).min(text.len());
        let (row, x) = self.wrap.offset_to_row(&text, offset);
        let offset_y = self.scroll.0.borrow().base_handle.offset().y;
        let origin = element_bounds.origin
            + point(
                self.gutter_w + self.char_w * x as f32 - self.scroll_x,
                self.line_height * row as f32 + offset_y,
            );
        Some(Bounds::new(
            origin,
            gpui::size(self.char_w, self.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let text = self.text(cx);
        let offset = self.offset_at(position, &text);
        Some(text.offset_to_utf16(offset))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn a_config_reload_updates_open_editors_but_keeps_their_own_toggles(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(theme::Theme::dark());
            cx.set_global(Config::default());
        });
        let editor = cx.update(Editor::empty);
        let other = cx.update(Editor::empty);
        // alt+z in one editor, then the config changes the font and leaves soft wrap alone
        editor.update(cx, |e, cx| e.toggle_soft_wrap(cx));
        cx.update(|cx| {
            cx.set_global(Config {
                font_size: 18.0,
                font_family: "Monaco".into(),
                ..Config::default()
            })
        });
        editor.read_with(cx, |e, _| {
            assert_eq!(e.font_size, px(18.));
            assert_eq!(e.font_family.as_ref(), "Monaco");
            assert!(e.soft_wrap);
        });
        // turning soft wrap on in the config reaches editors that had it off, hints follow too
        cx.update(|cx| {
            cx.set_global(Config {
                font_size: 18.0,
                font_family: "Monaco".into(),
                soft_wrap: true,
                inlay_hints: false,
                ..Config::default()
            })
        });
        other.read_with(cx, |e, _| {
            assert!(e.soft_wrap);
            assert!(!e.lsp.inlay_on);
        });
        // and off again
        cx.update(|cx| cx.set_global(Config::default()));
        other.read_with(cx, |e, _| assert!(!e.soft_wrap && e.lsp.inlay_on));
    }

    #[gpui::test]
    fn view_state_round_trips(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(theme::Theme::dark());
            cx.set_global(Config::default());
        });
        let editor = cx.update(Editor::empty);
        editor.update(cx, |e, cx| {
            e.set_content("one\ntwo\nthree\n", cx);
            e.restore_view(2, 3, 0, cx);
        });
        assert_eq!(editor.read_with(cx, |e, cx| e.view_state(cx)), (2, 3, 0));
    }
}
