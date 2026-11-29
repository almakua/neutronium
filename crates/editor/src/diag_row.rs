use gpui::{AnyElement, Context, IntoElement, ParentElement, Pixels, Styled, div, prelude::*, px};
use theme::{Theme, mix, with_alpha};

use crate::{
    Editor, Text,
    intel::{Diag, TEST_SOURCE, segments},
    render::CODE_PAD,
};

// rows a diagnostic card takes between two lines of text
pub(crate) const CARD_ROWS: u32 = 3;

impl Editor {
    // the failed tests of this buffer by line, they get a card under the line
    pub(crate) fn test_cards(&self, text: &Text, cx: &Context<Self>) -> Vec<(usize, Diag)> {
        if self.mini.is_some() {
            return Vec::new();
        }
        let mut out: Vec<(usize, Diag)> = self
            .lsp_diags(cx)
            .into_iter()
            .filter(|d| d.source.as_deref() == Some(TEST_SOURCE))
            .map(|d| (text.point(d.range.start.min(text.len())).0, d))
            .collect();
        // one card per line
        out.dedup_by_key(|(line, _)| *line);
        out
    }

    // the part `inside` of the card of `diag`, every row draws the whole card shifted up
    pub(crate) fn render_card_row(
        &self,
        diag: &Diag,
        inside: usize,
        theme: &Theme,
        gutter: Pixels,
    ) -> AnyElement {
        let lh = self.line_height;
        let red = theme.diag_error;
        let soft = mix(theme.subtle_fg, theme.fg, 0.35);
        let name = diag.code.clone().unwrap_or_default();
        let detail = segments(&diag.message).into_iter().map(|s| {
            div()
                .when(s.value, |d| d.text_color(theme.syntax.string))
                .child(s.text)
        });
        let card = div()
            .absolute()
            .top(-lh * inside as f32)
            .left(gutter)
            .right_0()
            .h(lh * CARD_ROWS as f32)
            .bg(with_alpha(red, 0.08))
            .flex()
            .flex_col()
            .justify_center()
            .pl(px(CODE_PAD))
            .pr(px(16.))
            .text_size(px(12.))
            .line_height(px(18.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(14.))
                            .rounded_full()
                            .bg(red)
                            .text_color(theme.crust)
                            .text_size(px(10.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child("!"),
                    )
                    .child(div().text_color(red).child("test failed"))
                    .child(div().min_w_0().truncate().text_color(soft).child(name)),
            )
            .child(
                div()
                    .pl(px(24.))
                    .flex()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_color(soft)
                    .children(detail),
            );
        div()
            .h(lh)
            .w_full()
            .relative()
            .overflow_hidden()
            .child(card)
            .into_any_element()
    }
}
