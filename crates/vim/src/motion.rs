use regex::Regex;

use crate::doc::{Class, Doc, class};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    // backspace and space wrap over line ends
    LeftWrap,
    RightWrap,
    Up,
    Down,
    VisualUp,
    VisualDown,
    WordFwd(bool),
    WordBack(bool),
    WordEnd(bool),
    WordEndBack(bool),
    LineStart,
    FirstNonBlank,
    LineEnd,
    LastNonBlank,
    FileStart,
    FileEnd,
    Find {
        ch: char,
        forward: bool,
        till: bool,
    },
    RepeatFind {
        reverse: bool,
    },
    Matching,
    ParaFwd,
    ParaBack,
    SentFwd,
    SentBack,
    ScreenTop,
    ScreenMiddle,
    ScreenBottom,
    WordSearch {
        forward: bool,
    },
    SearchNext {
        reverse: bool,
    },
    Search {
        pattern: String,
        forward: bool,
    },
    Mark {
        name: char,
        exact: bool,
    },
    Column,
    NextLineFnb,
    PrevLineFnb,
    LineFnb,
    Unmatched {
        open: char,
        forward: bool,
    },
    Jump(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Exclusive,
    Inclusive,
    Linewise,
}

#[derive(Clone, Copy, Debug)]
pub struct Res {
    pub pos: usize,
    pub kind: Kind,
    // vertical moves keep the column wish, `usize::MAX` sticks to the line end
    pub goal: Option<usize>,
    pub jump: bool,
    // `$` in visual mode reaches the line break
    pub eol: bool,
}

impl Res {
    fn new(pos: usize, kind: Kind) -> Self {
        Self {
            pos,
            kind,
            goal: None,
            jump: false,
            eol: false,
        }
    }

    fn jump(mut self) -> Self {
        self.jump = true;
        self
    }
}

pub struct Ctx<'a> {
    pub doc: &'a Doc,
    pub cursor: usize,
    pub goal: Option<usize>,
    pub count: Option<usize>,
    pub viewport: (usize, usize),
    pub op_pending: bool,
    pub last_find: Option<(char, bool, bool)>,
    pub regex: Option<&'a Regex>,
    pub search_forward: bool,
    pub mark: &'a dyn Fn(char) -> Option<usize>,
}

pub fn is_blank_line(doc: &Doc, line: usize) -> bool {
    doc.line_len(line) == 0
}

// first word start after the offset
pub fn word_fwd(doc: &Doc, pos: usize, big: bool) -> usize {
    let len = doc.len();
    let mut p = pos;
    let Some(c) = doc.char_at(p) else { return len };
    let cls = class(c, big);
    if cls != Class::Blank && c != '\n' {
        while let Some(c) = doc.char_at(p) {
            if c == '\n' || class(c, big) != cls {
                break;
            }
            p += 1;
        }
    }
    while let Some(c) = doc.char_at(p) {
        if c == '\n' {
            p += 1;
            if doc.char_at(p) == Some('\n') {
                return p;
            }
            if p < len && doc.line_len(doc.line_of(p)) == 0 {
                return p;
            }
        } else if class(c, big) == Class::Blank {
            p += 1;
        } else {
            return p;
        }
    }
    len
}

pub fn word_back(doc: &Doc, pos: usize, big: bool) -> usize {
    if pos == 0 {
        return 0;
    }
    let mut p = pos - 1;
    loop {
        let c = doc.char_at(p).unwrap_or(' ');
        if c == '\n' {
            if p == 0 {
                return 0;
            }
            if doc.line_len(doc.line_of(p)) == 0 {
                return p;
            }
            p -= 1;
        } else if class(c, big) == Class::Blank {
            if p == 0 {
                return 0;
            }
            p -= 1;
        } else {
            break;
        }
    }
    let cls = class(doc.char_at(p).unwrap_or(' '), big);
    while p > 0 {
        let c = doc.char_at(p - 1).unwrap_or(' ');
        if c == '\n' || class(c, big) != cls {
            break;
        }
        p -= 1;
    }
    p
}

