use std::ops::Range;

use crate::Text;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Other,
}

fn class(c: char) -> Class {
    if c == '\n' || c == '\r' || c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Other
    }
}

pub fn is_word_char(c: char) -> bool {
    class(c) == Class::Word
}

fn is_blank(c: char) -> bool {
    c != '\n' && c != '\r' && c.is_whitespace()
}

// next word boundary to the right: skips blanks then one run of the same class
pub fn word_right(text: &Text, offset: usize) -> usize {
    let len = text.len();
    if offset >= len {
        return len;
    }
    let (line, col) = text.point(offset);
    if col >= text.line_len(line) {
        // at a line end, step over the terminator
        return if line + 1 < text.line_count() {
            text.line_start(line + 1)
        } else {
            len
        };
    }
    let mut at = offset;
    while at < len && text.char_at(at).is_some_and(is_blank) {
        at += 1;
    }
    let Some(first) = text.char_at(at).map(class) else {
        return at;
    };
    if first == Class::Space {
        return at;
    }
    while at < len && text.char_at(at).map(class) == Some(first) {
        at += 1;
    }
    at
}

pub fn word_left(text: &Text, offset: usize) -> usize {
    if offset == 0 {
        return 0;
    }
    let (line, col) = text.point(offset);
    if col == 0 {
        return text.line_end(line - 1);
    }
    let mut at = offset;
    while at > 0 && text.char_at(at - 1).is_some_and(is_blank) {
        at -= 1;
    }
    let Some(first) = (at > 0).then(|| text.char_at(at - 1).map(class)).flatten() else {
        return at;
    };
    if first == Class::Space {
        return at;
    }
    while at > 0 && text.char_at(at - 1).map(class) == Some(first) {
        at -= 1;
    }
    at
}

// word (or run of the same class) around the offset, for double click
pub fn word_range_at(text: &Text, offset: usize) -> Range<usize> {
    let len = text.len();
    let offset = offset.min(len);
    let before = (offset > 0).then(|| text.char_at(offset - 1)).flatten();
    let after = text.char_at(offset);
    let pivot = match (after.map(class), before.map(class)) {
        (Some(Class::Word), _) => Class::Word,
        (_, Some(Class::Word)) => Class::Word,
        (Some(c), _) => c,
        (None, Some(c)) => c,
        (None, None) => return offset..offset,
    };
    let mut start = offset;
    while start > 0 && text.char_at(start - 1).map(class) == Some(pivot) {
        start -= 1;
    }
    let mut end = offset;
    while end < len && text.char_at(end).map(class) == Some(pivot) {
        end += 1;
    }
    start..end
}

// whole line including its terminator
pub fn line_range_at(text: &Text, offset: usize) -> Range<usize> {
    let line = text.point(offset.min(text.len())).0;
    let start = text.line_start(line);
    let end = if line + 1 < text.line_count() {
        text.line_start(line + 1)
    } else {
        text.len()
    };
    start..end
}

// first non blank column, toggling with column 0 like most editors
pub fn smart_home(text: &Text, offset: usize) -> usize {
    let line = text.point(offset).0;
    let start = text.line_start(line);
    let first = start + text.line_chars(line).take_while(|c| is_blank(*c)).count();
    if offset == first { start } else { first }
}

// text of the word under the offset, if any
pub fn word_at(text: &Text, offset: usize) -> Option<Range<usize>> {
    let range = word_range_at(text, offset);
    let is_word = !range.is_empty() && text.char_at(range.start).is_some_and(is_word_char);
    is_word.then_some(range)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Text {
        Text::with_text(s)
    }

    #[test]
    fn word_right_runs() {
        let text = t("foo bar.baz  qux");
        assert_eq!(word_right(&text, 0), 3);
        assert_eq!(word_right(&text, 3), 7);
        assert_eq!(word_right(&text, 7), 8);
        assert_eq!(word_right(&text, 8), 11);
        assert_eq!(word_right(&text, 11), 16);
        assert_eq!(word_right(&text, 16), 16);
    }

    #[test]
    fn word_left_runs() {
        let text = t("foo bar.baz  qux");
        assert_eq!(word_left(&text, 16), 13);
        assert_eq!(word_left(&text, 13), 8);
        assert_eq!(word_left(&text, 8), 7);
        assert_eq!(word_left(&text, 7), 4);
        assert_eq!(word_left(&text, 4), 0);
        assert_eq!(word_left(&text, 0), 0);
    }

    #[test]
    fn words_cross_lines_one_step() {
        let text = t("ab\ncd");
        assert_eq!(word_right(&text, 2), 3);
        assert_eq!(word_left(&text, 3), 2);
        assert_eq!(word_right(&text, 3), 5);
    }

    #[test]
    fn word_ranges() {
        let text = t("foo_1 + bar");
        assert_eq!(word_range_at(&text, 2), 0..5);
        assert_eq!(word_range_at(&text, 5), 0..5);
        assert_eq!(word_range_at(&text, 6), 6..7);
        assert_eq!(word_at(&text, 6), None);
        assert_eq!(word_at(&text, 9), Some(8..11));
    }

    #[test]
    fn line_ranges() {
        let text = t("ab\ncd\nef");
        assert_eq!(line_range_at(&text, 1), 0..3);
        assert_eq!(line_range_at(&text, 4), 3..6);
        assert_eq!(line_range_at(&text, 7), 6..8);
    }

    #[test]
    fn smart_home_toggles() {
        let text = t("    foo");
        assert_eq!(smart_home(&text, 7), 4);
        assert_eq!(smart_home(&text, 4), 0);
        assert_eq!(smart_home(&text, 0), 4);
    }
}
