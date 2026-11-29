use editor::{CloseFind, LineInput, LineInputEvent};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    HighlightStyle, InteractiveElement, IntoElement, KeyBinding, MouseButton, ParentElement,
    Render, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, StyledText,
    Subscription, UniformListScrollHandle, Window, actions, div, prelude::*, px, svg, uniform_list,
};
use theme::Theme;

actions!(modal, [SelectNext, SelectPrev, Confirm, ConfirmSecondary]);

pub fn init(cx: &mut App) {
    let ctx = Some("ModalInput");
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, ctx),
        KeyBinding::new("ctrl-n", SelectNext, ctx),
        KeyBinding::new("up", SelectPrev, ctx),
        KeyBinding::new("ctrl-p", SelectPrev, ctx),
        KeyBinding::new("enter", Confirm, ctx),
        KeyBinding::new("cmd-enter", ConfirmSecondary, ctx),
    ]);
}

pub const ROW_HEIGHT: f32 = 28.;
const VISIBLE_ROWS: usize = 10;
const WIDTH: f32 = 620.;

// one line of the result list
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModalRow {
    pub label: SharedString,
    // char indices of the label to highlight
    pub label_hits: Vec<usize>,
    pub detail: Option<SharedString>,
    pub detail_hits: Vec<usize>,
    // svg path and rgb color
    pub icon: Option<(&'static str, u32)>,
    // right aligned text, like a key binding
    pub hint: Option<SharedString>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModalEvent {
    // the text of the input
    Changed(String),
    Accept { index: usize, secondary: bool },
    // the small chip next to the input was clicked
    Chip,
    // the selection moved with the keyboard
    Selected(usize),
    Dismiss,
}

impl EventEmitter<ModalEvent> for Modal {}

// a floating panel with an input and a list of rows, shared by the pickers
pub struct Modal {
    input: Entity<LineInput>,
    rows: Vec<ModalRow>,
    selected: usize,
    scroll: UniformListScrollHandle,
    empty: SharedString,
    status: Option<SharedString>,
    chip: Option<(SharedString, bool)>,
    _subscription: Subscription,
}

impl Modal {
    pub fn new(placeholder: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            let mut input = LineInput::new("LineInput ModalInput", placeholder, cx);
            input.set_width(px(WIDTH - 24.));
            input
        });
        let subscription = cx.subscribe(&input, |_, input, _: &LineInputEvent, cx| {
            let text = input.read(cx).text();
            cx.emit(ModalEvent::Changed(text));
        });
        window.focus(&input.read(cx).focus_handle(cx));
        Self {
            input,
            rows: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            empty: "No results".into(),
            status: None,
            chip: None,
            _subscription: subscription,
        }
    }

    pub fn query(&self, cx: &App) -> String {
        self.input.read(cx).text()
    }

    pub fn set_query(&mut self, text: &str, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.set_text(text, cx));
    }

    // new rows reset the selection to the first one
    pub fn set_rows(&mut self, rows: Vec<ModalRow>, cx: &mut Context<Self>) {
        self.rows = rows;
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn set_empty_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.empty = text.to_string().into();
        cx.notify();
    }

    pub fn set_status(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        self.status = text.map(Into::into);
        cx.notify();
    }

    pub fn set_chip(&mut self, chip: Option<(&str, bool)>, cx: &mut Context<Self>) {
        self.chip = chip.map(|(label, on)| (label.to_string().into(), on));
        cx.notify();
    }

    pub(crate) fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() - 1;
        self.selected = if forward {
            (self.selected + 1).min(last)
        } else {
            self.selected.saturating_sub(1)
        };
        crate::ui::reveal_row(&self.scroll, self.selected, ROW_HEIGHT);
        cx.emit(ModalEvent::Selected(self.selected));
        cx.notify();
    }

    // moves the selection without telling anyone
    pub fn set_selected(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = index.min(self.rows.len().saturating_sub(1));
        crate::ui::reveal_row(&self.scroll, self.selected, ROW_HEIGHT);
        cx.notify();
    }

    fn accept(&mut self, secondary: bool, cx: &mut Context<Self>) {
        if self.selected < self.rows.len() {
            cx.emit(ModalEvent::Accept {
                index: self.selected,
                secondary,
            });
        }
    }
}