// last char of the next word
pub fn word_end(doc: &Doc, pos: usize, big: bool) -> usize {
    let len = doc.len();
    let mut p = pos + 1;
    while let Some(c) = doc.char_at(p) {
        if class(c, big) == Class::Blank {
            p += 1;
        } else {
            break;
        }
    }
    if p >= len {
        return len.saturating_sub(1).max(pos);
    }
    let cls = class(doc.char_at(p).unwrap_or(' '), big);
    while let Some(c) = doc.char_at(p + 1) {
        if class(c, big) == cls {
            p += 1;
        } else {
            break;
        }
    }
    p
}

// last char of the previous word
pub fn word_end_back(doc: &Doc, pos: usize, big: bool) -> usize {
    if pos == 0 {
        return 0;
    }
    let mut p = pos;
    let here = class(doc.char_at(p).unwrap_or(' '), big);
    if here != Class::Blank {
        while p > 0 && class(doc.char_at(p - 1).unwrap_or(' '), big) == here {
            p -= 1;
        }
    }
    loop {
        if p == 0 {
            return 0;
        }
        p -= 1;
        let c = doc.char_at(p).unwrap_or(' ');
        if c == '\n' {
            if doc.line_len(doc.line_of(p)) == 0 {
                return p;
            }
        } else if class(c, big) != Class::Blank {
            return p;
        }
    }
}

pub fn para_fwd(doc: &Doc, pos: usize, count: usize) -> usize {
    let last = doc.last_line();
    let mut line = doc.line_of(pos);
    for _ in 0..count {
        while line <= last && is_blank_line(doc, line) {
            line += 1;
        }
        while line <= last && !is_blank_line(doc, line) {
            line += 1;
        }
        if line > last {
            return doc.len();
        }
    }
    doc.line_start(line)
}

pub fn para_back(doc: &Doc, pos: usize, count: usize) -> usize {
    let mut line = doc.line_of(pos).min(doc.last_line());
    for _ in 0..count {
        while line > 0 && is_blank_line(doc, line) {
            line -= 1;
        }
        while line > 0 && !is_blank_line(doc, line) {
            line -= 1;
        }
    }
    doc.line_start(line)
}

// start of the sentence after `pos`
pub fn sentence_fwd(doc: &Doc, pos: usize) -> usize {
    let len = doc.len();
    let mut i = pos;
    // an empty line is a sentence of its own
    if doc.char_at(i) == Some('\n') && doc.line_len(doc.line_of(i)) == 0 {
        while doc.char_at(i) == Some('\n') {
            i += 1;
        }
        return i.min(len);
    }
    while i < len {
        let c = doc.char_at(i).unwrap_or(' ');
        if matches!(c, '.' | '!' | '?') {
            let mut j = i + 1;
            while matches!(doc.char_at(j), Some(')' | ']' | '"' | '\'')) {
                j += 1;
            }
            if doc.char_at(j).is_none_or(char::is_whitespace) {
                while doc.char_at(j).is_some_and(char::is_whitespace) {
                    j += 1;
                }
                if j > pos {
                    return j.min(len);
                }
            }
        } else if c == '\n' {
            let next = i + 1;
            if next < len && doc.line_len(doc.line_of(next)) == 0 && next > pos {
                return next;
            }
        }
        i += 1;
    }
    len
}

// start of the sentence before `pos`
pub fn sentence_back(doc: &Doc, pos: usize) -> usize {
    if pos == 0 {
        return 0;
    }
    // sentences start at the paragraph start and after each sentence end
    let mut line = doc.line_of(pos - 1);
    while line > 0 && is_blank_line(doc, line - 1) == is_blank_line(doc, line) {
        line -= 1;
    }
    let mut start = doc.line_start(line);
    let mut best = start;
    while start < pos {
        best = start;
        let next = sentence_fwd(doc, start);
        if next <= start || next >= pos {
            break;
        }
        start = next;
        best = start;
    }
    best.min(pos.saturating_sub(1))
}

