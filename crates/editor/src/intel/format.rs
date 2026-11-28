use std::time::Duration;

use gpui::{Context, Task};
use lsp::{
    edit::to_char_edits,
    position::to_position,
    types::{
        DocumentFormattingParams, DocumentRangeFormattingParams, FormattingOptions,
        TextDocumentIdentifier,
        request::{Formatting, RangeFormatting},
    },
};

use super::store::timed;
use crate::Editor;

impl Editor {
    pub(crate) fn format_document(&mut self, cx: &mut Context<Self>) {
        let task = self.format_task(Duration::from_secs(10), true, cx);
        task.detach();
    }

    // true when saving should format first
    pub(crate) fn should_format_on_save(&self, cx: &gpui::App) -> bool {
        if self.mini.is_some() {
            return false;
        }
        let Some(store) = super::store(cx) else {
            return false;
        };
        let store = store.read(cx);
        store.format_on_save(self.buffer.entity_id())
            && store
                .handle(self.buffer.entity_id())
                .is_some_and(|h| h.caps.document_formatting_provider.is_some())
    }

    // formats the document, or the selection when there is one and the server can do it.
    // Resolves to false when nothing was formatted
    pub(crate) fn format_task(
        &mut self,
        limit: Duration,
        selection: bool,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let Some(handle) = self.lsp_handle(cx) else {
            return Task::ready(false);
        };
        let text = self.text(cx);
        let version = self.buffer.read(cx).version();
        let sel = self.selections.primary();
        let ranged = selection
            && !sel.is_empty()
            && handle.caps.document_range_formatting_provider.is_some();
        if !ranged && handle.caps.document_formatting_provider.is_none() {
            return Task::ready(false);
        }
        let options = FormattingOptions {
            tab_size: 4,
            insert_spaces: handle.lang.key != "go",
            ..Default::default()
        };
        let doc = TextDocumentIdentifier::new(lsp::uri::from_path(&handle.path));
        let client = handle.client.clone();
        let enc = handle.enc;
        let pending = if ranged {
            let range = lsp::types::Range::new(
                to_position(text.rope(), sel.start(), enc),
                to_position(text.rope(), sel.end(), enc),
            );
            client.request::<RangeFormatting>(DocumentRangeFormattingParams {
                text_document: doc,
                range,
                options,
                work_done_progress_params: Default::default(),
            })
        } else {
            client.request::<Formatting>(DocumentFormattingParams {
                text_document: doc,
                options,
                work_done_progress_params: Default::default(),
            })
        };
        cx.spawn(async move |this, cx| {
            let result = timed(cx, &client, pending, limit).await;
            this.update(cx, |this, cx| {
                let Some(Ok(Some(edits))) = result else {
                    return false;
                };
                // the text moved on while the server worked, its edits no longer fit
                if this.buffer.read(cx).version() != version {
                    return false;
                }
                let current = this.text(cx);
                let char_edits = to_char_edits(current.rope(), &edits, enc);
                this.buffer
                    .update(cx, |b, cx| b.replace_ranges(&char_edits, cx))
            })
            .unwrap_or(false)
        })
    }
}
