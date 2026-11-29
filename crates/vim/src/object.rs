use std::ops::Range;

use regex::Regex;

use crate::{
    doc::{Class, Doc, class},
    motion::{enclosing_pair, is_blank_line, sentence_back, sentence_fwd},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Object {
    Word(bool),
    Sentence,
    Paragraph,
    Quote(char),
    Pair(char, char),
    Tag,
    Arg,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub range: Range<usize>,
    pub linewise: bool,
}

fn found(range: Range<usize>) -> Option<Found> {
    Some(Found {
        range,
        linewise: false,
    })
}

// the object a key stands for after `i` or `a`
pub fn from_key(c: char) -> Option<Object> {
    Some(match c {
        'w' => Object::Word(false),
        'W' => Object::Word(true),
        's' => Object::Sentence,
        'p' => Object::Paragraph,
        '"' | '\'' | '`' => Object::Quote(c),
        '(' | ')' | 'b' => Object::Pair('(', ')'),
        '[' | ']' => Object::Pair('[', ']'),
        '{' | '}' | 'B' => Object::Pair('{', '}'),
        '<' | '>' => Object::Pair('<', '>'),
        't' => Object::Tag,
        'a' => Object::Arg,
        _ => return None,
    })
}

pub fn select(doc: &Doc, obj: &Object, around: bool, pos: usize, count: usize) -> Option<Found> {
    let count = count.max(1);
    match obj {
        Object::Word(big) => word(doc, pos, *big, around, count),
        Object::Sentence => sentence(doc, pos, around),
        Object::Paragraph => paragraph(doc, pos, around, count),
        Object::Quote(q) => quote(doc, pos, *q, around, count),
        Object::Pair(o, c) => pair(doc, pos, *o, *c, around, count),
        Object::Tag => tag(doc, pos, around, count),
        Object::Arg => arg(doc, pos, around),
    }
}

// run of same class chars around `pos` on its line
fn run_at(doc: &Doc, pos: usize, big: bool) -> Range<usize> {
    let line = doc.line_of(pos);
    let (start, end) = (doc.line_start(line), doc.line_end(line));
    if pos >= end {
        return pos..pos;
    }
    let cls = class(doc.char_at(pos).unwrap_or(' '), big);
    let mut a = pos;
    while a > start && class(doc.char_at(a - 1).unwrap_or(' '), big) == cls {
        a -= 1;
    }
    let mut b = pos + 1;
    while b < end && class(doc.char_at(b).unwrap_or(' '), big) == cls {
        b += 1;
    }
    a..b
}

fn word(doc: &Doc, pos: usize, big: bool, around: bool, count: usize) -> Option<Found> {
    let line = doc.line_of(pos);
    let line_end = doc.line_end(line);
    let line_start = doc.line_start(line);
    if pos >= line_end {
        return found(pos..pos);
    }
    let first = run_at(doc, pos, big);
    let start = first.start;
    let mut end = first.end;
    let on_blank = class(doc.char_at(pos)?, big) == Class::Blank;
    if !around {
        for _ in 1..count {
            if end >= line_end {
                break;
            }
            end = run_at(doc, end, big).end;
        }
        return found(start..end);
    }
    let mut start = start;
    if on_blank {
        // blanks then the word that follows
        if end < line_end {
            end = run_at(doc, end, big).end;
        }
        for _ in 1..count {
            if end >= line_end {
                break;
            }
            end = run_at(doc, end, big).end;
            if end < line_end {
                end = run_at(doc, end, big).end;
            }
        }
        return found(start..end);
    }
    let mut had_trailing = false;
    for i in 0..count {
        if i > 0 {
            if end >= line_end {
                break;
            }
            end = run_at(doc, end, big).end;
        }
        if end < line_end && class(doc.char_at(end)?, big) == Class::Blank {
            end = run_at(doc, end, big).end;
            had_trailing = true;
        } else {
            had_trailing = false;
        }
    }
    if !had_trailing {
        // no blanks after the word, take the ones before it
        while start > line_start && class(doc.char_at(start - 1)?, big) == Class::Blank {
            start -= 1;
        }
    }
    found(start..end)
}

fn sentence(doc: &Doc, pos: usize, around: bool) -> Option<Found> {
    let start = sentence_back(doc, pos + 1).min(pos);
    let end = sentence_fwd(doc, pos).max(start);
    let mut inner_end = end;
    while inner_end > start && doc.char_at(inner_end - 1).is_some_and(char::is_whitespace) {
        inner_end -= 1;
    }
    if !around {
        return found(start..inner_end);
    }
    if inner_end == end {
        let mut s = start;
        while s > 0 && matches!(doc.char_at(s - 1), Some(' ' | '\t')) {
            s -= 1;
        }
        return found(s..end);
    }
    found(start..end)
}

fn paragraph(doc: &Doc, pos: usize, around: bool, count: usize) -> Option<Found> {
    let last = doc.last_line();
    let mut first = doc.line_of(pos).min(last);
    let blank = is_blank_line(doc, first);
    while first > 0 && is_blank_line(doc, first - 1) == blank {
        first -= 1;
    }
    let run = |from: usize, kind: bool| {
        let mut at = from;
        while at <= last && is_blank_line(doc, at) == kind {
            at += 1;
        }
        at
    };
    let mut end = first;
    let mut kind = blank;
    let mut companion = true;
    for i in 0..count {
        if end > last {
            if i == 0 {
                return None;
            }
            break;
        }
        end = run(end, kind);
        companion = false;
        if around {
            let next = run(end, !kind);
            companion = next > end;
            end = next;
        }
        kind = if around { blank } else { !kind };
    }
    let mut start = first;
    if around && !blank && !companion {
        while start > 0 && is_blank_line(doc, start - 1) {
            start -= 1;
        }
    }
    Some(Found {
        range: doc.line_start(start)..doc.next_line_start(end - 1),
        linewise: true,
    })
}

fn quote(doc: &Doc, pos: usize, q: char, around: bool, count: usize) -> Option<Found> {
    let line = doc.line_of(pos);
    let start = doc.line_start(line);
    let chars: Vec<char> = doc.line_chars(line).collect();
    let mut quotes = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' {
            i += 2;
            continue;
        }
        if chars[i] == q {
            quotes.push(i);
        }
        i += 1;
    }
    let col = pos - start;
    let mut chosen = None;
    for pair in quotes.chunks(2) {
        if let [a, b] = pair {
            if *a <= col && col <= *b {
                chosen = Some((*a, *b));
                break;
            }
            if *a > col && chosen.is_none() {
                chosen = Some((*a, *b));
                break;
            }
        }
    }
    let (a, b) = chosen?;
    if !around && count < 2 {
        return found(start + a + 1..start + b);
    }
    let (mut s, mut e) = (a, b + 1);
    if count < 2 {
        if chars.get(e).is_some_and(|c| c.is_whitespace()) {
            while chars.get(e).is_some_and(|c| *c == ' ' || *c == '\t') {
                e += 1;
            }
        } else {
            while s > 0 && matches!(chars[s - 1], ' ' | '\t') {
                s -= 1;
            }
        }
    }
    found(start + s..start + e)
}

