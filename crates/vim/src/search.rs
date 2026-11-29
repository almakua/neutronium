use regex::{Regex, RegexBuilder};

use crate::doc::Doc;

// what a vim pattern becomes for the regex crate, plus a forced case choice from `\c` or `\C`
pub fn translate(pattern: &str) -> (String, Option<bool>) {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut ignore = None;
    // 0 very nomagic, 1 nomagic (treated as magic), 2 magic, 3 very magic
    let mut magic = 2;
    let mut i = 0;
    let mut at_start = true;
    let mut in_brace = false;
    while i < chars.len() {
        let c = chars[i];
        let first = at_start;
        at_start = false;
        if c == '\\' && i + 1 < chars.len() {
            let n = chars[i + 1];
            i += 2;
            match n {
                'c' => ignore = Some(true),
                'C' => ignore = Some(false),
                'v' => magic = 3,
                'm' | 'M' => magic = 2,
                'V' => magic = 0,
                '<' | '>' => out.push_str("\\b"),
                'n' => out.push_str("\\n"),
                't' => out.push_str("\\t"),
                'e' => out.push_str("\\x1b"),
                's' | 'S' | 'd' | 'D' | 'w' | 'W' => {
                    out.push('\\');
                    out.push(n);
                }
                'a' => out.push_str("[A-Za-z]"),
                'l' => out.push_str("[a-z]"),
                'u' => out.push_str("[A-Z]"),
                'x' => out.push_str("[0-9A-Fa-f]"),
                'z' => {
                    // \zs and \ze are not supported, skip them
                    if i < chars.len() {
                        i += 1;
                    }
                }
                '/' => out.push('/'),
                '(' | '|' | '{' if magic == 2 => {
                    out.push(n);
                    at_start = n != '{';
                    in_brace = n == '{';
                }
                ')' | '}' | '+' | '?' | '=' if magic == 2 => {
                    out.push(if n == '=' { '?' } else { n });
                    in_brace = false;
                }
                '.' | '*' | '[' | ']' | '^' | '$' | '~' | '\\' | '(' | ')' | '|' | '+' | '?'
                | '{' | '}' => {
                    out.push('\\');
                    out.push(n);
                }
                other => {
                    if other.is_ascii_digit() {
                        // backreferences are not available, keep them literal
                        out.push(other);
                    } else {
                        out.push_str(&regex::escape(&other.to_string()));
                    }
                }
            }
            continue;
        }
        i += 1;
        match c {
            '[' => {
                // a bracket class is copied as it is up to its closing bracket
                let mut j = i;
                if j < chars.len() && chars[j] == '^' {
                    j += 1;
                }
                if j < chars.len() && chars[j] == ']' {
                    j += 1;
                }
                while j < chars.len() && chars[j] != ']' {
                    if chars[j] == '\\' {
                        j += 1;
                    }
                    j += 1;
                }
                if j < chars.len() {
                    out.push('[');
                    for &ch in &chars[i..j] {
                        if ch == '[' {
                            out.push_str("\\[");
                        } else {
                            out.push(ch);
                        }
                    }
                    out.push(']');
                    i = j + 1;
                } else {
                    out.push_str("\\[");
                }
            }
            '}' if in_brace => {
                out.push('}');
                in_brace = false;
            }
            '(' | ')' | '|' | '+' | '?' | '{' | '}' if magic == 2 || magic == 0 => {
                out.push('\\');
                out.push(c);
            }
            '<' | '>' if magic == 3 => out.push_str("\\b"),
            '=' if magic == 3 => out.push('?'),
            '^' => {
                let anchor = magic == 3 || first || matches!(out.chars().last(), Some('(' | '|'));
                if anchor && magic != 0 {
                    out.push('^');
                } else {
                    out.push_str("\\^");
                }
            }
            '$' => {
                let rest: String = chars[i..].iter().collect();
                let anchor = magic == 3
                    || rest.is_empty()
                    || rest.starts_with("\\)")
                    || rest.starts_with("\\|")
                    || rest.starts_with('|')
                    || rest.starts_with(')');
                if anchor && magic != 0 {
                    out.push('$');
                } else {
                    out.push_str("\\$");
                }
            }
            '.' | '*' if magic == 0 => {
                out.push('\\');
                out.push(c);
            }
            other => out.push(other),
        }
    }
    (out, ignore)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaseOpts {
    pub ignore: bool,
    pub smart: bool,
}

// the compiled pattern and the source text the editor can highlight with
pub fn compile(pattern: &str, case: CaseOpts) -> Option<Regex> {
    compile_forced(pattern, case, None)
}

// like `compile` with the `i` and `I` flags of a substitute overriding the options
pub fn compile_forced(pattern: &str, case: CaseOpts, force: Option<bool>) -> Option<Regex> {
    if pattern.is_empty() {
        return None;
    }
    let (translated, forced) = translate(pattern);
    let has_upper = pattern.chars().any(|c| c.is_uppercase());
    let ignore = forced
        .or(force)
        .unwrap_or(case.ignore && !(case.smart && has_upper));
    RegexBuilder::new(&translated)
        .case_insensitive(ignore)
        .multi_line(true)
        .build()
        .ok()
}

// the pattern as one regex source with the case flag inline
pub fn highlight_source(pattern: &str, case: CaseOpts) -> Option<String> {
    let (translated, forced) = translate(pattern);
    let has_upper = pattern.chars().any(|c| c.is_uppercase());
    let ignore = forced.unwrap_or(case.ignore && !(case.smart && has_upper));
    let source = format!("(?m){}{translated}", if ignore { "(?i)" } else { "" });
    Regex::new(&source).ok().map(|_| source)
}

pub struct Haystack {
    pub text: String,
}

impl Haystack {
    pub fn new(doc: &Doc) -> Self {
        Self {
            text: doc.slice(0..doc.len()),
        }
    }
}

// start of the next match, `count` times, wrapping around the end of the text
pub fn find(doc: &Doc, re: &Regex, from: usize, forward: bool, count: usize) -> Option<usize> {
    let hay = Haystack::new(doc);
    let mut pos = from;
    let mut result = None;
    for _ in 0..count.max(1) {
        let found = if forward {
            next_match(doc, &hay, re, pos)
        } else {
            prev_match(doc, &hay, re, pos)
        }?;
        pos = found;
        result = Some(found);
    }
    result
}

fn next_match(doc: &Doc, hay: &Haystack, re: &Regex, pos: usize) -> Option<usize> {
    let start_byte = doc.rope.char_to_byte((pos + 1).min(doc.len()));
    let hit = re
        .find_at(&hay.text, start_byte)
        .or_else(|| re.find(&hay.text))?;
    Some(doc.rope.byte_to_char(hit.start()))
}

fn prev_match(doc: &Doc, hay: &Haystack, re: &Regex, pos: usize) -> Option<usize> {
    let limit = doc.rope.char_to_byte(pos.min(doc.len()));
    let mut before = None;
    let mut last = None;
    for m in re.find_iter(&hay.text) {
        if m.start() < limit {
            before = Some(m.start());
        }
        last = Some(m.start());
    }
    Some(doc.rope.byte_to_char(before.or(last)?))
}

// every match as char ranges, empty ones skipped, capped
pub fn all_matches(doc: &Doc, re: &Regex, cap: usize) -> Vec<std::ops::Range<usize>> {
    let hay = Haystack::new(doc);
    let mut out = Vec::new();
    let mut byte = 0;
    let mut chars = 0;
    for m in re.find_iter(&hay.text) {
        if m.is_empty() {
            continue;
        }
        chars += hay.text[byte..m.start()].chars().count();
        let len = m.as_str().chars().count();
        out.push(chars..chars + len);
        chars += len;
        byte = m.end();
        if out.len() >= cap {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn re(p: &str) -> Regex {
        compile(p, CaseOpts::default()).unwrap()
    }

    #[test]
    fn magic_escapes() {
        assert!(re(r"foo\(bar\)\+").is_match("foobarbar"));
        assert!(re("a(b)").is_match("a(b)"));
        assert!(re(r"a\|b").is_match("b"));
        assert!(re("a+").is_match("a+"));
        assert!(!re("a+").is_match("aa"));
        assert!(re(r"x\{2}").is_match("xx"));
        assert!(re(r"\<fo").is_match("a fo"));
    }

    #[test]
    fn anchors_and_very_magic() {
        assert!(re("^ab$").is_match("ab"));
        assert!(re("a^b").is_match("a^b"));
        assert!(re("a$b").is_match("a$b"));
        assert!(re(r"\v(a|b)+c").is_match("abc"));
    }

    #[test]
    fn case_options() {
        let c = CaseOpts {
            ignore: true,
            smart: true,
        };
        assert!(compile("foo", c).unwrap().is_match("FOO"));
        assert!(!compile("Foo", c).unwrap().is_match("foo"));
        assert!(
            compile(r"foo\c", CaseOpts::default())
                .unwrap()
                .is_match("FOO")
        );
        assert!(!compile(r"foo\C", c).unwrap().is_match("FOO"));
    }

    #[test]
    fn classes_pass_through() {
        assert!(re("[a-c]x").is_match("bx"));
        assert!(re(r"\d\+").is_match("12"));
    }

    #[test]
    fn find_wraps() {
        let d = Doc::of("foo bar foo");
        let r = re("foo");
        assert_eq!(find(&d, &r, 0, true, 1), Some(8));
        assert_eq!(find(&d, &r, 8, true, 1), Some(0));
        assert_eq!(find(&d, &r, 8, false, 1), Some(0));
        assert_eq!(find(&d, &r, 0, false, 1), Some(8));
    }
}
