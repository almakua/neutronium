use std::{ops::Range, time::Duration};

use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, Styled, Subscription, Window, div, px,
};
use lsp::{
    position::to_position,
    types::{
        OneOf, PrepareRenameResponse, RenameParams, TextDocumentIdentifier,
        TextDocumentPositionParams,
        request::{PrepareRenameRequest, Rename},
    },
};
use theme::Theme;

use super::store::timed;
use crate::{Editor, LineInput, motion};

pub(crate) struct RenameState {
    input: Entity<LineInput>,
    // the symbol being renamed
    range: Range<usize>,
    old: String,
    _subscription: Subscription,
}

impl Editor {
    pub(crate) fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lsp.rename.take().is_some() {
            window.focus(&self.focus_handle);
            cx.notify();
        }
    }

    // F2: ask where the symbol is (prepareRename), then show the input
    pub(crate) fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = self.lsp_handle(cx) else {
            return;
        };
        let Some(provider) = &handle.caps.rename_provider else {
            return;
        };
        let text = self.text(cx);
        let head = self.selections.primary().head;
        let word = motion::word_range_at(&text, head);
        let prepare = matches!(provider, OneOf::Right(o) if o.prepare_provider == Some(true));
        if !prepare {
            let old = text.text_for_range(word.clone());
            self.show_rename_input(word, old, window, cx);
            return;
        }
        let pending =
            handle
                .client
                .request::<PrepareRenameRequest>(TextDocumentPositionParams::new(
                    TextDocumentIdentifier::new(lsp::uri::from_path(&handle.path)),
                    to_position(text.rope(), head, handle.enc),
                ));
        let client = handle.client.clone();
        let enc = handle.enc;
        cx.spawn_in(window, async move |this, cx| {
            let result = timed(cx, &client, pending, Duration::from_secs(5)).await;
            this.update_in(cx, |this, window, cx| {
                let text = this.text(cx);
                let (range, placeholder) = match result {
                    Some(Ok(Some(PrepareRenameResponse::Range(r)))) => (Some(r), None),
                    Some(Ok(Some(PrepareRenameResponse::RangeWithPlaceholder {
                        range,
                        placeholder,
                    }))) => (Some(range), Some(placeholder)),
                    Some(Ok(Some(PrepareRenameResponse::DefaultBehavior { .. }))) => (None, None),
                    _ => {
                        if let Some(store) = super::store(cx) {
                            store.update(cx, |s, cx| {
                                s.show_notice("Cannot rename here".into(), false, cx)
                            });
                        }
                        return;
                    }
                };
                let range = match range {
                    Some(r) => {
                        lsp::position::to_offset(text.rope(), r.start, enc)
                            ..lsp::position::to_offset(text.rope(), r.end, enc)
                    }
                    None => motion::word_range_at(&text, this.selections.primary().head),
                };
                let old = placeholder.unwrap_or_else(|| text.text_for_range(range.clone()));
                this.show_rename_input(range, old, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn show_rename_input(
        &mut self,
        range: Range<usize>,
        old: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if range.is_empty() {
            return;
        }
        let input = cx.new(|cx| {
            let mut input = LineInput::new("LineInput RenameInput", "New name", cx);
            input.set_width(px(260.));
            input.set_text(&old, cx);
            input.select_all(cx);
            input
        });
        let subscription = cx.observe(&input, |_, _, cx| cx.notify());
        window.focus(&input.read(cx).focus_handle(cx));
        self.lsp.rename = Some(RenameState {
            input,
            range,
            old,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(crate) fn confirm_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.lsp.rename.take() else {
            return;
        };
        window.focus(&self.focus_handle);
        let new_name = state.input.read(cx).text();
        cx.notify();
        if new_name.is_empty() || new_name == state.old {
            return;
        }
        let (Some(handle), Some(store)) = (self.lsp_handle(cx), super::store(cx)) else {
            return;
        };
        let text = self.text(cx);
        let pending = handle.client.request::<Rename>(RenameParams {
            text_document_position: TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(lsp::uri::from_path(&handle.path)),
                to_position(text.rope(), state.range.start, handle.enc),
            ),
            new_name: new_name.clone(),
            work_done_progress_params: Default::default(),
        });
        let client = handle.client.clone();
        let enc = handle.enc;
        let old = state.old;
        cx.spawn(async move |_, cx| {
            let result = timed(cx, &client, pending, Duration::from_secs(30)).await;
            store
                .update(cx, |store, cx| match result {
                    Some(Ok(Some(edit))) => {
                        let summary = store.apply_workspace_edit(edit, enc, cx);
                        let message = format!(
                            "Renamed {old} to {new_name}: {} edit{} in {} file{}",
                            summary.edits,
                            if summary.edits == 1 { "" } else { "s" },
                            summary.files,
                            if summary.files == 1 { "" } else { "s" },
                        );
                        store.show_notice(message, summary.errors > 0, cx);
                    }
                    Some(Ok(None)) => store.show_notice("Nothing to rename".into(), false, cx),
                    Some(Err(e)) => store.show_notice(format!("Rename failed: {e}"), true, cx),
                    None => store.show_notice("Rename timed out".into(), true, cx),
                })
                .ok();
        })
        .detach();
    }

    pub(crate) fn render_rename(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.lsp.rename.as_ref()?;
        let text = self.text(cx);
        let origin = self.offset_point(state.range.start.min(text.len()), &text);
        Some(
            div()
                .id("lsp-rename")
                .occlude()
                .absolute()
                .left((origin.x - px(6.)).max(px(0.)))
                .top(origin.y + self.line_height + px(2.))
                .p(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme.accent)
                .bg(theme.popover_bg)
                .shadow_md()
                .child(state.input.clone())
                .into_any_element(),
        )
    }
}
