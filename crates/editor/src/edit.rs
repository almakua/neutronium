use std::ops::Range;

use crate::{
    Text,
    brackets::{auto_closer, is_closer, is_quote},
    change::{Bias, ChangeSpan},
    history::EditKind,
    motion::{self, is_word_char},
    selection::{Selection, SelectionSet},
    wrap::TAB_WIDTH,
};

// edits plus the selections after them, in post edit coordinates
pub struct Plan {
    pub edits: Vec<(Range<usize>, String)>,
    pub selections: SelectionSet,
    pub kind: EditKind,
}

// one edit per selection with the new selection relative to the replaced start
struct Op {
    range: Range<usize>,
    text: String,
    anchor: usize,
    head: usize,
}

impl Op {
    fn replace(range: Range<usize>, text: impl Into<String>, caret: usize) -> Self {
        Self {
            range,
            text: text.into(),
            anchor: caret,
            head: caret,
        }
    }

    // no edit, the caret just moves
    fn stay(at: usize, caret: usize) -> Self {
        Self::replace(at..at, "", caret)
    }
}

impl Plan {
    fn from_ops(mut ops: Vec<Op>, primary: usize, kind: EditKind) -> Plan {
        // ops follow selection order, which is sorted
        let primary_range = ops[primary].range.start;
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        let mut carets: Vec<(usize, usize, usize)> = Vec::new();
        let mut delta = 0isize;
        let mut merged_end = 0;
        for op in ops.drain(..) {
            let overlaps = !edits.is_empty() && op.range.start < merged_end;
            if overlaps {
                let (range, text) = edits.last_mut().unwrap();
                let before = text.chars().count() as isize - range.len() as isize;
                range.end = range.end.max(op.range.end);
                text.push_str(&op.text);
                delta += text.chars().count() as isize - range.len() as isize - before;
                let (a, h, _) = *carets.last().unwrap();
                carets.push((a, h, op.range.start));
                merged_end = range.end;
                continue;
            }
            let start = (op.range.start as isize + delta) as usize;
            delta += op.text.chars().count() as isize - op.range.len() as isize;
            merged_end = op.range.end;
            carets.push((start + op.anchor, start + op.head, op.range.start));
            edits.push((op.range, op.text));
        }
        let primary_ix = carets
            .iter()
            .position(|c| c.2 == primary_range)
            .unwrap_or(carets.len() - 1);
        let items = carets
            .into_iter()
            .map(|(a, h, _)| Selection::new(a, h))
            .collect();
        Plan {
            edits,
            selections: SelectionSet::from_vec(items, primary_ix),
            kind,
        }
    }

    // edits that only move the existing selections along
    pub fn transformed(
        edits: Vec<(Range<usize>, String)>,
        sels: &SelectionSet,
        bias: Bias,
        kind: EditKind,
    ) -> Plan {
        let spans: Vec<ChangeSpan> = edits
            .iter()
            .map(|(r, t)| ChangeSpan {
                start: r.start,
                old_len: r.len(),
                new_len: t.chars().count(),
            })
            .collect();
        Plan {
            selections: sels.transform(&spans, bias),
            edits,
            kind,
        }
    }
}

fn is_blank_char(c: char) -> bool {
    c == ' ' || c == '\t'
}

// typed text, with auto pairs when `pairs` and the input is one char
pub fn insert(text: &Text, sels: &SelectionSet, input: &str, pairs: bool) -> Plan {
    let single = {
        let mut it = input.chars();
        match (it.next(), it.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        }
    };
    let ops = sels
        .items()
        .iter()
        .map(|s| match single.filter(|_| pairs) {
            Some(c) => pair_op(text, s, c),
            None => Op::replace(s.range(), input, input.chars().count()),
        })
        .collect();
    let kind = if single.is_some() {
        EditKind::Insert
    } else {
        EditKind::Other
    };
    Plan::from_ops(ops, sels.primary_index(), kind)
}

