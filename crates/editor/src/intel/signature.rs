use std::{ops::Range, time::Duration};

use gpui::{
    AnyElement, Context, FontWeight, HighlightStyle, InteractiveElement, IntoElement,
    ParentElement, Styled, StyledText, div, px,
};
use lsp::{
    position::to_position,
    types::{
        Documentation, ParameterLabel, SignatureHelp, SignatureHelpContext, SignatureHelpParams,
        SignatureHelpTriggerKind, SignatureInformation, TextDocumentIdentifier,
        TextDocumentPositionParams, request::SignatureHelpRequest,
    },
};
use theme::Theme;

use super::{
    markdown,
    store::{ServerHandle, timed},
};
use crate::Editor;

pub(crate) struct SignatureState {
    sigs: Vec<SignatureInformation>,
    active: usize,
    param: Option<u32>,
}

// byte range of the active parameter inside the signature label
pub(crate) fn param_range(sig: &SignatureInformation, param: Option<u32>) -> Option<Range<usize>> {
    let info = sig.parameters.as_ref()?.get(param? as usize)?;
    match &info.label {
        ParameterLabel::Simple(name) => {
            let start = sig.label.find(name.as_str())?;
            Some(start..start + name.len())
        }
        ParameterLabel::LabelOffsets([a, b]) => {
            // utf-16 offsets into the label
            let byte = |units: u32| {
                let mut u = 0u32;
                for (i, c) in sig.label.char_indices() {
                    if u >= units {
                        return i;
                    }
                    u += c.len_utf16() as u32;
                }
                sig.label.len()
            };
            Some(byte(*a)..byte(*b))
        }
    }
}

