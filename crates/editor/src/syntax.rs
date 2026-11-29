use std::ops::Range;

use ropey::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{InputEdit, Parser, Point, QueryCursor, Tree};

use crate::{
    Text,
    language::{Language, Slot, is_literal_kind},
    testcases::discover,
};
use tasks::TestCase;

// parse state of one buffer: the last tree plus the edits it has not seen yet
#[derive(Default)]
pub struct Syntax {
    pub language: Option<&'static Language>,
    tree: Option<Tree>,
    // edits since the running parse started, replayed on its result
    pending: Vec<InputEdit>,
    pub in_flight: bool,
    // tests found in the last finished parse
    tests: Vec<TestCase>,
}

// everything a background parse needs, detached from the buffer
pub struct ParseJob {
    rope: Rope,
    old_tree: Option<Tree>,
    language: &'static Language,
}

// what a background parse produced
pub struct Parsed {
    tree: Option<Tree>,
    tests: Vec<TestCase>,
}

impl ParseJob {
    pub fn run(self) -> Parsed {
        // compile the query here so the main thread never pays for it
        let _ = self.language.query();
        let mut parser = Parser::new();
        let rope = &self.rope;
        let mut callback = |byte: usize, _: Point| chunk_at(rope, byte);
        let tree = parser
            .set_language(&self.language.grammar())
            .ok()
            .and_then(|_| parser.parse_with_options(&mut callback, self.old_tree.as_ref(), None));
        let tests = tree
            .as_ref()
            .map(|tree| discover(self.language.name, tree, rope))
            .unwrap_or_default();
        Parsed { tree, tests }
    }
}

fn chunk_at(rope: &Rope, byte: usize) -> &[u8] {
    if byte >= rope.len_bytes() {
        return &[];
    }
    let (chunk, start, _, _) = rope.chunk_at_byte(byte);
    &chunk.as_bytes()[byte - start..]
}

pub fn input_edit(old: &Text, range: &Range<usize>, new: &Text, new_len: usize) -> InputEdit {
    let point = |(row, column): (usize, usize)| Point { row, column };
    let new_end = range.start + new_len;
    InputEdit {
        start_byte: old.char_to_byte(range.start),
        old_end_byte: old.char_to_byte(range.end),
        new_end_byte: new.char_to_byte(new_end),
        start_position: point(old.ts_point(range.start)),
        old_end_position: point(old.ts_point(range.end)),
        new_end_position: point(new.ts_point(new_end)),
    }
}

impl Syntax {
    pub fn set_language(&mut self, language: Option<&'static Language>) {
        self.language = language;
        self.tree = None;
        self.tests.clear();
        self.pending.clear();
    }

    pub fn tests(&self) -> &[TestCase] {
        &self.tests
    }

    pub fn has_tree(&self) -> bool {
        self.tree.is_some()
    }

    pub fn edit(&mut self, edit: InputEdit) {
        if let Some(tree) = &mut self.tree {
            tree.edit(&edit);
        }
        self.pending.push(edit);
    }

    pub fn start_parse(&mut self, text: &Text) -> Option<ParseJob> {
        let language = self.language?;
        if self.in_flight {
            return None;
        }
        self.in_flight = true;
        self.pending.clear();
        Some(ParseJob {
            rope: text.rope().clone(),
            old_tree: self.tree.clone(),
            language,
        })
    }

    // installs a finished parse, true when more edits arrived meanwhile and a new one is due
    pub fn finish_parse(&mut self, parsed: Parsed) -> bool {
        self.in_flight = false;
        if let Some(mut tree) = parsed.tree {
            self.tests = parsed.tests;
            for edit in &self.pending {
                tree.edit(edit);
            }
            self.tree = Some(tree);
        }
        let more = !self.pending.is_empty();
        self.pending.clear();
        more
    }

    // true when the node covering the char is a string or comment
    pub fn is_literal_at(&self, text: &Text, offset: usize) -> bool {
        let Some(tree) = &self.tree else { return false };
        if offset >= text.len() {
            return false;
        }
        let byte = text.char_to_byte(offset);
        let mut node = tree.root_node().descendant_for_byte_range(byte, byte + 1);
        while let Some(n) = node {
            if is_literal_kind(n.kind()) {
                return true;
            }
            node = n.parent();
        }
        false
    }