fn pair_op(text: &Text, s: &Selection, c: char) -> Op {
    let prev = s.start().checked_sub(1).and_then(|p| text.char_at(p));
    let next = text.char_at(s.end());
    let closer = auto_closer(c);
    if !s.is_empty() {
        if let Some(close) = closer {
            // wrap the selection, keeping it selected
            let inner: String = text.chars_in(s.range()).collect();
            let len = inner.chars().count();
            let (anchor, head) = if s.reversed() {
                (1 + len, 1)
            } else {
                (1, 1 + len)
            };
            return Op {
                range: s.range(),
                text: format!("{c}{inner}{close}"),
                anchor,
                head,
            };
        }
        return Op::replace(s.range(), c.to_string(), 1);
    }
    // typing over the closing char that is already there
    if (is_closer(c) || is_quote(c)) && next == Some(c) {
        return Op::stay(s.end(), 1);
    }
    if let Some(close) = closer {
        let next_ok = next.is_none_or(|n| !is_word_char(n));
        let prev_ok = !is_quote(c) || prev.is_none_or(|p| !is_word_char(p) && p != c);
        if next_ok && prev_ok {
            return Op::replace(s.range(), format!("{c}{close}"), 1);
        }
    }
    Op::replace(s.range(), c.to_string(), 1)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Char,
    Word,
    Line,
}

pub fn delete_back(text: &Text, sels: &SelectionSet, unit: Unit) -> Plan {
    let ops = sels
        .items()
        .iter()
        .map(|s| {
            if !s.is_empty() {
                return Op::replace(s.range(), "", 0);
            }
            let p = s.head;
            let start = match unit {
                Unit::Char => {
                    let prev = p.checked_sub(1).and_then(|i| text.char_at(i));
                    let before = p.checked_sub(2).and_then(|i| text.char_at(i));
                    let next = text.char_at(p);
                    if prev.and_then(auto_closer).is_some() && prev.and_then(auto_closer) == next {
                        return Op::replace(p - 1..p + 1, "", 0);
                    }
                    if prev == Some('\n') && before == Some('\r') {
                        p - 2
                    } else {
                        p.saturating_sub(1)
                    }
                }
                Unit::Word => motion::word_left(text, p),
                Unit::Line => {
                    let start = text.line_start(text.point(p).0);
                    if start == p {
                        p.saturating_sub(1)
                    } else {
                        start
                    }
                }
            };
            Op::replace(start..p, "", 0)
        })
        .collect();
    Plan::from_ops(ops, sels.primary_index(), EditKind::Other)
}

pub fn delete_forward(text: &Text, sels: &SelectionSet, unit: Unit) -> Plan {
    let ops = sels
        .items()
        .iter()
        .map(|s| {
            if !s.is_empty() {
                return Op::replace(s.range(), "", 0);
            }
            let p = s.head;
            let end = match unit {
                Unit::Char => {
                    if text.char_at(p) == Some('\r') && text.char_at(p + 1) == Some('\n') {
                        p + 2
                    } else {
                        (p + 1).min(text.len())
                    }
                }
                Unit::Word => motion::word_right(text, p),
                Unit::Line => {
                    let line = text.point(p).0;
                    let end = text.line_end(line);
                    if end == p {
                        (p + 1).min(text.len())
                    } else {
                        end
                    }
                }
            };
            Op::replace(p..end.max(p), "", 0)
        })
        .collect();
    Plan::from_ops(ops, sels.primary_index(), EditKind::Other)
}

pub fn newline(text: &Text, sels: &SelectionSet) -> Plan {
    let ops = sels
        .items()
        .iter()
        .map(|s| {
            let (line, col) = text.point(s.start());
            let indent: String = text
                .line_chars(line)
                .take(col)
                .take_while(|c| is_blank_char(*c))
                .collect();
            let new = format!("\n{indent}");
            let len = new.chars().count();
            Op::replace(s.range(), new, len)
        })
        .collect();
    Plan::from_ops(ops, sels.primary_index(), EditKind::Other)
}

// tab inserts spaces, or indents whole lines when a selection spans several
pub fn indent(text: &Text, sels: &SelectionSet, outdent: bool) -> Plan {
    let multiline = sels
        .items()
        .iter()
        .any(|s| text.point(s.start()).0 != text.point(s.end()).0);
    if !multiline && !outdent {
        return insert(text, sels, &" ".repeat(TAB_WIDTH), false);
    }
    let mut lines: Vec<usize> = sels
        .items()
        .iter()
        .flat_map(|s| {
            let first = text.point(s.start()).0;
            let mut last = text.point(s.end()).0;
            if last > first && s.end() == text.line_start(last) {
                last -= 1;
            }
            first..=last
        })
        .collect();
    lines.dedup();
    let mut edits = Vec::new();
    for line in lines {
        let start = text.line_start(line);
        if outdent {
            let mut n = 0;
            for c in text.line_chars(line).take(TAB_WIDTH) {
                match c {
                    ' ' => n += 1,
                    '\t' => {
                        n += 1;
                        break;
                    }
                    _ => break,
                }
            }
            if n > 0 {
                edits.push((start..start + n, String::new()));
            }
        } else if text.line_len(line) > 0 {
            edits.push((start..start, " ".repeat(TAB_WIDTH)));
        }
    }
    Plan::transformed(edits, sels, Bias::Before, EditKind::Other)
}

