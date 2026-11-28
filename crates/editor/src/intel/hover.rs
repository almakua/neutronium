use std::{ops::Range, time::Duration};

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseMoveEvent, ParentElement, Pixels,
    Point, StatefulInteractiveElement, Styled, div, px,
};
use lsp::{
    position::to_position,
    types::{
        HoverContents, HoverParams, MarkedString, TextDocumentIdentifier,
        TextDocumentPositionParams, request::HoverRequest,
    },
};
use theme::Theme;

use super::{diagnostics::Severity, markdown, store::timed};
use crate::{Editor, Text, motion};

pub(crate) struct HoverState {
    // where the popup hangs
    offset: usize,
    // the symbol it is about
    range: Range<usize>,
    diags: Vec<(Severity, String)>,
    blocks: Vec<markdown::Block>,
}

// the text of a hover answer as markdown
pub(crate) fn hover_markdown(contents: &HoverContents) -> String {
    let marked = |m: &MarkedString| match m {
        MarkedString::String(s) => s.clone(),
        MarkedString::LanguageString(l) => format!("```{}\n{}\n```", l.language, l.value),
    };
    match contents {
        HoverContents::Scalar(m) => marked(m),
        HoverContents::Array(list) => list.iter().map(marked).collect::<Vec<_>>().join("\n\n"),
        HoverContents::Markup(m) => match m.kind {
            lsp::types::MarkupKind::Markdown => m.value.clone(),
            // plain text keeps its line structure
            lsp::types::MarkupKind::PlainText => m.value.replace('\n', "\n\n"),
        },
    }
}

impl Editor {
    pub(crate) fn close_hover(&mut self, cx: &mut Context<Self>) {
        self.lsp.hover_task = None;
        self.lsp.hover_target = None;
        if self.lsp.hover.take().is_some() {
            cx.notify();
        }
    }

    // char offset under the pointer, only when it is over text
    fn text_offset_at(&self, position: Point<Pixels>, text: &Text) -> Option<usize> {
        let bounds = self.bounds.get();
        if !bounds.contains(&position) {
            return None;
        }
        let x = position.x - bounds.origin.x - self.gutter_w + self.scroll_x;
        if x < px(0.) {
            return None;
        }
        let at = self.offset_at(position, text);
        let (line, _) = text.point(at);
        // past the end of the line is not over a symbol
        let col = (x / self.char_w) as usize;
        (col < text.line_len(line) + 1 && at < text.line_end(line)).then_some(at)
    }