    // non overlapping highlight spans in bytes for the given byte range, sorted
    pub fn highlights(&self, text: &Text, bytes: Range<usize>) -> Vec<(Range<usize>, Slot)> {
        let (Some(tree), Some(language)) = (&self.tree, self.language) else {
            return Vec::new();
        };
        let Some(loaded) = language.query() else {
            return Vec::new();
        };
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(bytes.clone());
        let rope = text.rope();
        let provider = |node: tree_sitter::Node| {
            let range = node.byte_range();
            let end = range.end.min(rope.len_bytes());
            rope.byte_slice(range.start.min(end)..end)
                .chunks()
                .map(str::as_bytes)
        };
        let mut found: Vec<(Range<usize>, usize, Slot)> = Vec::new();
        let mut captures = cursor.captures(&loaded.query, tree.root_node(), provider);
        while let Some((m, ix)) = captures.next() {
            let capture = m.captures[*ix];
            let Some(slot) = loaded.slots[capture.index as usize] else {
                continue;
            };
            let range = capture.node.byte_range();
            if range.end > bytes.start && range.start < bytes.end {
                found.push((range, m.pattern_index, slot));
            }
        }
        flatten(found, bytes)
    }
}

// wide captures first so narrower ones and later patterns win where they overlap
fn flatten(
    mut found: Vec<(Range<usize>, usize, Slot)>,
    bytes: Range<usize>,
) -> Vec<(Range<usize>, Slot)> {
    found.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.1.cmp(&b.1)));
    let base = bytes.start;
    let mut painted: Vec<Option<Slot>> = vec![None; bytes.len()];
    for (range, _, slot) in found {
        let start = range.start.max(bytes.start) - base;
        let end = range.end.min(bytes.end) - base;
        painted[start..end].fill(Some(slot));
    }
    let mut out: Vec<(Range<usize>, Slot)> = Vec::new();
    for (i, slot) in painted.into_iter().enumerate() {
        let Some(slot) = slot else { continue };
        match out.last_mut() {
            Some((range, last)) if *last == slot && range.end == base + i => range.end += 1,
            _ => out.push((base + i..base + i + 1, slot)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::language_by_name;

    fn parsed(lang: &str, src: &str) -> (Text, Syntax) {
        let text = Text::with_text(src);
        let mut syntax = Syntax::default();
        syntax.set_language(language_by_name(lang));
        let job = syntax.start_parse(&text).unwrap();
        syntax.finish_parse(job.run());
        (text, syntax)
    }

    fn slots(text: &Text, syntax: &Syntax) -> Vec<(String, Slot)> {
        let bytes = 0..text.len_bytes();
        syntax
            .highlights(text, bytes)
            .into_iter()
            .map(|(r, s)| {
                (
                    text.text_for_range(text.byte_to_char(r.start)..text.byte_to_char(r.end)),
                    s,
                )
            })
            .collect()
    }

    #[test]
    fn highlights_rust() {
        let (text, syntax) = parsed("rust", "fn main() { let x = \"hi\"; } // end");
        let found = slots(&text, &syntax);
        assert!(found.contains(&("fn".into(), Slot::Keyword)));
        assert!(found.contains(&("main".into(), Slot::Function)));
        assert!(found.contains(&("\"hi\"".into(), Slot::String)));
        assert!(found.contains(&("// end".into(), Slot::Comment)));
    }

    #[test]
    fn edited_tree_highlights_new_text() {
        let (mut text, mut syntax) = parsed("rust", "fn a() {}");
        let old = text.clone();
        text.replace(3..4, "bcd");
        syntax.edit(input_edit(&old, &(3..4), &text, 3));
        let found = slots(&text, &syntax);
        assert!(found.contains(&("bcd".into(), Slot::Function)));
        // a reparse picks the edit up and keeps the tree usable
        let job = syntax.start_parse(&text).unwrap();
        assert!(!syntax.finish_parse(job.run()));
        assert!(slots(&text, &syntax).contains(&("bcd".into(), Slot::Function)));
    }

    #[test]
    fn edits_during_parse_are_replayed() {
        let (mut text, mut syntax) = parsed("rust", "fn a() {}");
        let job = syntax.start_parse(&text).unwrap();
        let old = text.clone();
        text.replace(3..4, "xy");
        syntax.edit(input_edit(&old, &(3..4), &text, 2));
        assert!(syntax.finish_parse(job.run()));
    }

    #[test]
    fn literal_detection() {
        let (text, syntax) = parsed("rust", "let a = \"(\"; // )\nlet b = (1);");
        assert!(syntax.is_literal_at(&text, 9));
        assert!(syntax.is_literal_at(&text, 16));
        assert!(!syntax.is_literal_at(&text, 25));
    }

    #[test]
    fn markdown_and_json_parse() {
        let (text, syntax) = parsed("markdown", "# Title\n\ntext `code`\n");
        assert!(
            slots(&text, &syntax)
                .iter()
                .any(|(_, s)| *s == Slot::Keyword)
        );
        let (text, syntax) = parsed("json", "{\"a\": 1}");
        assert!(!slots(&text, &syntax).is_empty());
    }
}
