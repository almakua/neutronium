use std::ops::Range;

use regex::Regex;

// non empty matches as char ranges, ascending, capped at `max`
pub fn match_ranges(text: &str, re: &Regex, max: usize) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut byte = 0;
    let mut chars = 0;
    for m in re.find_iter(text) {
        if m.is_empty() {
            continue;
        }
        chars += text[byte..m.start()].chars().count();
        let len = m.as_str().chars().count();
        out.push(chars..chars + len);
        chars += len;
        byte = m.end();
        if out.len() >= max {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_ranges_with_unicode() {
        let re = Regex::new("ab").unwrap();
        assert_eq!(match_ranges("\u{e8}ab ab", &re, 10), vec![1..3, 4..6]);
    }

    #[test]
    fn cap_and_empty_matches() {
        let re = Regex::new("a*").unwrap();
        assert_eq!(match_ranges("baab", &re, 10), vec![1..3]);
        let re = Regex::new("a").unwrap();
        assert_eq!(match_ranges("aaaa", &re, 2).len(), 2);
    }
}
