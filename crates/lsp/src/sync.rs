use std::ops::Range;

use lsp_types::{Range as LspRange, TextDocumentContentChangeEvent, TextDocumentSyncKind};
use ropey::Rope;

use crate::position::{Encoding, to_offset, to_position};

// what the server wants to hear about edits
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncKind {
    None,
    Full,
    Incremental,
}

impl SyncKind {
    pub fn from_lsp(kind: Option<TextDocumentSyncKind>) -> Self {
        match kind {
            Some(TextDocumentSyncKind::FULL) => SyncKind::Full,
            Some(TextDocumentSyncKind::INCREMENTAL) => SyncKind::Incremental,
            _ => SyncKind::None,
        }
    }
}

// the text as the server knows it, advanced edit by edit so ranges are computed
// against the right state
pub struct DocSync {
    rope: Rope,
    pub version: i32,
    enc: Encoding,
    kind: SyncKind,
}

impl DocSync {
    pub fn new(text: &str, enc: Encoding, kind: SyncKind) -> Self {
        Self {
            rope: Rope::from_str(text),
            version: 0,
            enc,
            kind,
        }
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    // `edits` are char ranges in the text before the edit, sorted and not overlapping.
    // Changes go out back to front so every range is valid when the server applies it
    pub fn apply(
        &mut self,
        edits: &[(Range<usize>, String)],
    ) -> Vec<TextDocumentContentChangeEvent> {
        if edits.is_empty() {
            return Vec::new();
        }
        let incremental = self.kind == SyncKind::Incremental;
        let mut changes = Vec::new();
        for (range, text) in edits.iter().rev() {
            if incremental {
                changes.push(TextDocumentContentChangeEvent {
                    range: Some(LspRange::new(
                        to_position(&self.rope, range.start, self.enc),
                        to_position(&self.rope, range.end, self.enc),
                    )),
                    range_length: None,
                    text: text.clone(),
                });
            }
            self.rope.remove(range.clone());
            self.rope.insert(range.start, text);
        }
        self.version += 1;
        if !incremental {
            changes = vec![TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: self.rope.to_string(),
            }];
        }
        changes
    }
}

// what a server does with a change, used by the fake server and the tests
pub fn apply_change(text: &mut Rope, change: &TextDocumentContentChangeEvent, enc: Encoding) {
    match change.range {
        None => *text = Rope::from_str(&change.text),
        Some(range) => {
            let start = to_offset(text, range.start, enc);
            let end = to_offset(text, range.end, enc).max(start);
            text.remove(start..end);
            text.insert(start, &change.text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(kind: SyncKind, enc: Encoding) {
        let initial = "héllo wörld\r\nsecond 😀 line\nthird";
        let mut doc = DocSync::new(initial, enc, kind);
        let mut server = Rope::from_str(initial);
        let mut local = Rope::from_str(initial);
        // batches in pre edit coordinates, like the buffer applies them
        let batches: Vec<Vec<(Range<usize>, String)>> = vec![
            vec![(1..2, "E".into()), (7..11, "WÖRLD".into())],
            vec![(0..0, "😀 ".into())],
            vec![(16..16, "\n".into()), (22..30, String::new())],
            vec![(0..local.len_chars(), "x\ny".into())],
        ];
        for batch in batches {
            let batch: Vec<_> = batch
                .into_iter()
                .map(|(r, t)| {
                    (
                        r.start.min(local.len_chars())..r.end.min(local.len_chars()),
                        t,
                    )
                })
                .collect();
            for (range, text) in batch.iter().rev() {
                local.remove(range.clone());
                local.insert(range.start, text);
            }
            for change in doc.apply(&batch) {
                apply_change(&mut server, &change, enc);
            }
            assert_eq!(server.to_string(), local.to_string(), "{kind:?} {enc:?}");
            assert_eq!(doc.text(), local.to_string());
        }
        assert_eq!(doc.version, 4);
    }

    #[test]
    fn server_text_follows_local_edits_in_every_mode() {
        for kind in [SyncKind::Full, SyncKind::Incremental] {
            for enc in [Encoding::Utf8, Encoding::Utf16, Encoding::Utf32] {
                run(kind, enc);
            }
        }
    }

    #[test]
    fn incremental_ranges_use_the_encoding() {
        let mut doc = DocSync::new("a😀b", Encoding::Utf16, SyncKind::Incremental);
        let changes = doc.apply(&[(2..3, "X".into())]);
        let range = changes[0].range.unwrap();
        assert_eq!((range.start.character, range.end.character), (3, 4));
    }

    #[test]
    fn full_sync_sends_the_whole_text() {
        let mut doc = DocSync::new("abc", Encoding::Utf16, SyncKind::Full);
        let changes = doc.apply(&[(1..2, "Z".into())]);
        assert_eq!(changes.len(), 1);
        assert!(changes[0].range.is_none());
        assert_eq!(changes[0].text, "aZc");
    }
}
