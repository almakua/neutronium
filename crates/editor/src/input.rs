use std::ops::Range;

use gpui::{
    App, Bounds, Context, ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, InteractiveElement, IntoElement, KeyBinding, ParentElement, Pixels, Render,
    SharedString, Styled, UTF16Selection, Window, actions, canvas, div, prelude::*, px,
};
use theme::{Config, Theme};

actions!(
    line_input,
    [
        InputLeft,
        InputRight,
        InputSelectLeft,
        InputSelectRight,
        InputHome,
        InputEnd,
        InputBackspace,
        InputDelete,
        InputSelectAll,
        InputCopy,
        InputCut,
        InputPaste
    ]
);

pub fn init(cx: &mut App) {
    let ctx = Some("LineInput");
    cx.bind_keys([
        KeyBinding::new("left", InputLeft, ctx),
        KeyBinding::new("right", InputRight, ctx),
        KeyBinding::new("shift-left", InputSelectLeft, ctx),
        KeyBinding::new("shift-right", InputSelectRight, ctx),
        KeyBinding::new("home", InputHome, ctx),
        KeyBinding::new("cmd-left", InputHome, ctx),
        KeyBinding::new("end", InputEnd, ctx),
        KeyBinding::new("cmd-right", InputEnd, ctx),
        KeyBinding::new("backspace", InputBackspace, ctx),
        KeyBinding::new("delete", InputDelete, ctx),
        KeyBinding::new("cmd-a", InputSelectAll, ctx),
        KeyBinding::new("cmd-c", InputCopy, ctx),
        KeyBinding::new("cmd-x", InputCut, ctx),
        KeyBinding::new("cmd-v", InputPaste, ctx),
    ]);
}

// single line text with a cursor and an optional selection, offsets in chars
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct LineState {
    chars: Vec<char>,
    cursor: usize,
    anchor: usize,
}

impl LineState {
    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn set_text(&mut self, text: &str) {
        self.chars = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        self.cursor = self.chars.len();
        self.anchor = self.cursor;
    }

    pub fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    pub fn selected_text(&self) -> String {
        self.chars[self.selection()].iter().collect()
    }

    pub fn replace(&mut self, range: Range<usize>, text: &str) {
        let range = range.start.min(self.chars.len())..range.end.min(self.chars.len());
        let new: Vec<char> = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        let at = range.start + new.len();
        self.chars.splice(range, new);
        self.cursor = at;
        self.anchor = at;
    }

    pub fn insert(&mut self, text: &str) {
        self.replace(self.selection(), text);
    }

    pub fn move_to(&mut self, offset: usize, extend: bool) {
        self.cursor = offset.min(self.chars.len());
        if !extend {
            self.anchor = self.cursor;
        }
    }

    pub fn left(&mut self, extend: bool) {
        let sel = self.selection();
        let to = if !extend && !sel.is_empty() {
            sel.start
        } else {
            self.cursor.saturating_sub(1)
        };
        self.move_to(to, extend);
    }

    pub fn right(&mut self, extend: bool) {
        let sel = self.selection();
        let to = if !extend && !sel.is_empty() {
            sel.end
        } else {
            self.cursor + 1
        };
        self.move_to(to, extend);
    }

    pub fn backspace(&mut self) {
        let sel = self.selection();
        if sel.is_empty() && self.cursor > 0 {
            self.replace(self.cursor - 1..self.cursor, "");
        } else {
            self.replace(sel, "");
        }
    }

    pub fn delete(&mut self) {
        let sel = self.selection();
        if sel.is_empty() && self.cursor < self.chars.len() {
            self.replace(self.cursor..self.cursor + 1, "");
        } else {
            self.replace(sel, "");
        }
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.chars.len();
    }

    fn len(&self) -> usize {
        self.chars.len()
    }

    fn to_utf16(&self, offset: usize) -> usize {
        self.chars[..offset.min(self.len())]
            .iter()
            .map(|c| c.len_utf16())
            .sum()
    }

    fn utf16_to_char(&self, units: usize) -> usize {
        let mut sum = 0;
        for (i, c) in self.chars.iter().enumerate() {
            if sum >= units {
                return i;
            }
            sum += c.len_utf16();
        }
        self.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineInputEvent {
    Changed,
}

impl EventEmitter<LineInputEvent> for LineInput {}

// minimal single line text field used by the find bar
pub struct LineInput {
    focus_handle: FocusHandle,
    state: LineState,
    context: &'static str,
    placeholder: SharedString,
    width: Pixels,
}

impl LineInput {
    pub fn new(context: &'static str, placeholder: &str, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            state: LineState::default(),
            context,
            placeholder: placeholder.to_string().into(),
            width: px(220.),
        }
    }

    pub fn set_width(&mut self, width: Pixels) {
        self.width = width;
    }

    pub fn text(&self) -> String {
        self.state.text()
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.state.set_text(text);
        cx.emit(LineInputEvent::Changed);
        cx.notify();
    }

    // selects a char range, like the stem of a file name
    pub fn select(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.state.move_to(range.start, false);
        self.state.move_to(range.end, true);
        cx.notify();
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.state.select_all();
        cx.notify();
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        cx.emit(LineInputEvent::Changed);
        cx.notify();
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.state.insert(&text);
            self.edited(cx);
        }
    }

