// the editor side of vim mode: key interception, the host the engine edits through, and the
// bits that need the window (cursor shapes, command line, labels)
use std::{ops::Range, path::PathBuf, time::Duration};

use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, EventEmitter, Global,
    IntoElement, Keystroke, ParentElement, Styled, Task, WeakEntity, Window,
    div, px,
};
use theme::{Config, Theme};
use vim::{Host, HostCmd, InsertAction, MapMode, Scroll, Sel};

use crate::{
    Editor, Text,
    edit::{self, Unit},
    find::{self, Matches},
    intel::NavKind,
    selection::{Selection, SelectionSet},
};

// what vim commands ask of the application, which owns panes and files
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VimRequest {
    Open(PathBuf),
    SaveAll,
    Close { force: bool },
    QuitAll,
    SplitRight,
    SplitDown,
    NextTab,
    PrevTab,
    FocusPane(char),
    Message(String),
}

pub struct VimBus;

impl EventEmitter<VimRequest> for VimBus {}

struct GlobalBus(Entity<VimBus>);

impl Global for GlobalBus {}

pub fn vim_bus(cx: &mut App) -> Entity<VimBus> {
    if let Some(bus) = cx.try_global::<GlobalBus>() {
        return bus.0.clone();
    }
    let bus = cx.new(|_| VimBus);
    cx.set_global(GlobalBus(bus.clone()));
    bus
}

// registers, search and macros shared by every editor
#[derive(Default)]
struct SharedVim(vim::Shared);

impl Global for SharedVim {}

// editors with vim mode on, so the keystroke hook can find the one that has the focus
#[derive(Default)]
pub(crate) struct Registry(pub(crate) Vec<WeakEntity<Editor>>);

impl Global for Registry {}

pub(crate) struct VimState {
    vim: vim::Vim,
    timer: Option<Task<()>>,
    labels: Vec<(usize, String)>,
    search: Option<String>,
    // edits made through the host that the buffer events will report again
    own: std::collections::VecDeque<Vec<(Range<usize>, String)>>,
}

impl VimState {
    #[cfg(test)]
    pub(crate) fn cmdline_for_test(&self) -> Option<String> {
        self.vim.cmdline_view().map(|(t, _)| t)
    }
}

pub(crate) struct SearchCache {
    version: u64,
    source: String,
    pub matches: Matches,
}

// the text of the cheat sheet command
pub fn vim_cheat_sheet() -> &'static str {
    vim::CHEAT_SHEET
}

pub(crate) fn init(cx: &mut App) {
    cx.intercept_keystrokes(|event, window, cx| {
        let Some(key) = to_key(&event.keystroke) else {
            return;
        };
        let Some(focus) = window.focused(cx) else {
            return;
        };
        let target = cx.try_global::<Registry>().and_then(|registry| {
            registry.0.iter().find_map(|weak| {
                let editor = weak.upgrade()?;
                (editor.read(cx).focus_handle == focus).then_some(editor)
            })
        });
        let Some(editor) = target else {
            return;
        };
        let handled = editor.update(cx, |editor, cx| editor.vim_key(key, window, cx));
        if handled {
            cx.stop_propagation();
        }
    })
    .detach();
}