// text for the clipboard: selections joined by newlines, whole lines for bare cursors
pub fn copy_text(text: &Text, sels: &SelectionSet) -> String {
    let parts: Vec<String> = sels
        .items()
        .iter()
        .map(|s| {
            if s.is_empty() {
                text.text_for_range(motion::line_range_at(text, s.head))
            } else {
                text.text_for_range(s.range())
            }
        })
        .collect();
    let bare = sels.items().iter().all(|s| s.is_empty());
    if bare {
        parts.concat()
    } else {
        parts.join("\n")
    }
}

pub fn cut(text: &Text, sels: &SelectionSet) -> Plan {
    let mut ranges: Vec<Range<usize>> = sels
        .items()
        .iter()
        .map(|s| {
            if s.is_empty() {
                motion::line_range_at(text, s.head)
            } else {
                s.range()
            }
        })
        .collect();
    // cursors sharing a line must not delete it twice
    ranges.dedup();
    let primary = sels.primary_index().min(ranges.len() - 1);
    let ops = ranges.into_iter().map(|r| Op::replace(r, "", 0)).collect();
    Plan::from_ops(ops, primary, EditKind::Other)
}

// one clipboard line per cursor when the counts match, else the whole text everywhere
pub fn paste(sels: &SelectionSet, clip: &str) -> Plan {
    let clip = clip.replace("\r\n", "\n");
    let mut lines: Vec<&str> = clip.split('\n').collect();
    if lines.len() > 1 && lines.last() == Some(&"") {
        lines.pop();
    }
    let distribute = sels.len() > 1 && lines.len() == sels.len();
    let ops = sels
        .items()
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let part = if distribute { lines[i] } else { clip.as_str() };
            Op::replace(s.range(), part, part.chars().count())
        })
        .collect();
    Plan::from_ops(ops, sels.primary_index(), EditKind::Other)
}

#[cfg(test)]
mod tests {
    use super::*;

    // applies a plan and returns the text with `|` marking cursors
    fn apply(text: &mut Text, plan: &Plan) -> SelectionSet {
        for (range, new) in plan.edits.iter().rev() {
            text.replace(range.clone(), new);
        }
        plan.selections.clone()
    }

    fn render(text: &Text, sels: &SelectionSet) -> String {
        let mut out = text.text_for_range(0..text.len());
        let mut marks: Vec<usize> = sels.items().iter().map(|s| s.head).collect();
        marks.sort_unstable_by(|a, b| b.cmp(a));
        for m in marks {
            let at = out.char_indices().nth(m).map_or(out.len(), |(i, _)| i);
            out.insert(at, '|');
        }
        out
    }

    fn setup(s: &str) -> (Text, SelectionSet) {
        let mut chars = Vec::new();
        let mut sels = Vec::new();
        for c in s.chars() {
            if c == '|' {
                sels.push(Selection::cursor(chars.len()));
            } else {
                chars.push(c);
            }
        }
        let text = Text::with_text(&chars.into_iter().collect::<String>());
        (text, SelectionSet::from_vec(sels, 0))
    }

    fn typed(src: &str, input: &str) -> String {
        let (mut text, sels) = setup(src);
        let plan = insert(&text, &sels, input, true);
        let after = apply(&mut text, &plan);
        render(&text, &after)
    }

    #[test]
    fn multi_cursor_typing_adjusts_each_cursor() {
        assert_eq!(typed("a|b|c|", "xy"), "axy|bxy|cxy|");
    }

    #[test]
    fn replacing_selection() {
        let mut text = Text::with_text("hello world");
        let sels = SelectionSet::from_vec(vec![Selection::new(0, 5), Selection::new(6, 11)], 0);
        let plan = insert(&text, &sels, "X", true);
        let after = apply(&mut text, &plan);
        assert_eq!(render(&text, &after), "X| X|");
    }

    #[test]
    fn auto_close_pairs() {
        assert_eq!(typed("|", "("), "(|)");
        assert_eq!(typed("|", "\""), "\"|\"");
        // not before a word char
        assert_eq!(typed("|abc", "("), "(|abc");
        // quotes inside words stay single
        assert_eq!(typed("don|", "'"), "don'|");
        // no pair after the same quote
        assert_eq!(typed("\"|\"", "\""), "\"\"|");
    }