impl Editor {
    pub(crate) fn close_signature(&mut self, cx: &mut Context<Self>) {
        self.lsp.signature_task = None;
        if self.lsp.signature.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn signature_typed(
        &mut self,
        ch: char,
        handle: &ServerHandle,
        cx: &mut Context<Self>,
    ) {
        let Some(provider) = &handle.caps.signature_help_provider else {
            return;
        };
        if ch == ')' {
            self.close_signature(cx);
            return;
        }
        let in_list = |list: &Option<Vec<String>>| {
            list.as_ref()
                .is_some_and(|l| l.iter().any(|s| s.starts_with(ch)))
        };
        if in_list(&provider.trigger_characters) || in_list(&provider.retrigger_characters) {
            self.request_signature(true, Some(ch), cx);
        } else if self.lsp.signature.is_some() {
            self.request_signature(false, None, cx);
        }
    }

    pub(crate) fn request_signature(
        &mut self,
        triggered: bool,
        ch: Option<char>,
        cx: &mut Context<Self>,
    ) {
        let Some(handle) = self.lsp_handle(cx) else {
            return;
        };
        if handle.caps.signature_help_provider.is_none() {
            return;
        }
        let text = self.text(cx);
        let head = self.selections.primary().head;
        let retrigger = self.lsp.signature.is_some();
        let params = SignatureHelpParams {
            context: Some(SignatureHelpContext {
                trigger_kind: if triggered {
                    SignatureHelpTriggerKind::TRIGGER_CHARACTER
                } else {
                    SignatureHelpTriggerKind::CONTENT_CHANGE
                },
                trigger_character: ch.map(|c| c.to_string()),
                is_retrigger: retrigger,
                active_signature_help: None,
            }),
            text_document_position_params: TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(lsp::uri::from_path(&handle.path)),
                to_position(text.rope(), head, handle.enc),
            ),
            work_done_progress_params: Default::default(),
        };
        let client = handle.client.clone();
        let pending = client.request::<SignatureHelpRequest>(params);
        self.lsp.signature_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(20))
                .await;
            let result = timed(cx, &client, pending, Duration::from_secs(3)).await;
            this.update(cx, |this, cx| match result {
                Some(Ok(Some(help))) if !help.signatures.is_empty() => this.set_signature(help, cx),
                _ => this.close_signature(cx),
            })
            .ok();
        }));
    }

    fn set_signature(&mut self, help: SignatureHelp, cx: &mut Context<Self>) {
        let keep = self.lsp.signature.as_ref().map(|s| s.active);
        let active = help
            .active_signature
            .map(|a| a as usize)
            .or(keep)
            .unwrap_or(0)
            .min(help.signatures.len() - 1);
        self.lsp.signature = Some(SignatureState {
            sigs: help.signatures,
            active,
            param: help.active_parameter,
        });
        cx.notify();
    }

    pub(crate) fn signature_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.lsp.signature {
            let len = state.sigs.len() as isize;
            state.active = (state.active as isize + delta).rem_euclid(len) as usize;
            cx.notify();
        }
    }

    pub(crate) fn has_overloads(&self) -> bool {
        self.lsp
            .signature
            .as_ref()
            .is_some_and(|s| s.sigs.len() > 1)
    }

    pub(crate) fn render_signature(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.lsp.signature.as_ref()?;
        let sig = state.sigs.get(state.active)?;
        let text = self.text(cx);
        let head = self.selections.primary().head;
        let origin = self.offset_point(head, &text);
        let param = sig.active_parameter.or(state.param);
        let runs: Vec<(Range<usize>, HighlightStyle)> = param_range(sig, param)
            .map(|r| {
                vec![(
                    r,
                    HighlightStyle {
                        color: Some(theme.accent),
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    },
                )]
            })
            .unwrap_or_default();
        let doc = sig.documentation.as_ref().map(|d| match d {
            Documentation::String(s) => s.clone(),
            Documentation::MarkupContent(m) => m.value.clone(),
        });
        let mut body = div().flex().flex_col().gap(px(4.)).child(
            div()
                .flex()
                .gap(px(8.))
                .child(
                    div()
                        .font_family(self.font_family.clone())
                        .text_size(px(12.5))
                        .child(StyledText::new(sig.label.clone()).with_highlights(runs)),
                )
                .children((state.sigs.len() > 1).then(|| {
                    div()
                        .flex_none()
                        .text_color(theme.muted_fg)
                        .text_size(px(11.))
                        .child(format!("{}/{}", state.active + 1, state.sigs.len()))
                })),
        );
        if let Some(doc) = doc.filter(|d| !d.trim().is_empty()) {
            let blocks = markdown::parse(doc.trim());
            body = body.child(
                div()
                    .max_h(px(120.))
                    .overflow_hidden()
                    .child(markdown::render(
                        &blocks,
                        theme,
                        self.font_family.clone(),
                        "rs",
                    )),
            );
        }
        let left = origin
            .x
            .min((self.bounds.get().size.width - px(520.)).max(px(0.)));
        Some(
            div()
                .id("lsp-signature")
                .occlude()
                .absolute()
                .left(left)
                .bottom(self.bounds.get().size.height - origin.y + px(2.))
                .max_w(px(640.))
                .px(px(8.))
                .py(px(5.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.popover_border)
                .bg(theme.popover_bg)
                .shadow_md()
                .text_color(theme.fg)
                .child(body)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp::types::ParameterInformation;

    fn sig(label: &str, params: Vec<ParameterLabel>) -> SignatureInformation {
        SignatureInformation {
            label: label.into(),
            documentation: None,
            parameters: Some(
                params
                    .into_iter()
                    .map(|label| ParameterInformation {
                        label,
                        documentation: None,
                    })
                    .collect(),
            ),
            active_parameter: None,
        }
    }

    #[test]
    fn simple_and_offset_labels() {
        let s = sig(
            "fn f(a: i32, b: u8)",
            vec![ParameterLabel::Simple("b: u8".into())],
        );
        assert_eq!(param_range(&s, Some(0)), Some(13..18));
        let s = sig(
            "fn f(a: i32, b: u8)",
            vec![ParameterLabel::LabelOffsets([5, 11])],
        );
        assert_eq!(param_range(&s, Some(0)), Some(5..11));
        assert_eq!(param_range(&s, Some(3)), None);
        assert_eq!(param_range(&s, None), None);
    }

    #[test]
    fn offsets_are_utf16() {
        let s = sig("f(é, 😀x)", vec![ParameterLabel::LabelOffsets([5, 8])]);
        let r = param_range(&s, Some(0)).unwrap();
        assert_eq!(&s.label[r], "😀x");
    }
}
