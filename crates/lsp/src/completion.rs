use std::ops::Range;

use lsp_types::{CompletionItem, CompletionTextEdit, InsertTextFormat};
use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{CaseMatching, Normalization, Pattern},
};
use ropey::Rope;

use crate::{
    edit::to_char_edits,
    position::{Encoding, to_offset},
};

pub struct Match {
    pub index: usize,
    pub score: u32,
    // char indices of the label that matched
    pub hits: Vec<u32>,
}

fn filter_text(item: &CompletionItem) -> &str {
    item.filter_text.as_deref().unwrap_or(&item.label)
}

// items matching the typed prefix, best first; an empty query keeps the server order
pub fn filter(items: &[CompletionItem], query: &str) -> Vec<Match> {
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut out: Vec<Match> = Vec::new();
    if query.is_empty() {
        out.extend(items.iter().enumerate().map(|(index, _)| Match {
            index,
            score: 0,
            hits: Vec::new(),
        }));
        out.sort_by(|a, b| sort_key(&items[a.index]).cmp(sort_key(&items[b.index])));
        return out;
    }
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let text = filter_text(item);
        if let Some(score) = pattern.score(Utf32Str::new(text, &mut buf), &mut matcher) {
            out.push(Match {
                index,
                score,
                hits: Vec::new(),
            });
        }
    }
    out.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| sort_key(&items[a.index]).cmp(sort_key(&items[b.index])))
    });
    for m in &mut out {
        let item = &items[m.index];
        // highlight only when the label is what was matched
        if filter_text(item) == item.label {
            let mut hits = Vec::new();
            pattern.indices(
                Utf32Str::new(&item.label, &mut buf),
                &mut matcher,
                &mut hits,
            );
            hits.sort_unstable();
            hits.dedup();
            m.hits = hits;
        }
    }
    out
}

fn sort_key(item: &CompletionItem) -> &str {
    item.sort_text.as_deref().unwrap_or(&item.label)
}

// the identifier chars right before `offset`
pub fn word_start(rope: &Rope, offset: usize) -> usize {
    let mut start = offset;
    while start > 0 {
        let c = rope.char(start - 1);
        if c.is_alphanumeric() || c == '_' {
            start -= 1;
        } else {
            break;
        }
    }
    start
}

// what accepting an item does: replace `range` with `text`, plus edits elsewhere
#[derive(Clone, Debug, PartialEq)]
pub struct Insertion {
    pub range: Range<usize>,
    pub text: String,
    pub snippet: bool,
    pub additional: Vec<(Range<usize>, String)>,
}

pub fn insertion(item: &CompletionItem, rope: &Rope, cursor: usize, enc: Encoding) -> Insertion {
    let snippet = item.insert_text_format == Some(InsertTextFormat::SNIPPET);
    let additional = item
        .additional_text_edits
        .as_deref()
        .map(|edits| to_char_edits(rope, edits, enc))
        .unwrap_or_default();
    let (range, text) = match &item.text_edit {
        Some(CompletionTextEdit::Edit(edit)) => (
            to_offset(rope, edit.range.start, enc)..to_offset(rope, edit.range.end, enc),
            edit.new_text.clone(),
        ),
        // insert flavor: only the part before the cursor is replaced
        Some(CompletionTextEdit::InsertAndReplace(edit)) => (
            to_offset(rope, edit.insert.start, enc)..to_offset(rope, edit.insert.end, enc),
            edit.new_text.clone(),
        ),
        None => {
            let text = item
                .insert_text
                .clone()
                .unwrap_or_else(|| item.label.clone());
            (word_start(rope, cursor)..cursor, text)
        }
    };
    let end = range.end.max(range.start);
    Insertion {
        range: range.start..end,
        text: text.replace("\r\n", "\n"),
        snippet,
        additional,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::{Position, Range as R, TextEdit};

    fn item(label: &str) -> CompletionItem {
        CompletionItem {
            label: label.into(),
            ..Default::default()
        }
    }

    #[test]
    fn filters_fuzzily_and_orders_by_score() {
        let items = vec![item("println"), item("print"), item("format"), item("pn")];
        let m = filter(&items, "pr");
        let labels: Vec<_> = m.iter().map(|m| items[m.index].label.as_str()).collect();
        assert!(labels.contains(&"print") && labels.contains(&"println"));
        assert!(!labels.contains(&"format"));
        assert_eq!(m[0].hits.len(), 2);
    }

    #[test]
    fn empty_query_uses_sort_text() {
        let mut a = item("a");
        a.sort_text = Some("2".into());
        let mut b = item("b");
        b.sort_text = Some("1".into());
        let items = vec![a, b];
        let m = filter(&items, "");
        assert_eq!(m[0].index, 1);
    }

    #[test]
    fn plain_insertion_replaces_the_typed_word() {
        let rope = Rope::from_str("let x = pri");
        let ins = insertion(&item("println"), &rope, 11, Encoding::Utf16);
        assert_eq!(ins.range, 8..11);
        assert_eq!(ins.text, "println");
        assert!(!ins.snippet);
    }

    #[test]
    fn text_edit_and_additional_edits() {
        let rope = Rope::from_str("use a;\nfoo.ba");
        let mut it = item("bar");
        it.text_edit = Some(CompletionTextEdit::Edit(TextEdit::new(
            R::new(Position::new(1, 4), Position::new(1, 6)),
            "bar($0)".into(),
        )));
        it.insert_text_format = Some(InsertTextFormat::SNIPPET);
        it.additional_text_edits = Some(vec![TextEdit::new(
            R::new(Position::new(0, 0), Position::new(0, 0)),
            "use b;\n".into(),
        )]);
        let ins = insertion(&it, &rope, 13, Encoding::Utf16);
        assert_eq!(ins.range, 11..13);
        assert!(ins.snippet);
        assert_eq!(ins.additional, vec![(0..0, "use b;\n".to_string())]);
    }
}