fn pair(
    doc: &Doc,
    pos: usize,
    open: char,
    close: char,
    around: bool,
    count: usize,
) -> Option<Found> {
    let (s, e) = enclosing_pair(doc, pos, open, close, count)?;
    if around {
        return found(s..e + 1);
    }
    let mut start = s + 1;
    let mut end = e;
    if doc.char_at(start) == Some('\n')
        || (doc.char_at(start) == Some('\r') && doc.char_at(start + 1) == Some('\n'))
    {
        start = doc.line_start(doc.line_of(start) + 1);
        // only blanks before the closer on its line: stop at the end of the line above
        let cl = doc.line_of(e);
        let before = doc.slice(doc.line_start(cl)..e);
        if before.trim().is_empty() && doc.line_start(cl) >= start {
            end = doc.line_start(cl);
        }
    }
    found(start..end.max(start))
}

fn tag_regex() -> Regex {
    Regex::new(r"<(/?)([A-Za-z][^\s/>]*)[^>]*?(/?)>").expect("static tag pattern")
}

struct Element {
    open: Range<usize>,
    close: Range<usize>,
}

fn elements(doc: &Doc) -> Vec<Element> {
    let text = doc.slice(0..doc.len());
    let re = tag_regex();
    let mut stack: Vec<(String, Range<usize>)> = Vec::new();
    let mut out = Vec::new();
    for caps in re.captures_iter(&text) {
        let whole = caps.get(0).expect("whole match");
        let range = doc.rope.byte_to_char(whole.start())..doc.rope.byte_to_char(whole.end());
        let name = caps.get(2).map_or("", |m| m.as_str()).to_string();
        let closing = !caps.get(1).map_or("", |m| m.as_str()).is_empty();
        let self_closing = !caps.get(3).map_or("", |m| m.as_str()).is_empty();
        if self_closing {
            continue;
        }
        if !closing {
            stack.push((name, range));
            continue;
        }
        if let Some(ix) = stack.iter().rposition(|(n, _)| *n == name) {
            let (_, open) = stack.remove(ix);
            stack.truncate(ix);
            out.push(Element { open, close: range });
        }
    }
    out
}