// the engine's key for a keystroke, none for the ones that belong to the editor and the app
fn to_key(k: &Keystroke) -> Option<vim::Key> {
    let m = &k.modifiers;
    if m.platform || m.function || m.alt {
        return None;
    }
    use vim::Code;
    let named = match k.key.as_str() {
        "escape" => Some(Code::Esc),
        "enter" => Some(Code::Enter),
        "backspace" => Some(Code::Backspace),
        "tab" => Some(Code::Tab),
        "delete" => Some(Code::Delete),
        "up" => Some(Code::Up),
        "down" => Some(Code::Down),
        "left" => Some(Code::Left),
        "right" => Some(Code::Right),
        "home" => Some(Code::Home),
        "end" => Some(Code::End),
        "pageup" => Some(Code::PageUp),
        "pagedown" => Some(Code::PageDown),
        _ => None,
    };
    if let Some(code) = named {
        // shifted arrows and tab keep selecting and outdenting
        if m.shift && code != Code::Enter {
            return None;
        }
        return Some(vim::Key {
            code,
            ctrl: m.control,
        });
    }
    if k.key == "space" {
        return (!m.control).then(|| vim::Key::ch(' '));
    }
    let mut chars = k.key.chars();
    let first = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if m.control {
        return Some(vim::Key::ctrl(first.to_ascii_lowercase()));
    }
    let typed = k
        .key_char
        .as_deref()
        .and_then(|s| {
            let mut it = s.chars();
            let c = it.next()?;
            it.next().is_none().then_some(c)
        })
        .unwrap_or(if m.shift {
            first.to_ascii_uppercase()
        } else {
            first
        });
    Some(vim::Key::ch(typed))
}

fn mappings(config: &Config) -> vim::Mappings {
    let table = |m: &std::collections::HashMap<String, String>| -> Vec<(String, String)> {
        m.iter().map(|(a, b)| (a.clone(), b.clone())).collect()
    };
    let v = &config.vim;
    vim::Mappings::from_tables(
        &v.leader,
        &[
            (MapMode::Normal, false, table(&v.nmap)),
            (MapMode::Normal, true, table(&v.nnoremap)),
            (MapMode::Insert, false, table(&v.imap)),
            (MapMode::Insert, true, table(&v.inoremap)),
            (MapMode::Visual, false, table(&v.vmap)),
            (MapMode::Visual, true, table(&v.vnoremap)),
            (MapMode::Operator, false, table(&v.omap)),
            (MapMode::Operator, true, table(&v.onoremap)),
        ],
    )
}

// the options and mappings of the config go into the state every editor shares
pub(crate) fn apply_config(cx: &mut App) {
    let config = cx.try_global::<Config>().cloned().unwrap_or_default();
    let shared = &mut cx.default_global::<SharedVim>().0;
    shared.opts.system_clipboard = config.vim_use_system_clipboard;
    shared.opts.timeout_ms = config.vim_timeout_ms;
    shared.maps = mappings(&config);
}

impl Editor {
    // switches vim mode on or off to match the config
    pub(crate) fn sync_vim(&mut self, cx: &mut Context<Self>) {
        let want = cx
            .try_global::<Config>()
            .is_some_and(|config| config.vim_mode)
            && self.mini.is_none();
        if want && self.vim.is_none() {
            self.vim = Some(Box::new(VimState {
                vim: vim::Vim::new(),
                timer: None,
                labels: Vec::new(),
                search: None,
                own: Default::default(),
            }));
            let me = cx.weak_entity();
            let registry = cx.default_global::<Registry>();
            registry.0.retain(|w| w.upgrade().is_some());
            registry.0.push(me);
            apply_config(cx);
        } else if !want && self.vim.is_some() {
            self.vim = None;
            self.vim_matches = None;
            if let Some(registry) = cx.try_global::<Registry>() {
                let me = cx.entity_id();
                let keep: Vec<_> = registry
                    .0
                    .iter()
                    .filter(|w| w.entity_id() != me && w.upgrade().is_some())
                    .cloned()
                    .collect();
                cx.set_global(Registry(keep));
            }
        } else if want {
            apply_config(cx);
        }
        cx.notify();
    }

    pub fn vim_enabled(&self) -> bool {
        self.vim.is_some()
    }