impl Focusable for Modal {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

// byte ranges of the chars at `hits`, neighbours merged
pub(crate) fn hit_ranges(text: &str, hits: &[usize]) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    for (ix, (byte, c)) in text.char_indices().enumerate() {
        if hits.binary_search(&ix).is_err() {
            continue;
        }
        let end = byte + c.len_utf8();
        match out.last_mut() {
            Some(last) if last.end == byte => last.end = end,
            _ => out.push(byte..end),
        }
    }
    out
}

fn highlighted(text: &str, hits: &[usize], theme: &Theme) -> StyledText {
    let style = HighlightStyle {
        color: Some(theme.accent),
        font_weight: Some(FontWeight::BOLD),
        ..Default::default()
    };
    let runs = hit_ranges(text, hits)
        .into_iter()
        .map(|r| (r, style))
        .collect::<Vec<_>>();
    StyledText::new(text.to_string()).with_highlights(runs)
}

fn render_row(
    ix: usize,
    row: &ModalRow,
    selected: bool,
    theme: &Theme,
    cx: &mut Context<Modal>,
) -> AnyElement {
    let mut hits = row.label_hits.clone();
    hits.sort_unstable();
    let mut detail_hits = row.detail_hits.clone();
    detail_hits.sort_unstable();
    div()
        .id(("modal-row", ix))
        .h(px(ROW_HEIGHT))
        .mx_1()
        .px_2()
        .flex()
        .items_center()
        .gap_2()
        .rounded(px(4.))
        .cursor_pointer()
        .text_sm()
        .when(selected, |d| d.bg(theme.selection))
        .when(!selected, |d| d.hover(|s| s.bg(theme.hover)))
        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            this.selected = ix;
            this.accept(event.modifiers().platform, cx);
        }))
        .children(row.icon.map(|(path, color)| {
            svg()
                .path(path)
                .size(px(14.))
                .flex_none()
                .text_color(gpui::rgb(color))
        }))
        .child(
            div()
                .flex_none()
                .max_w(px(280.))
                .truncate()
                .text_color(theme.fg)
                .child(highlighted(&row.label, &hits, theme)),
        )
        .children(row.detail.as_ref().map(|detail| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(theme.muted_fg)
                .child(highlighted(detail, &detail_hits, theme))
        }))
        .when(row.detail.is_none(), |d| d.child(div().flex_1()))
        .children(row.hint.as_ref().map(|hint| {
            div()
                .flex_none()
                .text_xs()
                .text_color(theme.muted_fg)
                .child(hint.clone())
        }))
        .into_any_element()
}