    fn copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        let selected = self.state.selected_text();
        if selected.is_empty() {
            return;
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(selected));
        if cut {
            self.state.insert("");
            self.edited(cx);
        }
    }
}

impl Focusable for LineInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for LineInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let config = cx.try_global::<Config>().cloned().unwrap_or_default();
        let size = px(config.font_size);
        let font_id = window
            .text_system()
            .resolve_font(&theme::fonts::with_symbols(config.font_family.clone()));
        let char_w = window
            .text_system()
            .ch_advance(font_id, size)
            .unwrap_or(px(8.));
        let focused = self.focus_handle.is_focused(window);
        let width = self.width;
        let caret_x = char_w * self.state.cursor as f32;
        // keep the caret inside the box by shifting the text left
        let shift = (caret_x - (width - px(24.))).max(px(0.));
        let sel = self.state.selection();
        let entity = cx.entity();
        let handle = self.focus_handle.clone();
        let empty = self.state.len() == 0;

        div()
            .key_context(self.context)
            .track_focus(&self.focus_handle)
            .relative()
            .flex_none()
            .w(width)
            .h(px(24.))
            .px_2()
            .overflow_hidden()
            .rounded(px(4.))
            .bg(theme.crust)
            .border_1()
            .border_color(if focused {
                theme.accent
            } else {
                theme.surface0
            })
            .font_family(config.font_family.clone())
            .text_size(size)
            .text_color(theme.fg)
            .whitespace_nowrap()
            .on_action(cx.listener(|this, _: &InputLeft, _, cx| {
                this.state.left(false);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &InputRight, _, cx| {
                this.state.right(false);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &InputSelectLeft, _, cx| {
                this.state.left(true);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &InputSelectRight, _, cx| {
                this.state.right(true);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &InputHome, _, cx| {
                this.state.move_to(0, false);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &InputEnd, _, cx| {
                this.state.move_to(usize::MAX, false);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &InputBackspace, _, cx| {
                this.state.backspace();
                this.edited(cx);
            }))
            .on_action(cx.listener(|this, _: &InputDelete, _, cx| {
                this.state.delete();
                this.edited(cx);
            }))
            .on_action(cx.listener(|this, _: &InputSelectAll, _, cx| {
                this.state.select_all();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &InputCopy, _, cx| this.copy(false, cx)))
            .on_action(cx.listener(|this, _: &InputCut, _, cx| this.copy(true, cx)))
            .on_action(cx.listener(|this, _: &InputPaste, _, cx| this.paste(cx)))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, _| window.focus(&this.focus_handle)),
            )
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |bounds, _, window, cx| {
                        window.handle_input(&handle, ElementInputHandler::new(bounds, entity), cx)
                    },
                )
                .absolute()
                .size_full(),
            )
            .when(empty, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(8.))
                        .text_color(theme.muted_fg)
                        .child(self.placeholder.clone()),
                )
            })
            .when(!sel.is_empty() && focused, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(2.))
                        .bottom(px(2.))
                        .left(px(8.) + char_w * sel.start as f32 - shift)
                        .w(char_w * sel.len() as f32)
                        .rounded(px(2.))
                        .bg(theme.selection),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(px(8.) - shift)
                    .child(self.state.text()),
            )
            .when(focused, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(4.))
                        .bottom(px(4.))
                        .left(px(8.) + caret_x - shift)
                        .w(px(1.5))
                        .bg(theme.cursor),
                )
            })
    }
}

impl EntityInputHandler for LineInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let start = self.state.utf16_to_char(range.start);
        let end = self.state.utf16_to_char(range.end).max(start);
        *adjusted = Some(self.state.to_utf16(start)..self.state.to_utf16(end));
        Some(self.state.chars[start..end].iter().collect())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let sel = self.state.selection();
        Some(UTF16Selection {
            range: self.state.to_utf16(sel.start)..self.state.to_utf16(sel.end),
            reversed: self.state.cursor < self.state.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range
            .map(|r| self.state.utf16_to_char(r.start)..self.state.utf16_to_char(r.end))
            .unwrap_or_else(|| self.state.selection());
        self.state.replace(range, text);
        self.edited(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_text_in_range(range, new_text, window, cx);
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        None
    }

    fn character_index_for_point(
        &mut self,
        _: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_and_deleting() {
        let mut s = LineState::default();
        s.insert("héllo");
        s.backspace();
        assert_eq!(s.text(), "héll");
        s.move_to(0, false);
        s.delete();
        assert_eq!(s.text(), "éll");
    }

    #[test]
    fn selection_replaced_by_typing() {
        let mut s = LineState::default();
        s.insert("abc");
        s.select_all();
        s.insert("x");
        assert_eq!(s.text(), "x");
        assert_eq!(s.selection(), 1..1);
    }

    #[test]
    fn arrows_collapse_selection() {
        let mut s = LineState::default();
        s.insert("abcd");
        s.left(true);
        s.left(true);
        assert_eq!(s.selected_text(), "cd");
        s.left(false);
        assert_eq!(s.selection(), 2..2);
    }

    #[test]
    fn newlines_are_dropped() {
        let mut s = LineState::default();
        s.insert("a\nb");
        assert_eq!(s.text(), "ab");
    }

    #[test]
    fn utf16_roundtrip() {
        let mut s = LineState::default();
        s.insert("a😀b");
        assert_eq!(s.to_utf16(2), 3);
        assert_eq!(s.utf16_to_char(3), 2);
    }
}