    // the mode line for the status bar
    pub fn vim_status(&self, cx: &App) -> Option<String> {
        let state = self.vim.as_ref()?;
        let name = match state.vim.view() {
            vim::View::Normal => "NORMAL",
            vim::View::Insert => "INSERT",
            vim::View::Replace => "REPLACE",
            vim::View::Visual => "VISUAL",
            vim::View::VisualLine => "V-LINE",
            vim::View::VisualBlock => "V-BLOCK",
            vim::View::OperatorPending => "OP",
            vim::View::Command => "COMMAND",
        };
        let mut text = name.to_string();
        if let Some((reg, _)) = cx
            .try_global::<SharedVim>()
            .and_then(|s| s.0.recording.as_ref())
        {
            text.push_str(&format!(" recording @{reg}"));
        }
        let pending = state.vim.pending_text();
        if !pending.is_empty() {
            text.push(' ');
            text.push_str(&pending);
        }
        Some(text)
    }

    // an engine call with the shared state and a host on this editor
    fn with_vim<R>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut vim::Vim, &mut vim::Shared, &mut EditorHost) -> R,
    ) -> Option<R> {
        let mut state = self.vim.take()?;
        // the engine moves out of the state for the call so the host can borrow the rest
        let mut engine = std::mem::take(&mut state.vim);
        let mut shared = std::mem::take(&mut cx.default_global::<SharedVim>().0);
        let out = {
            let mut host = EditorHost {
                ed: self,
                state: &mut state,
                window,
                cx,
            };
            f(&mut engine, &mut shared, &mut host)
        };
        cx.default_global::<SharedVim>().0 = shared;
        state.vim = engine;
        self.vim = Some(state);
        Some(out)
    }

    pub(crate) fn vim_key(
        &mut self,
        key: vim::Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(outcome) = self.with_vim(window, cx, |vim, shared, host| {
            vim.key(shared, host, key)
        }) else {
            return false;
        };
        self.after_vim(outcome.timeout, window, cx);
        outcome.handled
    }

    fn vim_timeout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_vim(window, cx, |vim, shared, host| vim.timeout(shared, host));
        self.after_vim(false, window, cx);
    }

    fn after_vim(&mut self, arm_timeout: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(state) = &mut self.vim else { return };
        state.timer = None;
        if arm_timeout {
            let ms = cx
                .default_global::<SharedVim>()
                .0
                .opts
                .timeout_ms
                .max(1);
            let task = cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;
                this.update_in(cx, |this, window, cx| this.vim_timeout(window, cx))
                    .ok();
            });
            if let Some(state) = &mut self.vim {
                state.timer = Some(task);
            }
        }
        self.restart_blink(cx);
        cx.notify();
    }

    // a buffer edit: marks follow it unless the engine made it and already knows
    pub(crate) fn vim_edited(&mut self, edits: &[(Range<usize>, String)]) {
        let Some(state) = &mut self.vim else { return };
        let edits: Vec<(Range<usize>, String)> = edits
            .iter()
            .filter(|(r, t)| !(r.is_empty() && t.is_empty()))
            .cloned()
            .collect();
        if edits.is_empty() {
            return;
        }
        if state.own.front() == Some(&edits) {
            state.own.pop_front();
            return;
        }
        state.vim.text_edited(&edits);
    }

    pub(crate) fn vim_context(&self) -> Option<&'static str> {
        Some(match self.vim.as_ref()?.vim.view() {
            vim::View::Insert => "vim_insert",
            vim::View::Replace => "vim_replace",
            vim::View::Visual | vim::View::VisualLine | vim::View::VisualBlock => "vim_visual",
            vim::View::Command => "vim_command",
            _ => "vim_normal",
        })
    }

    pub(crate) fn vim_view(&self) -> Option<vim::View> {
        self.vim.as_ref().map(|s| s.vim.view())
    }

    // where the carets are drawn when they are not at the selection heads
    pub(crate) fn vim_carets(&self) -> Option<Vec<usize>> {
        self.vim.as_ref()?.vim.carets()
    }

    pub(crate) fn vim_labels(&self) -> &[(usize, String)] {
        self.vim.as_ref().map_or(&[], |s| s.labels.as_slice())
    }

    // matches of the last vim search, kept for the buffer version
    pub(crate) fn refresh_vim_search(&mut self, cx: &App) {
        let source = self.vim.as_ref().and_then(|s| s.search.clone());
        let Some(source) = source else {
            self.vim_matches = None;
            return;
        };
        let version = self.buffer.read(cx).version();
        if let Some(cache) = &self.vim_matches
            && cache.version == version
            && cache.source == source
        {
            return;
        }
        let Ok(re) = regex::Regex::new(&source) else {
            self.vim_matches = None;
            return;
        };
        let text = self.text(cx);
        self.vim_matches = Some(SearchCache {
            version,
            source,
            matches: Matches {
                ranges: find::find_all(&text, &re),
            },
        });
    }

    pub(crate) fn render_vim_cmdline(&self, theme: &Theme) -> Option<AnyElement> {
        let (text, cursor) = self.vim.as_ref()?.vim.cmdline_view()?;
        let chars: Vec<char> = text.chars().collect();
        let at = cursor.min(chars.len());
        let before: String = chars[..at].iter().collect();
        let under = chars.get(at).copied();
        let after: String = chars.iter().skip(at + 1).collect();
        let caret = div()
            .bg(theme.cursor)
            .text_color(theme.bg)
            .child(under.map_or(" ".to_string(), |c| c.to_string()));
        Some(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .w_full()
                .px_2()
                .py_1()
                .flex()
                .bg(theme.panel_bg)
                .border_t_1()
                .border_color(theme.border)
                .text_color(theme.fg)
                .child(div().whitespace_nowrap().child(before))
                .children((cursor != usize::MAX).then_some(caret))
                .child(div().whitespace_nowrap().child(after))
                .into_any_element(),
        )
    }

    fn vim_scroll(&mut self, how: Scroll, cx: &App) {
        let handle = self.scroll.0.borrow().base_handle.clone();
        let mut offset = handle.offset();
        let lh = self.line_height;
        let height = self.visible_height();
        let text = self.text(cx);
        let total = lh * self.wrap.row_count(&text) as f32;
        let max_scroll = (total - height).max(px(0.));
        match how {
            Scroll::By(n) => {
                offset.y = (offset.y - lh * n as f32).clamp(-max_scroll, px(0.));
            }
            _ => {
                let head = self.selections.primary().head;
                let (row, _) = self.wrap.offset_to_row(&text, head);
                let top = lh * row as f32;
                let y = match how {
                    Scroll::Center => top - (height - lh) / 2.,
                    Scroll::Top => top,
                    _ => top - (height - lh),
                };
                offset.y = -y.clamp(px(0.), max_scroll);
            }
        }
        handle.set_offset(offset);
    }

    fn vim_viewport(&self, cx: &App) -> (usize, usize) {
        let height = self.visible_height();
        if height <= px(0.) {
            return (0, 40);
        }
        let offset = self.scroll.0.borrow().base_handle.offset().y;
        let text = self.text(cx);
        let rows = self.wrap.row_count(&text).max(1);
        let top = ((-offset / self.line_height).max(0.).ceil() as usize).min(rows - 1);
        let count = ((height / self.line_height) as usize).max(1);
        let bottom = (top + count - 1).min(rows - 1);
        (self.wrap.row_to_line(top).0, self.wrap.row_to_line(bottom).0)
    }
}