impl Render for Modal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let count = self.rows.len();
        let list = cx.processor(
            move |this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                let theme = cx.global::<Theme>().clone();
                range
                    .map(|ix| {
                        let row = this.rows[ix].clone();
                        render_row(ix, &row, ix == this.selected, &theme, cx)
                    })
                    .collect::<Vec<_>>()
            },
        );
        let height = px(ROW_HEIGHT) * count.min(VISIBLE_ROWS) as f32;
        let chip = self.chip.clone().map(|(label, on)| {
            div()
                .id("modal-chip")
                .flex_none()
                .px_2()
                .py_0p5()
                .rounded(px(4.))
                .border_1()
                .border_color(if on { theme.accent } else { theme.surface0 })
                .text_xs()
                .text_color(if on { theme.accent } else { theme.muted_fg })
                .cursor_pointer()
                .hover(|s| s.bg(theme.hover))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(ModalEvent::Chip)))
                .child(label)
        });
        let panel = div()
            .id("modal")
            .key_context("Modal")
            .w(px(WIDTH))
            .flex()
            .flex_col()
            .rounded(px(theme::metrics::MODAL_RADIUS))
            .bg(theme.mantle)
            .border_1()
            .border_color(theme.surface0)
            .shadow_lg()
            .overflow_hidden()
            .text_color(theme.fg)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.accept(false, cx)))
            .on_action(cx.listener(|this, _: &ConfirmSecondary, _, cx| this.accept(true, cx)))
            .on_action(cx.listener(|_, _: &CloseFind, _, cx| cx.emit(ModalEvent::Dismiss)))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .child(self.input.clone())
                    .children(chip),
            )
            .child(if count == 0 {
                div()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(theme.surface0)
                    .text_sm()
                    .text_color(theme.muted_fg)
                    .child(self.empty.clone())
                    .into_any_element()
            } else {
                div()
                    .border_t_1()
                    .border_color(theme.surface0)
                    .py_1()
                    .child(
                        uniform_list("modal-rows", count, list)
                            .h(height)
                            .track_scroll(self.scroll.clone()),
                    )
                    .into_any_element()
            })
            .children(self.status.clone().map(|status| {
                div()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(theme.surface0)
                    .text_xs()
                    .text_color(theme.muted_fg)
                    .child(status)
            }));
        // the backdrop closes the modal when clicked, the panel keeps clicks to itself
        div()
            .id("modal-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(72.))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(ModalEvent::Dismiss)),
            )
            .child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_become_merged_byte_ranges() {
        assert_eq!(hit_ranges("abcdef", &[0, 1, 4]), vec![0..2, 4..5]);
        // multibyte chars are addressed by char index
        assert_eq!(hit_ranges("éa-b", &[0, 3]), vec![0..2, 4..5]);
        assert!(hit_ranges("abc", &[]).is_empty());
    }
}

#[cfg(test)]
mod view_tests {
    use super::*;
    use crate::testing::{init, settle};
    use gpui::TestAppContext;
    use std::{cell::RefCell, rc::Rc};

    fn rows(labels: &[&str]) -> Vec<ModalRow> {
        labels
            .iter()
            .map(|l| ModalRow {
                label: l.to_string().into(),
                ..Default::default()
            })
            .collect()
    }

    #[gpui::test]
    async fn keys_move_accept_and_dismiss(cx: &mut TestAppContext) {
        init(cx);
        let (modal, vcx) = cx.add_window_view(|window, cx| Modal::new("find", window, cx));
        let events = Rc::new(RefCell::new(Vec::new()));
        let log = events.clone();
        vcx.update(|_, cx| {
            cx.subscribe(&modal, move |_, event: &ModalEvent, _| {
                log.borrow_mut().push(event.clone())
            })
            .detach();
        });
        modal.update(vcx, |m, cx| m.set_rows(rows(&["one", "two", "three"]), cx));
        settle(vcx);
        vcx.simulate_keystrokes("down down up");
        assert_eq!(modal.read_with(vcx, |m, _| m.selected()), 1);
        vcx.simulate_keystrokes("ctrl-n ctrl-n ctrl-p");
        // clamped at the last row, then one back
        assert_eq!(modal.read_with(vcx, |m, _| m.selected()), 1);
        vcx.simulate_keystrokes("enter cmd-enter");
        vcx.simulate_keystrokes("a b escape");
        let seen = events.borrow().clone();
        assert!(seen.contains(&ModalEvent::Accept {
            index: 1,
            secondary: false
        }));
        assert!(seen.contains(&ModalEvent::Accept {
            index: 1,
            secondary: true
        }));
        assert!(seen.contains(&ModalEvent::Changed("ab".into())));
        assert_eq!(seen.last(), Some(&ModalEvent::Dismiss));
    }

    #[gpui::test]
    async fn new_rows_reset_the_selection(cx: &mut TestAppContext) {
        init(cx);
        let (modal, vcx) = cx.add_window_view(|window, cx| Modal::new("find", window, cx));
        modal.update(vcx, |m, cx| m.set_rows(rows(&["a", "b"]), cx));
        vcx.simulate_keystrokes("down");
        assert_eq!(modal.read_with(vcx, |m, _| m.selected()), 1);
        modal.update(vcx, |m, cx| m.set_rows(rows(&["c"]), cx));
        assert_eq!(
            modal.read_with(vcx, |m, _| (m.selected(), m.row_count())),
            (0, 1)
        );
    }
}
