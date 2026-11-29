use crate::{
    doc::Doc,
    engine::{Mode, Shared, Vim},
    host::Host,
    object::{self, Object},
    ops::{Caret, Eop, TKind, Tgt},
};

// what a surround char wraps with, `None` when it needs a tag typed first
pub(crate) fn pair_for(ch: char, tag: Option<&str>) -> Option<(String, String)> {
    let same = |c: char| Some((c.to_string(), c.to_string()));
    match ch {
        '(' => Some(("( ".into(), " )".into())),
        ')' | 'b' => Some(("(".into(), ")".into())),
        '{' => Some(("{ ".into(), " }".into())),
        '}' | 'B' => Some(("{".into(), "}".into())),
        '[' => Some(("[ ".into(), " ]".into())),
        ']' | 'r' => Some(("[".into(), "]".into())),
        '>' | 'a' => Some(("<".into(), ">".into())),
        '<' | 't' => {
            let tag = tag?;
            let name = tag.split_whitespace().next().unwrap_or("");
            if name.is_empty() {
                return None;
            }
            Some((format!("<{tag}>"), format!("</{name}>")))
        }
        c if c.is_alphanumeric() || c.is_whitespace() => None,
        c => same(c),
    }
}

pub(crate) fn needs_tag(ch: char) -> bool {
    matches!(ch, 't' | '<')
}

pub(crate) struct PendingSurround {
    pub tgts: Vec<Tgt>,
    pub change: Option<Vec<(std::ops::Range<usize>, std::ops::Range<usize>)>>,
}

// the delimiter ranges around the cursor for a surround char
fn delimiters(
    doc: &Doc,
    pos: usize,
    ch: char,
) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    if needs_tag(ch) {
        let (open, close) = object::tag_ranges(doc, pos)?;
        return Some((open, close));
    }
    let obj = match ch {
        '(' | ')' | 'b' => Object::Pair('(', ')'),
        '[' | ']' | 'r' => Object::Pair('[', ']'),
        '{' | '}' | 'B' => Object::Pair('{', '}'),
        '<' | '>' | 'a' => Object::Pair('<', '>'),
        '"' | '\'' | '`' => Object::Quote(ch),
        _ => return None,
    };
    let f = match &obj {
        // two counts ask the quote object for the quotes without the blanks around
        Object::Quote(_) => object::select(doc, &obj, false, pos, 2)?,
        _ => object::select(doc, &obj, true, pos, 1)?,
    };
    let (s, e) = (f.range.start, f.range.end);
    if e <= s + 1 {
        return None;
    }
    let mut open = s..s + 1;
    let mut close = e - 1..e;
    // `(` style chars take the padding spaces with them
    if matches!(ch, '(' | '[' | '{' | '<')
        && doc.char_at(open.end) == Some(' ')
        && doc.char_at(close.start - 1) == Some(' ')
        && open.end < close.start - 1
    {
        open.end += 1;
        close.start -= 1;
    }
    Some((open, close))
}

impl Vim {
    pub(crate) fn surround_add(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        ch: char,
        tgts: Vec<Tgt>,
    ) {
        if needs_tag(ch) {
            self.open_tag_prompt(PendingSurround { tgts, change: None });
            return;
        }
        let _ = sh;
        self.finish_surround_add(h, ch, None, tgts);
    }

    pub(crate) fn finish_surround_add(
        &mut self,
        h: &mut dyn Host,
        ch: char,
        tag: Option<&str>,
        tgts: Vec<Tgt>,
    ) {
        let Some((open, close)) = pair_for(ch, tag) else {
            return;
        };
        let doc = self.doc(h);
        let mut eops = Vec::new();
        for t in &tgts {
            let mut range = t.range.clone();
            if t.kind == TKind::Line {
                // the delimiters wrap the text, not the indent or the line break
                let l1 = doc.line_of(range.start);
                let l2 = doc.line_of(range.end.saturating_sub(1).max(range.start));
                let a = doc.line_start(l1) + doc.indent_of(l1).chars().count();
                range = a.min(doc.line_end(l2))..doc.line_end(l2);
            }
            let inner = doc.slice(range.clone());
            let mut e = Eop::new(
                range.clone(),
                format!("{open}{inner}{close}"),
                Caret::Rel(0),
            );
            e.primary = t.cur == self.primary;
            eops.push(e);
        }
        self.mode = Mode::Normal;
        self.apply_eops(h, eops);
    }

    pub(crate) fn surround_delete(&mut self, h: &mut dyn Host, ch: char) {
        let doc = self.doc(h);
        let mut eops = Vec::new();
        for (i, c) in self.cur.iter().enumerate() {
            let Some((open, close)) = delimiters(&doc, c.head, ch) else {
                continue;
            };
            let inner = doc.slice(open.end..close.start);
            let mut e = Eop::new(open.start..close.end, inner, Caret::Rel(0));
            e.primary = i == self.primary;
            eops.push(e);
        }
        self.apply_eops(h, eops);
    }

    pub(crate) fn surround_change(
        &mut self,
        _sh: &mut Shared,
        h: &mut dyn Host,
        old: char,
        new: char,
    ) {
        let doc = self.doc(h);
        let mut found = Vec::new();
        for c in &self.cur {
            if let Some(d) = delimiters(&doc, c.head, old) {
                found.push(d);
            }
        }
        if found.is_empty() {
            return;
        }
        if needs_tag(new) {
            self.open_tag_prompt(PendingSurround {
                tgts: Vec::new(),
                change: Some(found),
            });
            return;
        }
        self.finish_surround_change(h, new, None, found);
    }

    pub(crate) fn finish_surround_change(
        &mut self,
        h: &mut dyn Host,
        new: char,
        tag: Option<&str>,
        found: Vec<(std::ops::Range<usize>, std::ops::Range<usize>)>,
    ) {
        let Some((open, close)) = pair_for(new, tag) else {
            return;
        };
        let doc = self.doc(h);
        let mut eops = Vec::new();
        for (i, (o, c)) in found.iter().enumerate() {
            let inner = doc.slice(o.end..c.start);
            let mut e = Eop::new(
                o.start..c.end,
                format!("{open}{inner}{close}"),
                Caret::Rel(0),
            );
            e.primary = i == self.primary.min(found.len() - 1);
            eops.push(e);
        }
        self.apply_eops(h, eops);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_follow_the_spacing_convention() {
        assert_eq!(pair_for('(', None).unwrap(), ("( ".into(), " )".into()));
        assert_eq!(pair_for(')', None).unwrap(), ("(".into(), ")".into()));
        assert_eq!(pair_for('"', None).unwrap(), ("\"".into(), "\"".into()));
        assert_eq!(
            pair_for('t', Some("div class=\"a\"")).unwrap(),
            ("<div class=\"a\">".into(), "</div>".into())
        );
        assert!(pair_for('t', None).is_none());
        assert!(pair_for('x', None).is_none());
    }

    #[test]
    fn delimiters_around_the_cursor() {
        let doc = Doc::of("f( a )");
        let (o, c) = delimiters(&doc, 3, '(').unwrap();
        assert_eq!((o, c), (1..3, 4..6));
        let (o, c) = delimiters(&doc, 3, ')').unwrap();
        assert_eq!((o, c), (1..2, 5..6));
        let doc = Doc::of("say \"hi\" now");
        let (o, c) = delimiters(&doc, 6, '"').unwrap();
        assert_eq!((o, c), (4..5, 7..8));
    }
}