struct EditorHost<'a, 'b> {
    ed: &'a mut Editor,
    state: &'a mut VimState,
    window: &'a mut Window,
    cx: &'a mut Context<'b, Editor>,
}

impl EditorHost<'_, '_> {
    fn own(&mut self, edits: &[(Range<usize>, String)]) {
        let filtered: Vec<_> = edits
            .iter()
            .filter(|(r, t)| !(r.is_empty() && t.is_empty()))
            .cloned()
            .collect();
        if filtered.is_empty() {
            return;
        }
        self.state.own.push_back(filtered);
        while self.state.own.len() > 32 {
            self.state.own.pop_front();
        }
    }

    fn apply(&mut self, plan: edit::Plan) -> Vec<(Range<usize>, String)> {
        let edits = plan.edits.clone();
        self.own(&edits);
        self.ed.apply_plan(plan, self.cx);
        edits
    }

    fn request(&mut self, request: VimRequest) {
        let bus = vim_bus(self.cx);
        bus.update(self.cx, |_, cx| cx.emit(request));
    }
}

fn to_selections(sels: Vec<Sel>, primary: usize) -> SelectionSet {
    SelectionSet::from_vec(
        sels.into_iter()
            .map(|s| Selection::new(s.anchor, s.head))
            .collect(),
        primary,
    )
}

