use std::{ops::Range, time::Duration};

use gpui::{Context, Task};
use lsp::{
    position::{to_offset, to_position},
    types::{
        InlayHint, InlayHintLabel, InlayHintParams, Position, Range as LspRange,
        TextDocumentIdentifier, request::InlayHintRequest,
    },
};

use super::{runs::LineHint, store::timed};
use crate::{
    Editor,
    change::{Bias, ChangeSpan, transform_offset},
};

// lines around the view that are requested at once
const MARGIN: usize = 60;

#[derive(Default)]
pub(crate) struct InlayState {
    // sorted by offset
    hints: Vec<(usize, String)>,
    // lines the hints were requested for
    requested: Option<Range<usize>>,
    task: Option<Task<()>>,
}

impl InlayState {
    pub(crate) fn transform(&mut self, spans: &[ChangeSpan]) {
        for (offset, _) in &mut self.hints {
            *offset = transform_offset(*offset, spans, Bias::Before);
        }
    }

    pub(crate) fn clear(&mut self) {
        self.hints.clear();
        self.requested = None;
        self.task = None;
    }

    // forget what was asked, so the next view asks again
    pub(crate) fn invalidate(&mut self) {
        self.requested = None;
    }

    pub(crate) fn line_hints(&self, line_start: usize, line_end: usize) -> Vec<LineHint> {
        let from = self.hints.partition_point(|(o, _)| *o < line_start);
        self.hints[from..]
            .iter()
            .take_while(|(o, _)| *o <= line_end)
            .map(|(o, text)| LineHint {
                col: o - line_start,
                text: text.clone(),
            })
            .collect()
    }
}

fn label_text(hint: &InlayHint) -> String {
    let mut text = match &hint.label {
        InlayHintLabel::String(s) => s.clone(),
        InlayHintLabel::LabelParts(parts) => parts.iter().map(|p| p.value.as_str()).collect(),
    };
    text = text.replace(['\n', '\t', '\r'], " ");
    if hint.padding_left == Some(true) {
        text.insert(0, ' ');
    }
    if hint.padding_right == Some(true) {
        text.push(' ');
    }
    text
}

impl Editor {
    pub(crate) fn inlay_active(&self, cx: &gpui::App) -> bool {
        self.lsp.inlay_on && self.mini.is_none() && !self.soft_wrap && self.lsp_handle(cx).is_some()
    }

    pub(crate) fn toggle_inlay_hints(&mut self, cx: &mut Context<Self>) {
        self.lsp.inlay_on = !self.lsp.inlay_on;
        if self.lsp.inlay_on {
            self.lsp.inlay.invalidate();
            cx.notify();
        } else {
            self.lsp.inlay.clear();
            cx.notify();
        }
    }

    // called while rendering with the visible lines: asks when they are not covered
    pub(crate) fn ensure_inlay(&mut self, visible: Range<usize>, cx: &mut Context<Self>) {
        if !self.inlay_active(cx) {
            return;
        }
        let covered = self
            .lsp
            .inlay
            .requested
            .as_ref()
            .is_some_and(|r| r.start <= visible.start && r.end >= visible.end);
        if covered || self.lsp.inlay.task.is_some() {
            return;
        }
        self.request_inlay(visible, Duration::from_millis(120), cx);
    }

    // after edits the hints are asked for again once typing pauses
    pub(crate) fn inlay_edited(&mut self, cx: &mut Context<Self>) {
        if !self.lsp.inlay_on {
            return;
        }
        if let Some(range) = self.lsp.inlay.requested.clone() {
            self.lsp.inlay.task = None;
            self.request_inlay(range, Duration::from_millis(400), cx);
        }
    }

    fn request_inlay(&mut self, visible: Range<usize>, delay: Duration, cx: &mut Context<Self>) {
        let lines = visible.start.saturating_sub(MARGIN)..visible.end + MARGIN;
        let unsupported = lines.clone();
        self.lsp.inlay.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let Ok(Some((handle, params))) = this.update(cx, |this, cx| {
                let handle = this
                    .lsp_handle(cx)
                    .filter(|h| h.caps.inlay_hint_provider.is_some())?;
                let text = this.text(cx);
                let last = text.line_count().saturating_sub(1);
                let start = lines.start.min(last);
                let end = lines.end.min(last);
                let range = LspRange::new(
                    to_position(text.rope(), text.line_start(start), handle.enc),
                    Position::new(end as u32 + 1, 0),
                );
                let params = InlayHintParams {
                    work_done_progress_params: Default::default(),
                    text_document: TextDocumentIdentifier::new(lsp::uri::from_path(&handle.path)),
                    range,
                };
                Some((handle, params))
            }) else {
                // no server or no support: leave it alone until something changes
                this.update(cx, |this, _| {
                    this.lsp.inlay.task = None;
                    this.lsp.inlay.requested = Some(unsupported);
                })
                .ok();
                return;
            };
            let client = handle.client.clone();
            let pending = client.request::<InlayHintRequest>(params);
            let result = timed(cx, &client, pending, Duration::from_secs(10)).await;
            this.update(cx, |this, cx| {
                this.lsp.inlay.task = None;
                let Some(Ok(Some(list))) = result else {
                    // do not ask again for the same view until something changes
                    this.lsp.inlay.requested = Some(lines);
                    return;
                };
                let text = this.text(cx);
                let mut hints: Vec<(usize, String)> = list
                    .iter()
                    .map(|h| {
                        (
                            to_offset(text.rope(), h.position, handle.enc),
                            label_text(h),
                        )
                    })
                    .filter(|(_, t)| !t.trim().is_empty())
                    .collect();
                hints.sort_by_key(|(o, _)| *o);
                this.lsp.inlay.hints = hints;
                this.lsp.inlay.requested = Some(lines);
                cx.notify();
            })
            .ok();
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp::types::InlayHintLabelPart;

    #[test]
    fn labels_get_padding_and_lose_newlines() {
        let hint = |label, l, r| InlayHint {
            position: Position::new(0, 0),
            label,
            kind: None,
            text_edits: None,
            tooltip: None,
            padding_left: l,
            padding_right: r,
            data: None,
        };
        assert_eq!(
            label_text(&hint(InlayHintLabel::String(": i32".into()), None, None)),
            ": i32"
        );
        assert_eq!(
            label_text(&hint(InlayHintLabel::String("x:".into()), None, Some(true))),
            "x: "
        );
        let parts = InlayHintLabel::LabelParts(vec![
            InlayHintLabelPart {
                value: "a".into(),
                tooltip: None,
                location: None,
                command: None,
            },
            InlayHintLabelPart {
                value: "\nb".into(),
                tooltip: None,
                location: None,
                command: None,
            },
        ]);
        assert_eq!(label_text(&hint(parts, Some(true), None)), " a b");
    }

    #[test]
    fn hints_follow_edits_and_split_by_line() {
        let mut state = InlayState {
            hints: vec![(3, ": a".into()), (12, ": b".into()), (14, ": c".into())],
            ..Default::default()
        };
        state.transform(&[ChangeSpan {
            start: 0,
            old_len: 0,
            new_len: 5,
        }]);
        assert_eq!(state.hints[0].0, 8);
        let line = state.line_hints(10, 18);
        assert_eq!(line.iter().map(|h| h.col).collect::<Vec<_>>(), [7]);
    }
}