pub fn bracket_pair(c: char) -> Option<(char, char, bool)> {
    Some(match c {
        '(' => ('(', ')', true),
        ')' => ('(', ')', false),
        '[' => ('[', ']', true),
        ']' => ('[', ']', false),
        '{' => ('{', '}', true),
        '}' => ('{', '}', false),
        _ => return None,
    })
}

// the partner of the bracket at `pos`
pub fn match_bracket(doc: &Doc, pos: usize) -> Option<usize> {
    let (open, close, forward) = bracket_pair(doc.char_at(pos)?)?;
    let mut depth = 0usize;
    if forward {
        let mut i = pos;
        while let Some(c) = doc.char_at(i) {
            if c == open {
                depth += 1;
            } else if c == close {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            i += 1;
        }
    } else {
        let mut i = pos + 1;
        while i > 0 {
            i -= 1;
            let c = doc.char_at(i)?;
            if c == close {
                depth += 1;
            } else if c == open {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    }
    None
}

// innermost pair around `pos` (the pair under it counts), `count` levels out
pub fn enclosing_pair(
    doc: &Doc,
    pos: usize,
    open: char,
    close: char,
    count: usize,
) -> Option<(usize, usize)> {
    let mut start = if doc.char_at(pos) == Some(open) {
        pos
    } else {
        scan_back(doc, pos, open, close)?
    };
    for _ in 1..count.max(1) {
        start = scan_back(doc, start, open, close)?;
    }
    let end = match_bracket_from(doc, start, open, close)?;
    Some((start, end))
}

// nearest unmatched opener before `from`
fn scan_back(doc: &Doc, from: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = from;
    while i > 0 {
        i -= 1;
        let c = doc.char_at(i)?;
        if c == close {
            depth += 1;
        } else if c == open {
            if depth == 0 {
                return Some(i);
            }
            depth -= 1;
        }
    }
    None
}

fn match_bracket_from(doc: &Doc, start: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = start;
    while let Some(c) = doc.char_at(i) {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn find_in_line(
    doc: &Doc,
    pos: usize,
    ch: char,
    forward: bool,
    till: bool,
    count: usize,
    repeat: bool,
) -> Option<usize> {
    let line = doc.line_of(pos);
    let (start, end) = (doc.line_start(line), doc.line_end(line));
    let mut p = pos;
    // repeating a till motion must not stay on the char next to the cursor
    let skip_adjacent = repeat && till && count == 1;
    let mut left = count;
    let mut first = true;
    loop {
        if forward {
            if p + 1 >= end {
                return None;
            }
            p += 1;
        } else {
            if p <= start {
                return None;
            }
            p -= 1;
        }
        if doc.char_at(p) == Some(ch) {
            if first && skip_adjacent {
                first = false;
                continue;
            }
            left -= 1;
            if left == 0 {
                break;
            }
        }
        first = false;
    }
    Some(if till {
        if forward { p - 1 } else { p + 1 }
    } else {
        p
    })
}

fn at_goal(doc: &Doc, line: usize, goal: usize, op: bool) -> usize {
    let len = doc.line_len(line);
    let start = doc.line_start(line);
    let max = if op || len == 0 { len } else { len - 1 };
    start + goal.min(max)
}

pub fn eval(m: &Motion, c: &Ctx) -> Option<Res> {
    let doc = c.doc;
    let pos = c.cursor;
    let line = doc.line_of(pos);
    let last = doc.last_line();
    let n = c.count.unwrap_or(1).max(1);
    Some(match m {
        Motion::Left => {
            let start = doc.line_start(line);
            if pos == start {
                return None;
            }
            Res::new(pos.saturating_sub(n).max(start), Kind::Exclusive)
        }
        Motion::Right => {
            let end = doc.line_end(line);
            if pos >= end || (!c.op_pending && pos + 1 >= end) {
                return None;
            }
            Res::new((pos + n).min(end), Kind::Exclusive)
        }
        Motion::LeftWrap => {
            if pos == 0 {
                return None;
            }
            Res::new(pos.saturating_sub(n), Kind::Exclusive)
        }
        Motion::RightWrap => {
            let mut p = pos;
            for _ in 0..n {
                if p >= doc.len() {
                    break;
                }
                p += 1;
            }
            if p == pos {
                return None;
            }
            Res::new(p, Kind::Exclusive)
        }
        Motion::Up | Motion::Down => {
            let target = if *m == Motion::Up {
                line.checked_sub(n).or(if line > 0 { Some(0) } else { None })?
            } else {
                let t = (line + n).min(last);
                if t == line {
                    return None;
                }
                t
            };
            let goal = c.goal.unwrap_or(doc.col_of(pos));
            let at = at_goal(doc, target, goal, false);
            Res {
                goal: Some(goal),
                ..Res::new(at, Kind::Linewise)
            }
        }
        Motion::VisualUp | Motion::VisualDown => return None,
        Motion::WordFwd(big) => {
            let mut p = pos;
            for i in 0..n {
                let next = word_fwd(doc, p, *big);
                if next == p {
                    break;
                }
                // the last word of a line ends the operated text at the line end
                if i + 1 == n && c.op_pending && doc.line_of(next) > doc.line_of(p) && !is_blank_line(doc, doc.line_of(p)) {
                    p = doc.line_end(doc.line_of(p)).max(p);
                } else {
                    p = next;
                }
            }
            if p == pos && pos + 1 >= doc.len() && !c.op_pending {
                return None;
            }
            Res::new(p, Kind::Exclusive)
        }
        Motion::WordBack(big) => {
            if pos == 0 {
                return None;
            }
            let mut p = pos;
            for _ in 0..n {
                p = word_back(doc, p, *big);
            }
            Res::new(p, Kind::Exclusive)
        }
        Motion::WordEnd(big) => {
            let mut p = pos;
            for _ in 0..n {
                p = word_end(doc, p, *big);
            }
            Res::new(p, Kind::Inclusive)
        }
        Motion::WordEndBack(big) => {
            let mut p = pos;
            for _ in 0..n {
                p = word_end_back(doc, p, *big);
            }
            Res::new(p, Kind::Inclusive)
        }
        Motion::LineStart => Res::new(doc.line_start(line), Kind::Exclusive),
        Motion::FirstNonBlank => Res::new(doc.first_non_blank(line), Kind::Exclusive),
        Motion::LineEnd => {
            let target = (line + n - 1).min(last);
            if line + n - 1 > last && n > 1 {
                return None;
            }
            let len = doc.line_len(target);
            let at = doc.line_start(target) + len.saturating_sub(1);
            Res {
                goal: Some(usize::MAX),
                eol: true,
                ..Res::new(at, Kind::Inclusive)
            }
        }
        Motion::LastNonBlank => {
            let target = (line + n - 1).min(last);
            let start = doc.line_start(target);
            let text: Vec<char> = doc.line_chars(target).collect();
            let idx = text
                .iter()
                .rposition(|c| !c.is_whitespace())
                .unwrap_or(0);
            Res::new(start + idx, Kind::Inclusive)
        }
        Motion::FileStart => {
            let target = c.count.map_or(0, |n| n.saturating_sub(1)).min(last);
            Res::new(doc.first_non_blank(target), Kind::Linewise).jump()
        }
        Motion::FileEnd => {
            let target = c.count.map_or(last, |n| n.saturating_sub(1)).min(last);
            Res::new(doc.first_non_blank(target), Kind::Linewise).jump()
        }
        Motion::Find { ch, forward, till } => {
            let at = find_in_line(doc, pos, *ch, *forward, *till, n, false)?;
            Res::new(
                at,
                if *forward {
                    Kind::Inclusive
                } else {
                    Kind::Exclusive
                },
            )
        }
        Motion::RepeatFind { reverse } => {
            let (ch, forward, till) = c.last_find?;
            let forward = forward != *reverse;
            let at = find_in_line(doc, pos, ch, forward, till, n, true)?;
            Res::new(
                at,
                if forward {
                    Kind::Inclusive
                } else {
                    Kind::Exclusive
                },
            )
        }
        Motion::Matching => {
            if let Some(count) = c.count {
                let target = ((count.min(100) * doc.line_count()).div_ceil(100))
                    .saturating_sub(1)
                    .min(last);
                return Some(Res::new(doc.first_non_blank(target), Kind::Linewise).jump());
            }
            let end = doc.line_end(line);
            let mut p = pos;
            while p < end && doc.char_at(p).and_then(bracket_pair).is_none() {
                p += 1;
            }
            if p >= end {
                return None;
            }
            Res::new(match_bracket(doc, p)?, Kind::Inclusive).jump()
        }
        Motion::ParaFwd => Res::new(para_fwd(doc, pos, n), Kind::Exclusive).jump(),
        Motion::ParaBack => Res::new(para_back(doc, pos, n), Kind::Exclusive).jump(),
        Motion::SentFwd => {
            let mut p = pos;
            for _ in 0..n {
                p = sentence_fwd(doc, p);
            }
            Res::new(p, Kind::Exclusive).jump()
        }
        Motion::SentBack => {
            let mut p = pos;
            for _ in 0..n {
                p = sentence_back(doc, p);
            }
            Res::new(p, Kind::Exclusive).jump()
        }
        Motion::ScreenTop | Motion::ScreenMiddle | Motion::ScreenBottom => {
            let (top, bottom) = (c.viewport.0.min(last), c.viewport.1.min(last));
            let target = match m {
                Motion::ScreenTop => (top + c.count.map_or(0, |n| n - 1)).min(bottom),
                Motion::ScreenMiddle => top + (bottom - top) / 2,
                _ => bottom.saturating_sub(c.count.map_or(0, |n| n - 1)).max(top),
            };
            Res::new(doc.first_non_blank(target), Kind::Linewise).jump()
        }
        Motion::WordSearch { .. } => return None,
        Motion::SearchNext { reverse } => {
            let re = c.regex?;
            let forward = c.search_forward != *reverse;
            let at = crate::search::find(doc, re, pos, forward, n)?;
            Res::new(at, Kind::Exclusive).jump()
        }
        Motion::Search { forward, .. } => {
            let re = c.regex?;
            let at = crate::search::find(doc, re, pos, *forward, n)?;
            Res::new(at, Kind::Exclusive).jump()
        }
        Motion::Mark { name, exact } => {
            let at = (c.mark)(*name)?.min(doc.len());
            if *exact {
                Res::new(at, Kind::Exclusive).jump()
            } else {
                let l = doc.line_of(at).min(last);
                Res::new(doc.first_non_blank(l), Kind::Linewise).jump()
            }
        }
        Motion::Column => {
            let at = doc.line_start(line) + (n - 1).min(doc.line_len(line).saturating_sub(1));
            Res::new(at, Kind::Exclusive)
        }
        Motion::NextLineFnb => {
            let t = (line + n).min(last);
            if t == line {
                return None;
            }
            Res::new(doc.first_non_blank(t), Kind::Linewise)
        }
        Motion::PrevLineFnb => {
            if line == 0 {
                return None;
            }
            Res::new(doc.first_non_blank(line.saturating_sub(n)), Kind::Linewise)
        }
        Motion::LineFnb => {
            let t = (line + n - 1).min(last);
            Res::new(doc.first_non_blank(t), Kind::Linewise)
        }
        Motion::Unmatched { open, forward } => {
            let (o, cl, _) = bracket_pair(*open)?;
            let mut at = pos;
            for _ in 0..n {
                at = unmatched(doc, at, o, cl, *forward)?;
            }
            Res::new(at, Kind::Exclusive).jump()
        }
        Motion::Jump(at) => Res::new((*at).min(doc.len()), Kind::Exclusive).jump(),
    })
}

fn unmatched(doc: &Doc, pos: usize, open: char, close: char, forward: bool) -> Option<usize> {
    let mut depth = 0usize;
    if forward {
        let mut i = pos + 1;
        while let Some(c) = doc.char_at(i) {
            if c == open {
                depth += 1;
            } else if c == close {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            }
            i += 1;
        }
    } else {
        let mut i = pos;
        while i > 0 {
            i -= 1;
            let c = doc.char_at(i)?;
            if c == close {
                depth += 1;
            } else if c == open {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Doc {
        Doc::of(s)
    }

    #[test]
    fn words() {
        let doc = d("foo bar.baz\n\nqux");
        assert_eq!(word_fwd(&doc, 0, false), 4);
        assert_eq!(word_fwd(&doc, 4, false), 7);
        assert_eq!(word_fwd(&doc, 7, false), 8);
        // the empty line is a word
        assert_eq!(word_fwd(&doc, 8, false), 12);
        assert_eq!(word_fwd(&doc, 12, false), 13);
        assert_eq!(word_fwd(&doc, 4, true), 13 - 1);
        assert_eq!(word_back(&doc, 13, false), 12);
        assert_eq!(word_back(&doc, 12, false), 8);
        assert_eq!(word_back(&doc, 8, false), 7);
        assert_eq!(word_end(&doc, 0, false), 2);
        assert_eq!(word_end(&doc, 2, false), 6);
        assert_eq!(word_end_back(&doc, 4, false), 2);
    }

    #[test]
    fn paragraphs() {
        let doc = d("a\nb\n\nc\n\nd");
        assert_eq!(para_fwd(&doc, 0, 1), 4);
        assert_eq!(para_fwd(&doc, 4, 1), 7);
        assert_eq!(para_fwd(&doc, 7, 1), doc.len());
        assert_eq!(para_back(&doc, 8, 1), 7);
        assert_eq!(para_back(&doc, 7, 1), 4);
    }

    #[test]
    fn brackets() {
        let doc = d("f(a, (b), c)");
        assert_eq!(match_bracket(&doc, 1), Some(11));
        assert_eq!(match_bracket(&doc, 11), Some(1));
        assert_eq!(match_bracket(&doc, 5), Some(7));
        assert_eq!(enclosing_pair(&doc, 6, '(', ')', 1), Some((5, 7)));
        assert_eq!(enclosing_pair(&doc, 6, '(', ')', 2), Some((1, 11)));
        assert_eq!(enclosing_pair(&doc, 3, '(', ')', 1), Some((1, 11)));
        assert_eq!(enclosing_pair(&doc, 0, '(', ')', 1), None);
        // on the opener and on the closer
        assert_eq!(enclosing_pair(&doc, 1, '(', ')', 1), Some((1, 11)));
        assert_eq!(enclosing_pair(&doc, 11, '(', ')', 1), Some((1, 11)));
    }

    #[test]
    fn find_chars() {
        let doc = d("a,b,c,d");
        assert_eq!(find_in_line(&doc, 0, ',', true, false, 2, false), Some(3));
        assert_eq!(find_in_line(&doc, 0, ',', true, true, 1, false), Some(0));
        assert_eq!(find_in_line(&doc, 6, ',', false, false, 1, false), Some(5));
        // repeating `t,` from just before a comma moves on to the next one
        assert_eq!(find_in_line(&doc, 0, ',', true, true, 1, true), Some(2));
    }

    #[test]
    fn sentences() {
        let doc = d("One. Two! Three");
        assert_eq!(sentence_fwd(&doc, 0), 5);
        assert_eq!(sentence_fwd(&doc, 5), 10);
        assert_eq!(sentence_back(&doc, 10), 5);
        assert_eq!(sentence_back(&doc, 5), 0);
    }
}
