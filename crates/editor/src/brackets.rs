use crate::Text;

const BRACKETS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
const QUOTES: [char; 2] = ['"', '\''];
// how far a match is searched for, in chars
const SCAN_LIMIT: usize = 50_000;

// closing char typed after an opening one
pub fn auto_closer(open: char) -> Option<char> {
    BRACKETS
        .iter()
        .find(|(o, _)| *o == open)
        .map(|(_, c)| *c)
        .or_else(|| QUOTES.contains(&open).then_some(open))
}

pub fn is_quote(c: char) -> bool {
    QUOTES.contains(&c)
}

pub fn is_closer(c: char) -> bool {
    BRACKETS.iter().any(|(_, close)| *close == c)
}

// (bracket next to the cursor, its partner); `literal` tells strings and comments apart
pub fn matching_bracket(
    text: &Text,
    cursor: usize,
    literal: &dyn Fn(usize) -> bool,
) -> Option<(usize, usize)> {
    let candidates = [cursor.checked_sub(1), Some(cursor)];
    for at in candidates.into_iter().flatten() {
        let Some(c) = text.char_at(at) else { continue };
        if let Some(&(open, close)) = BRACKETS.iter().find(|(o, cl)| *o == c || *cl == c) {
            let forward = c == open;
            if let Some(partner) = scan(text, at, open, close, forward, literal) {
                return Some((at, partner));
            }
        }
    }
    None
}

fn scan(
    text: &Text,
    at: usize,
    open: char,
    close: char,
    forward: bool,
    literal: &dyn Fn(usize) -> bool,
) -> Option<usize> {
    let origin_literal = literal(at);
    let mut depth = 0usize;
    let mut check = |pos: usize, c: char| -> bool {
        if c != open && c != close || literal(pos) != origin_literal {
            return false;
        }
        if (c == open) == forward {
            depth += 1;
            false
        } else if depth == 0 {
            true
        } else {
            depth -= 1;
            false
        }
    };
    if forward {
        let end = (at + 1 + SCAN_LIMIT).min(text.len());
        for (i, c) in text.chars_in(at + 1..end).enumerate() {
            if check(at + 1 + i, c) {
                return Some(at + 1 + i);
            }
        }
    } else {
        let start = at.saturating_sub(SCAN_LIMIT);
        for (i, c) in text
            .chars_in(start..at)
            .enumerate()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            if check(start + i, c) {
                return Some(start + i);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(src: &str, cursor: usize) -> Option<(usize, usize)> {
        matching_bracket(&Text::with_text(src), cursor, &|_| false)
    }

    #[test]
    fn matches_forward_and_backward() {
        assert_eq!(find("a(b(c)d)e", 1), Some((1, 7)));
        assert_eq!(find("a(b(c)d)e", 2), Some((1, 7)));
        assert_eq!(find("a(b(c)d)e", 8), Some((7, 1)));
        assert_eq!(find("a(b(c)d)e", 6), Some((5, 3)));
    }

    #[test]
    fn mixed_kinds_do_not_interfere() {
        assert_eq!(find("{[}]}", 0), Some((0, 2)));
        assert_eq!(find("(]", 0), None);
    }

    #[test]
    fn no_bracket_no_match() {
        assert_eq!(find("abc", 1), None);
        assert_eq!(find("(abc", 0), None);
    }

    #[test]
    fn skips_literals_unless_inside_one() {
        // brackets inside the string at 3..6 are ignored from outside
        let text = Text::with_text("(\")\" )");
        let literal = |p: usize| (1..4).contains(&p);
        assert_eq!(matching_bracket(&text, 0, &literal), Some((0, 5)));
        // from inside the literal only literal brackets count
        let text = Text::with_text("\"(a)\"");
        let literal = |p: usize| p < 5;
        assert_eq!(matching_bracket(&text, 1, &literal), Some((1, 3)));
    }

    #[test]
    fn closers() {
        assert_eq!(auto_closer('('), Some(')'));
        assert_eq!(auto_closer('"'), Some('"'));
        assert_eq!(auto_closer('a'), None);
    }
}