    pub(crate) fn mouse_hover(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.drag.is_some() || self.mini.is_some() {
            return;
        }
        let text = self.text(cx);
        let target = self.text_offset_at(event.position, &text);
        // cmd held: underline the symbol as a link
        let link = if event.modifiers.platform && self.lsp_handle(cx).is_some() {
            target.and_then(|at| {
                let word = motion::word_range_at(&text, at);
                (!word.is_empty() && motion::word_at(&text, at).is_some()).then_some(word)
            })
        } else {
            None
        };
        if link != self.lsp.link {
            self.lsp.link = link;
            cx.notify();
        }
        let Some(at) = target else {
            self.close_hover(cx);
            return;
        };
        let word = motion::word_range_at(&text, at);
        if let Some(hover) = &self.lsp.hover
            && (hover.range.contains(&at) || hover.offset == at)
        {
            return;
        }
        if self.lsp.hover_target.is_some_and(|t| word.contains(&t)) {
            return;
        }
        self.close_hover(cx);
        if motion::word_at(&text, at).is_none()
            && self.lsp_diags(cx).iter().all(|d| !d.range.contains(&at))
        {
            return;
        }
        self.lsp.hover_target = Some(at);
        self.lsp.hover_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(600))
                .await;
            this.update(cx, |this, cx| this.show_hover_at(at, cx)).ok();
        }));
    }

    // hover and diagnostics at an offset, shown when there is anything to say
    pub(crate) fn show_hover_at(&mut self, offset: usize, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let diags: Vec<(Severity, String)> = self
            .lsp_diags(cx)
            .iter()
            .filter(|d| d.range.contains(&offset) || (d.range.start == offset))
            .map(|d| (d.severity, d.text()))
            .collect();
        let word = motion::word_range_at(&text, offset);
        let Some(handle) = self
            .lsp_handle(cx)
            .filter(|h| h.caps.hover_provider.is_some())
        else {
            self.set_hover(offset, word, diags, String::new(), cx);
            return;
        };
        let params = HoverParams {
            text_document_position_params: TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(lsp::uri::from_path(&handle.path)),
                to_position(text.rope(), offset, handle.enc),
            ),
            work_done_progress_params: Default::default(),
        };
        let client = handle.client.clone();
        let pending = client.request::<HoverRequest>(params);
        self.lsp.hover_task = Some(cx.spawn(async move |this, cx| {
            let result = timed(cx, &client, pending, Duration::from_secs(4)).await;
            this.update(cx, |this, cx| {
                let markdown = match result {
                    Some(Ok(Some(hover))) => hover_markdown(&hover.contents),
                    _ => String::new(),
                };
                this.set_hover(offset, word, diags, markdown, cx);
            })
            .ok();
        }));
    }

    fn set_hover(
        &mut self,
        offset: usize,
        range: Range<usize>,
        diags: Vec<(Severity, String)>,
        markdown_text: String,
        cx: &mut Context<Self>,
    ) {
        let blocks = markdown::parse(markdown_text.trim());
        if blocks.is_empty() && diags.is_empty() {
            self.close_hover(cx);
            return;
        }
        self.lsp.hover = Some(HoverState {
            offset,
            range,
            diags,
            blocks,
        });
        cx.notify();
    }

    pub(crate) fn render_hover(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let hover = self.lsp.hover.as_ref()?;
        let text = self.text(cx);
        let origin = self.offset_point(hover.range.start.min(text.len()), &text);
        let ext = self
            .lsp_handle(cx)
            .map(|h| match h.lang.key {
                "rust" => "rs",
                "python" => "py",
                "typescript" => "ts",
                "go" => "go",
                "bash" => "sh",
                _ => "md",
            })
            .unwrap_or("rs");
        let mut body = div().flex().flex_col().gap(px(6.));
        for (severity, message) in &hover.diags {
            body = body.child(
                div()
                    .flex()
                    .gap(px(6.))
                    .text_size(px(13.))
                    .font_family(".SystemUIFont")
                    .child(
                        div()
                            .flex_none()
                            .text_color(severity.color(theme))
                            .child(severity.glyph()),
                    )
                    .child(div().flex_1().min_w_0().child(message.clone())),
            );
        }
        if !hover.diags.is_empty() && !hover.blocks.is_empty() {
            body = body.child(div().h(px(1.)).w_full().bg(theme.popover_border));
        }
        if !hover.blocks.is_empty() {
            body = body.child(markdown::render(
                &hover.blocks,
                theme,
                self.font_family.clone(),
                ext,
            ));
        }
        let max_h = px(300.);
        let above = origin.y > max_h + px(20.) || origin.y > self.bounds.get().size.height / 2.;
        let left = origin
            .x
            .min((self.bounds.get().size.width - px(580.)).max(px(0.)));
        let popup = div()
            .id("lsp-hover")
            .occlude()
            .absolute()
            .left(left)
            .w(px(560.))
            .max_h(max_h)
            .overflow_y_scroll()
            .p(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme.popover_border)
            .bg(theme.popover_bg)
            .shadow_md()
            .text_color(theme.fg)
            .child(body);
        // above: anchor the bottom edge to the line, below: its top edge under the line
        Some(if above {
            popup
                .bottom(self.bounds.get().size.height - origin.y + px(2.))
                .into_any_element()
        } else {
            popup
                .top(origin.y + self.line_height + px(2.))
                .into_any_element()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp::types::{LanguageString, MarkupContent, MarkupKind};

    #[test]
    fn contents_become_markdown() {
        let m = HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value: "# x".into(),
        });
        assert_eq!(hover_markdown(&m), "# x");
        let arr = HoverContents::Array(vec![
            MarkedString::LanguageString(LanguageString {
                language: "rust".into(),
                value: "fn a()".into(),
            }),
            MarkedString::String("doc".into()),
        ]);
        assert_eq!(hover_markdown(&arr), "```rust\nfn a()\n```\n\ndoc");
        let plain = HoverContents::Markup(MarkupContent {
            kind: MarkupKind::PlainText,
            value: "a\nb".into(),
        });
        assert_eq!(hover_markdown(&plain), "a\n\nb");
    }
}
