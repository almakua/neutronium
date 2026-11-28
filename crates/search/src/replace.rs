use std::ops::Range;

use regex::Regex;

use crate::grep::{Query, build_regex};

// one replacement: a byte range of the text and what takes its place
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub new: String,
}

// replaces what a search query matches, line by line like the search itself
pub struct Replacer {
    regex: Regex,
    with: String,
    // capture groups like `$1` only mean something in regex mode
    expand: bool,
}

impl Replacer {
    pub fn new(query: &Query, with: &str) -> Result<Self, String> {
        Ok(Self {
            regex: build_regex(query)?,
            with: if query.regex {
                braced_numbers(with)
            } else {
                with.to_string()
            },
            expand: query.regex,
        })
    }

    fn replacement(&self, caps: &regex::Captures) -> String {
        if self.expand {
            let mut out = String::new();
            caps.expand(&self.with, &mut out);
            out
        } else {
            self.with.clone()
        }
    }

    // the text that replaces the match at `range` of `line`, for previews
    pub fn preview(&self, line: &str, range: Range<usize>) -> String {
        match self.regex.captures_at(line, range.start) {
            Some(caps) if caps.get(0).is_some_and(|m| m.range() == range) => {
                self.replacement(&caps)
            }
            _ => self.with.clone(),
        }
    }

    // every edit for a whole text, ascending and not overlapping
    pub fn edits(&self, text: &str) -> Vec<Edit> {
        let mut out = Vec::new();
        let mut at = 0;
        for line in text.split_inclusive('\n') {
            let body = line.strip_suffix('\n').unwrap_or(line);
            let body = body.strip_suffix('\r').unwrap_or(body);
            for caps in self.regex.captures_iter(body) {
                let Some(m) = caps.get(0).filter(|m| !m.is_empty()) else {
                    continue;
                };
                out.push(Edit {
                    range: at + m.start()..at + m.end(),
                    new: self.replacement(&caps),
                });
            }
            at += line.len();
        }
        out
    }

    // the text with every match replaced, and how many there were
    pub fn apply(&self, text: &str) -> (String, usize) {
        let edits = self.edits(text);
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for edit in &edits {
            out.push_str(&text[last..edit.range.start]);
            out.push_str(&edit.new);
            last = edit.range.end;
        }
        out.push_str(&text[last..]);
        (out, edits.len())
    }
}

// `$1_x` means group 1 followed by `_x`, the regex crate would read a group named `1_x`
fn braced_numbers(with: &str) -> String {
    let mut out = String::with_capacity(with.len() + 4);
    let mut chars = with.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c != '$' {
            continue;
        }
        match chars.peek() {
            Some('$') => out.extend(chars.next()),
            Some(d) if d.is_ascii_digit() => {
                let mut digits = String::new();
                while let Some(d) = chars.next_if(char::is_ascii_digit) {
                    digits.push(d);
                }
                out.push_str(&format!("{{{digits}}}"));
            }
            _ => {}
        }
    }
    out
}

// the same edits with char offsets, what an editor buffer works in
pub fn char_edits(text: &str, edits: &[Edit]) -> Vec<(Range<usize>, String)> {
    let mut out = Vec::with_capacity(edits.len());
    let (mut byte, mut chars) = (0, 0);
    for edit in edits {
        chars += text[byte..edit.range.start].chars().count();
        let len = text[edit.range.clone()].chars().count();
        out.push((chars..chars + len, edit.new.clone()));
        chars += len;
        byte = edit.range.end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(pattern: &str, regex: bool) -> Query {
        Query {
            pattern: pattern.into(),
            regex,
            case_sensitive: true,
            ..Default::default()
        }
    }

    #[test]
    fn literal_replace_ignores_dollars() {
        let r = Replacer::new(&query("a.b", false), "$1").unwrap();
        assert_eq!(r.apply("a.b axb a.b"), ("$1 axb $1".to_string(), 2));
    }

    #[test]
    fn regex_groups_expand() {
        let r = Replacer::new(&query(r"(\w+)@(\w+)", true), "$2:$1").unwrap();
        assert_eq!(r.apply("bob@host x@y"), ("host:bob y:x".to_string(), 2));
        let named = Replacer::new(&query(r"(?P<k>\d+)px", true), "${k}rem").unwrap();
        assert_eq!(named.apply("10px"), ("10rem".to_string(), 1));
    }

    #[test]
    fn group_numbers_end_at_the_first_non_digit() {
        let r = Replacer::new(&query(r"(a)(b)", true), "$2_$1x $$1 ${1}").unwrap();
        assert_eq!(r.apply("ab"), ("b_ax $1 a".to_string(), 1));
        assert_eq!(braced_numbers("$1$2 $name $"), "${1}${2} $name $");
    }

    #[test]
    fn replaces_line_by_line() {
        // `\s+` must not eat the newline and join lines
        let r = Replacer::new(&query(r"\s+$", true), "").unwrap();
        assert_eq!(r.apply("a  \r\nb\t\nc"), ("a\r\nb\nc".to_string(), 2));
        let r = Replacer::new(&query("^", true), "> ").unwrap();
        // empty matches are not replaced
        assert_eq!(r.apply("a\nb").1, 0);
    }

    #[test]
    fn preview_uses_the_captures_of_that_match() {
        let r = Replacer::new(&query(r"(\d)(\d)", true), "$2$1").unwrap();
        let line = "x 12 34";
        assert_eq!(r.preview(line, 2..4), "21");
        assert_eq!(r.preview(line, 5..7), "43");
    }

    #[test]
    fn whole_word_and_case() {
        let q = Query {
            pattern: "cat".into(),
            whole_word: true,
            ..Default::default()
        };
        let r = Replacer::new(&q, "dog").unwrap();
        assert_eq!(r.apply("Cat cats cat"), ("dog cats dog".to_string(), 2));
    }

    #[test]
    fn char_offsets_follow_multibyte_text() {
        let text = "é a\né a";
        let r = Replacer::new(&query("a", false), "bb").unwrap();
        let edits = r.edits(text);
        let chars = char_edits(text, &edits);
        assert_eq!(
            chars,
            vec![(2..3, "bb".to_string()), (6..7, "bb".to_string())]
        );
    }

    #[test]
    fn bad_pattern_is_an_error() {
        assert!(Replacer::new(&query("(", true), "x").is_err());
        assert!(Replacer::new(&query("", false), "x").is_err());
    }
}