impl Host for EditorHost<'_, '_> {
    fn text(&self) -> ropey::Rope {
        self.ed.buffer.read(self.cx).text().rope().clone()
    }

    fn version(&self) -> u64 {
        self.ed.buffer.read(self.cx).version()
    }

    fn selections(&self) -> (Vec<Sel>, usize) {
        let s = &self.ed.selections;
        (
            s.items()
                .iter()
                .map(|s| Sel {
                    anchor: s.anchor,
                    head: s.head,
                })
                .collect(),
            s.primary_index(),
        )
    }

    fn set_selections(&mut self, sels: Vec<Sel>, primary: usize) {
        self.ed
            .set_selections(to_selections(sels, primary), self.cx);
    }

    fn edit(&mut self, edits: Vec<(Range<usize>, String)>, after: Vec<Sel>, primary: usize) {
        let plan = edit::Plan {
            edits,
            selections: to_selections(after, primary),
            kind: crate::history::EditKind::Other,
        };
        self.apply(plan);
    }

    fn insert_text(&mut self, text: &str, pairs: bool) -> Vec<(Range<usize>, String)> {
        let doc = self.ed.text(self.cx);
        let plan = edit::insert(&doc, &self.ed.selections, text, pairs);
        let edits = self.apply(plan);
        self.ed.completion_typed(text, self.cx);
        edits
    }

    fn insert_action(&mut self, action: InsertAction) -> Vec<(Range<usize>, String)> {
        let doc: Text = self.ed.text(self.cx);
        let sels = self.ed.selections.clone();
        let plan = match action {
            InsertAction::Backspace => Some(edit::delete_back(&doc, &sels, Unit::Char)),
            InsertAction::DeleteWordBack => Some(edit::delete_back(&doc, &sels, Unit::Word)),
            InsertAction::DeleteLineBack => Some(edit::delete_back(&doc, &sels, Unit::Line)),
            InsertAction::Newline => Some(edit::newline(&doc, &sels)),
            InsertAction::Indent => {
                if self.ed.snippet_tab(false, self.cx) {
                    None
                } else {
                    Some(edit::indent(&doc, &sels, false))
                }
            }
            InsertAction::Outdent => {
                if self.ed.snippet_tab(true, self.cx) {
                    None
                } else {
                    Some(edit::indent(&doc, &sels, true))
                }
            }
        };
        plan.map(|p| self.apply(p)).unwrap_or_default()
    }

    fn begin_group(&mut self) {
        self.ed.buffer.update(self.cx, |b, _| b.begin_group());
    }

    fn end_group(&mut self) {
        self.ed.buffer.update(self.cx, |b, _| b.end_group());
    }

    fn undo(&mut self) -> bool {
        self.ed.undo(self.cx)
    }

    fn redo(&mut self) -> bool {
        self.ed.redo(self.cx)
    }

    fn clipboard(&mut self) -> Option<String> {
        self.cx.read_from_clipboard().and_then(|c| c.text())
    }

    fn set_clipboard(&mut self, text: &str) {
        self.cx
            .write_to_clipboard(ClipboardItem::new_string(text.to_string()));
    }

    fn viewport(&self) -> (usize, usize) {
        self.ed.vim_viewport(self.cx)
    }