    #[test]
    fn typing_over_closer() {
        assert_eq!(typed("(|)", ")"), "()|");
        assert_eq!(typed("[a|]", "]"), "[a]|");
        assert_eq!(typed("a|b", ")"), "a)|b");
    }

    #[test]
    fn wrap_selection_in_pair() {
        let mut text = Text::with_text("abc");
        let sels = SelectionSet::single(Selection::new(0, 3));
        let plan = insert(&text, &sels, "(", true);
        let after = apply(&mut text, &plan);
        assert_eq!(text.text_for_range(0..text.len()), "(abc)");
        assert_eq!(after.primary().range(), 1..4);
    }

    #[test]
    fn backspace_empty_pair_and_plain() {
        let (mut text, sels) = setup("(|)");
        let plan = delete_back(&text, &sels, Unit::Char);
        apply(&mut text, &plan);
        assert_eq!(text.text_for_range(0..text.len()), "");
        let (mut text, sels) = setup("ab|c");
        let plan = delete_back(&text, &sels, Unit::Char);
        let after = apply(&mut text, &plan);
        assert_eq!(render(&text, &after), "a|c");
    }

    #[test]
    fn backspace_joins_lines_and_handles_crlf() {
        let (mut text, sels) = setup("a\r\n|b");
        let plan = delete_back(&text, &sels, Unit::Char);
        let after = apply(&mut text, &plan);
        assert_eq!(render(&text, &after), "a|b");
    }

    #[test]
    fn overlapping_word_deletes_merge() {
        let (mut text, sels) = setup("ab cd|ef|");
        let plan = delete_back(&text, &sels, Unit::Word);
        let after = apply(&mut text, &plan);
        assert_eq!(text.text_for_range(0..text.len()), "ab ");
        assert_eq!(after.len(), 1);
    }

    #[test]
    fn newline_keeps_indent() {
        let (mut text, sels) = setup("  ab|");
        let plan = newline(&text, &sels);
        let after = apply(&mut text, &plan);
        assert_eq!(render(&text, &after), "  ab\n  |");
    }

    #[test]
    fn indent_and_outdent_lines() {
        let mut text = Text::with_text("a\n\nb");
        let sels = SelectionSet::single(Selection::new(0, 4));
        let plan = indent(&text, &sels, false);
        apply(&mut text, &plan);
        assert_eq!(text.text_for_range(0..text.len()), "    a\n\n    b");
        let sels = SelectionSet::single(Selection::new(0, 10));
        let plan = indent(&text, &sels, true);
        apply(&mut text, &plan);
        assert_eq!(text.text_for_range(0..text.len()), "a\n\nb");
    }

    #[test]
    fn copy_and_cut_whole_lines_for_bare_cursors() {
        let (text, sels) = setup("ab|\ncd\n");
        assert_eq!(copy_text(&text, &sels), "ab\n");
        let (mut text, sels) = setup("ab|\ncd|\nef");
        assert_eq!(copy_text(&text, &sels), "ab\ncd\n");
        let plan = cut(&text, &sels);
        apply(&mut text, &plan);
        assert_eq!(text.text_for_range(0..text.len()), "ef");
    }

    #[test]
    fn cut_selection_and_two_cursors_same_line() {
        let mut text = Text::with_text("hello world");
        let sels = SelectionSet::single(Selection::new(0, 6));
        assert_eq!(copy_text(&text, &sels), "hello ");
        let plan = cut(&text, &sels);
        apply(&mut text, &plan);
        assert_eq!(text.text_for_range(0..text.len()), "world");
        let (mut text, sels) = setup("a|b|c\nd");
        let plan = cut(&text, &sels);
        apply(&mut text, &plan);
        assert_eq!(text.text_for_range(0..text.len()), "d");
    }

    #[test]
    fn paste_one_line_per_cursor() {
        let (mut text, sels) = setup("|\n|\n|");
        let plan = paste(&sels, "a\nb\nc\n");
        let after = apply(&mut text, &plan);
        assert_eq!(render(&text, &after), "a|\nb|\nc|");
        // mismatching counts paste everything at every cursor
        let (mut text, sels) = setup("|-|");
        let plan = paste(&sels, "x\ny\nz");
        apply(&mut text, &plan);
        assert_eq!(text.text_for_range(0..text.len()), "x\ny\nz-x\ny\nz");
    }
}