// the opening and closing tag of the innermost element around `pos`
pub fn tag_ranges(doc: &Doc, pos: usize) -> Option<(Range<usize>, Range<usize>)> {
    let mut containing: Vec<Element> = elements(doc)
        .into_iter()
        .filter(|e| e.open.start <= pos && pos < e.close.end)
        .collect();
    containing.sort_by_key(|e| std::cmp::Reverse(e.open.start));
    let el = containing.into_iter().next()?;
    Some((el.open, el.close))
}

fn tag(doc: &Doc, pos: usize, around: bool, count: usize) -> Option<Found> {
    let mut containing: Vec<Element> = elements(doc)
        .into_iter()
        .filter(|e| e.open.start <= pos && pos < e.close.end)
        .collect();
    // innermost first: the latest opening tag
    containing.sort_by_key(|e| std::cmp::Reverse(e.open.start));
    let el = containing.into_iter().nth(count.max(1) - 1)?;
    if around {
        found(el.open.start..el.close.end)
    } else {
        found(el.open.end..el.close.start)
    }
}

fn arg(doc: &Doc, pos: usize, around: bool) -> Option<Found> {
    let pairs = [('(', ')'), ('[', ']'), ('{', '}')];
    let (s, e) = pairs
        .iter()
        .filter_map(|(o, c)| enclosing_pair(doc, pos, *o, *c, 1))
        .max_by_key(|(s, _)| *s)?;
    // item boundaries: positions of the commas at depth zero
    let mut commas = Vec::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut i = s + 1;
    while i < e {
        let c = doc.char_at(i)?;
        match quote {
            Some(q) => {
                if c == '\\' {
                    i += 1;
                } else if c == q {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' => quote = Some(c),
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => commas.push(i),
                _ => {}
            },
        }
        i += 1;
    }
    let mut bounds = vec![s];
    bounds.extend(commas.iter().copied());
    bounds.push(e);
    let ix = (0..bounds.len() - 1)
        .find(|&k| pos <= bounds[k + 1] && pos >= bounds[k])
        .unwrap_or(0);
    let mut a = bounds[ix] + 1;
    let mut b = bounds[ix + 1];
    let item_a = a;
    let item_b = b;
    while a < b && doc.char_at(a).is_some_and(char::is_whitespace) {
        a += 1;
    }
    while b > a && doc.char_at(b - 1).is_some_and(char::is_whitespace) {
        b -= 1;
    }
    if !around {
        return found(a..b);
    }
    if ix + 1 < bounds.len() - 1 {
        // a following comma and the blanks after it
        let mut end = item_b + 1;
        while doc.char_at(end).is_some_and(|c| c == ' ' || c == '\t') {
            end += 1;
        }
        found(a..end)
    } else if ix > 0 {
        found(bounds[ix]..b)
    } else {
        let _ = item_a;
        found(a..b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sel(text: &str, pos: usize, key: char, around: bool) -> Option<String> {
        let doc = Doc::of(text);
        let f = select(&doc, &from_key(key)?, around, pos, 1)?;
        Some(doc.slice(f.range))
    }

    #[test]
    fn words() {
        assert_eq!(sel("foo bar baz", 5, 'w', false).unwrap(), "bar");
        assert_eq!(sel("foo bar baz", 5, 'w', true).unwrap(), "bar ");
        assert_eq!(sel("foo bar", 5, 'w', true).unwrap(), " bar");
        assert_eq!(sel("foo  bar", 3, 'w', false).unwrap(), "  ");
        assert_eq!(sel("a.b c", 0, 'W', false).unwrap(), "a.b");
    }

    #[test]
    fn quotes() {
        assert_eq!(
            sel("say \"hi there\" now", 6, '"', false).unwrap(),
            "hi there"
        );
        assert_eq!(
            sel("say \"hi there\" now", 6, '"', true).unwrap(),
            "\"hi there\" "
        );
        // before the first quote the next pair is used
        assert_eq!(sel("x = \"a\"", 0, '"', false).unwrap(), "a");
        assert_eq!(sel("\"a\\\"b\"", 2, '"', false).unwrap(), "a\\\"b");
    }

    #[test]
    fn brackets() {
        assert_eq!(sel("f(a, b)", 3, '(', false).unwrap(), "a, b");
        assert_eq!(sel("f(a, b)", 3, 'b', true).unwrap(), "(a, b)");
        let block = "fn x() {\n    foo;\n}\n";
        assert_eq!(sel(block, 12, '{', false).unwrap(), "    foo;\n");
        assert_eq!(sel("()", 0, '(', false).unwrap(), "");
    }

    #[test]
    fn paragraphs() {
        let t = "a\nb\n\nc\n";
        assert_eq!(sel(t, 0, 'p', false).unwrap(), "a\nb\n");
        assert_eq!(sel(t, 0, 'p', true).unwrap(), "a\nb\n\n");
        assert_eq!(sel(t, 4, 'p', true).unwrap(), "\nc\n");
    }

    #[test]
    fn tags() {
        let t = "<div><b>x</b> y</div>";
        assert_eq!(sel(t, 8, 't', false).unwrap(), "x");
        assert_eq!(sel(t, 8, 't', true).unwrap(), "<b>x</b>");
        assert_eq!(sel(t, 14, 't', false).unwrap(), "<b>x</b> y");
    }

    #[test]
    fn arguments() {
        let t = "f(a, g(b, c), d)";
        assert_eq!(sel(t, 2, 'a', false).unwrap(), "a");
        assert_eq!(sel(t, 2, 'a', true).unwrap(), "a, ");
        assert_eq!(sel(t, 5, 'a', false).unwrap(), "g(b, c)");
        assert_eq!(sel(t, 14, 'a', true).unwrap(), ", d");
        assert_eq!(sel(t, 8, 'a', false).unwrap(), "b");
    }

    #[test]
    fn sentences() {
        let t = "One two. Three four. Five";
        assert_eq!(sel(t, 11, 's', false).unwrap(), "Three four.");
        assert_eq!(sel(t, 11, 's', true).unwrap(), "Three four. ");
    }
}
