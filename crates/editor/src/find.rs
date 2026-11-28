use std::ops::Range;

use regex::{NoExpand, Regex, RegexBuilder};

use crate::Text;

const MAX_MATCHES: usize = 200_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

// None for an empty or invalid pattern
pub fn build(query: &str, options: SearchOptions) -> Option<Regex> {
    if query.is_empty() {
        return None;
    }
    let mut pattern = if options.regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    if options.whole_word {
        pattern = format!(r"\b(?:{pattern})\b");
    }
    RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .multi_line(true)
        .build()
        .ok()
}

// non empty matches as char ranges, ascending
pub fn find_all(text: &Text, re: &Regex) -> Vec<Range<usize>> {
    let haystack = text.text_for_range(0..text.len());
    let mut out = Vec::new();
    // chars are counted incrementally, matches come in order
    let mut byte = 0;
    let mut chars = 0;
    for m in re.find_iter(&haystack) {
        if m.is_empty() {
            continue;
        }
        chars += haystack[byte..m.start()].chars().count();
        let len = m.as_str().chars().count();
        out.push(chars..chars + len);
        chars += len;
        byte = m.end();
        if out.len() >= MAX_MATCHES {
            break;
        }
    }
    out
}

// replacement text for one match, expanding `$1` style groups in regex mode
pub fn replacement(re: &Regex, matched: &str, with: &str, options: SearchOptions) -> String {
    if options.regex {
        re.replace(matched, with).into_owned()
    } else {
        re.replace(matched, NoExpand(with)).into_owned()
    }
}

#[derive(Default)]
pub struct Matches {
    pub ranges: Vec<Range<usize>>,
}

impl Matches {
    // index of the first match starting at or after the offset, wrapping around
    pub fn next_from(&self, offset: usize) -> Option<usize> {
        if self.ranges.is_empty() {
            return None;
        }
        let ix = self.ranges.partition_point(|r| r.start < offset);
        Some(if ix == self.ranges.len() { 0 } else { ix })
    }

    // index of the last match ending at or before the offset, wrapping around
    pub fn prev_from(&self, offset: usize) -> Option<usize> {
        if self.ranges.is_empty() {
            return None;
        }
        let ix = self.ranges.partition_point(|r| r.end <= offset);
        Some(if ix == 0 {
            self.ranges.len() - 1
        } else {
            ix - 1
        })
    }

    // indices of the matches intersecting the range
    pub fn indices_in(&self, range: Range<usize>) -> Range<usize> {
        let from = self.ranges.partition_point(|r| r.end <= range.start);
        let to = self.ranges.partition_point(|r| r.start < range.end);
        from..to.max(from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(src: &str, query: &str, options: SearchOptions) -> Vec<Range<usize>> {
        let text = Text::with_text(src);
        find_all(&text, &build(query, options).unwrap())
    }

    #[test]
    fn literal_case_insensitive_by_default() {
        let o = SearchOptions::default();
        assert_eq!(all("Foo foo FOO", "foo", o), vec![0..3, 4..7, 8..11]);
        let o = SearchOptions {
            case_sensitive: true,
            ..o
        };
        assert_eq!(all("Foo foo FOO", "foo", o), vec![4..7]);
    }

    #[test]
    fn literal_escapes_regex_chars() {
        assert_eq!(all("a.b axb", "a.b", SearchOptions::default()), vec![0..3]);
    }

    #[test]
    fn whole_word() {
        let o = SearchOptions {
            whole_word: true,
            ..Default::default()
        };
        assert_eq!(all("cat concat cat_x cat", "cat", o), vec![0..3, 17..20]);
    }

    #[test]
    fn regex_mode_and_invalid_pattern() {
        let o = SearchOptions {
            regex: true,
            ..Default::default()
        };
        assert_eq!(all("a1 b22", r"\d+", o), vec![1..2, 4..6]);
        assert_eq!(all("x\ny", "^y", o), vec![2..3]);
        assert!(build("(", o).is_none());
        assert!(build("", o).is_none());
    }

    #[test]
    fn char_offsets_with_multibyte_text() {
        assert_eq!(all("héé x héé", "x", SearchOptions::default()), vec![4..5]);
    }

    #[test]
    fn replacement_groups() {
        let o = SearchOptions {
            regex: true,
            ..Default::default()
        };
        let re = build(r"(\w)(\d)", o).unwrap();
        assert_eq!(replacement(&re, "a1", "$2$1", o), "1a");
        let lit = SearchOptions::default();
        let re = build("a", lit).unwrap();
        assert_eq!(replacement(&re, "a", "$1", lit), "$1");
    }

    #[test]
    fn navigation_wraps() {
        let m = Matches {
            ranges: vec![2..4, 10..12],
        };
        assert_eq!(m.next_from(0), Some(0));
        assert_eq!(m.next_from(5), Some(1));
        assert_eq!(m.next_from(11), Some(0));
        assert_eq!(m.prev_from(12), Some(1));
        assert_eq!(m.prev_from(9), Some(0));
        assert_eq!(m.prev_from(1), Some(1));
        assert_eq!(m.indices_in(3..11), 0..2);
        assert_eq!(m.indices_in(4..10), 1..1);
    }
}