    fn scroll(&mut self, how: Scroll) {
        self.ed.vim_scroll(how, self.cx);
        // the view moved on purpose, it must not jump back to the cursor
        self.ed.take_reveal();
        self.cx.notify();
    }

    fn move_rows(&mut self, from: usize, goal: Option<usize>, rows: isize) -> (usize, usize) {
        let text = self.ed.text(self.cx);
        self.ed.wrap.move_vertical(&text, from, goal, rows)
    }

    fn command(&mut self, cmd: HostCmd) -> bool {
        match cmd {
            HostCmd::Save => {
                self.ed.save_task(self.cx).detach();
            }
            HostCmd::SaveAll => self.request(VimRequest::SaveAll),
            HostCmd::Close { force } => self.request(VimRequest::Close { force }),
            HostCmd::QuitAll => self.request(VimRequest::QuitAll),
            HostCmd::Open(path) => {
                let path = PathBuf::from(path);
                let path = if path.is_absolute() {
                    path
                } else {
                    self.working_dir().unwrap_or_default().join(path)
                };
                self.request(VimRequest::Open(path));
            }
            HostCmd::SplitRight => self.request(VimRequest::SplitRight),
            HostCmd::SplitDown => self.request(VimRequest::SplitDown),
            HostCmd::NextTab => self.request(VimRequest::NextTab),
            HostCmd::PrevTab => self.request(VimRequest::PrevTab),
            HostCmd::FocusPane(c) => self.request(VimRequest::FocusPane(c)),
            HostCmd::Message(m) => self.request(VimRequest::Message(m)),
            HostCmd::Definition | HostCmd::Declaration => {
                self.ed.goto(NavKind::Definition, self.cx);
            }
            HostCmd::Hover => {
                let head = self.ed.selections.primary().head;
                self.ed.show_hover_at(head, self.cx);
            }
            HostCmd::NavBack => {
                self.window
                    .dispatch_action(Box::new(crate::NavigateBack), self.cx);
            }
            HostCmd::NavForward => {
                self.window
                    .dispatch_action(Box::new(crate::NavigateForward), self.cx);
            }
            HostCmd::SetWrap(on) => {
                if self.ed.soft_wrap != on {
                    self.ed.toggle_soft_wrap(self.cx);
                }
            }
            HostCmd::Format(range) => {
                if self.ed.lsp_handle(self.cx).is_none() {
                    return false;
                }
                let saved = self.ed.selections.clone();
                self.ed.selections =
                    SelectionSet::single(Selection::new(range.start, range.end));
                self.ed
                    .format_task(Duration::from_secs(10), true, self.cx)
                    .detach();
                self.ed.selections = saved;
            }
            HostCmd::Action(name) => match self.cx.build_action(&name, None) {
                Ok(action) => self.window.dispatch_action(action, self.cx),
                Err(_) => self.request(VimRequest::Message(format!("Unknown action {name}"))),
            },
            HostCmd::DismissPopups => {
                self.ed.lsp.snippet = None;
                self.ed.close_completion(self.cx);
            }
        }
        true
    }

    fn set_search(&mut self, regex: Option<String>) {
        if self.state.search != regex {
            self.state.search = regex;
            self.cx.notify();
        }
    }

    fn set_labels(&mut self, labels: Vec<(usize, String)>) {
        self.state.labels = labels;
        self.cx.notify();
    }

    fn popup_open(&self) -> bool {
        self.ed.lsp.completion.is_some()
    }

    fn working_dir(&self) -> Option<PathBuf> {
        self.ed
            .buffer
            .read(self.cx)
            .path()
            .and_then(|p| p.parent().map(PathBuf::from))
            .or_else(|| std::env::current_dir().ok())
    }

    fn file_name(&self) -> Option<String> {
        self.ed
            .buffer
            .read(self.cx)
            .path()
            .map(|p| p.display().to_string())
    }
}
