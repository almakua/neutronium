use std::ops::Range;

use crate::{
    doc::Doc,
    engine::{Cur, Mode, Shared, VKind, Vim, block_cols},
    host::{Host, HostCmd},
    motion::{self, Kind, Motion},
    object,
    parse::{Cmd, Op, Target},
    register::{RegKind, Register},
};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Caret {
    // relative to the start of the new text, may point past it
    Rel(usize),
    // an offset of the text before the edit that stays outside the replaced range
    Pre(usize),
}

pub(crate) struct Eop {
    pub range: Range<usize>,
    pub text: String,
    pub caret: Option<Caret>,
    pub primary: bool,
}

impl Eop {
    pub fn new(range: Range<usize>, text: impl Into<String>, caret: Caret) -> Self {
        Self {
            range,
            text: text.into(),
            caret: Some(caret),
            primary: false,
        }
    }

    // an edit that leaves the cursors to the others
    pub fn edit(range: Range<usize>, text: impl Into<String>) -> Self {
        Self {
            range,
            text: text.into(),
            caret: None,
            primary: false,
        }
    }
}

// what motions read besides the cursor
pub(crate) struct Env<'a> {
    pub sh: &'a Shared,
    pub doc: &'a Doc,
    pub viewport: (usize, usize),
    pub regex: Option<&'a regex::Regex>,
    pub mark: &'a dyn Fn(char) -> Option<usize>,
}

impl<'a> Env<'a> {
    pub fn ctx(&self, cur: &Cur, count: Option<usize>, op_pending: bool) -> motion::Ctx<'a> {
        motion::Ctx {
            doc: self.doc,
            cursor: cur.head,
            goal: cur.goal,
            count,
            viewport: self.viewport,
            op_pending,
            last_find: self.sh.last_find,
            regex: self.regex,
            search_forward: self.sh.search.as_ref().is_none_or(|s| s.forward),
            mark: self.mark,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TKind {
    Char,
    Line,
    Block,
}

#[derive(Clone, Debug)]
pub(crate) struct Tgt {
    pub range: Range<usize>,
    pub kind: TKind,
    pub cur: usize,
}

fn classify(text: String) -> Register {
    let kind = if text.ends_with('\n') {
        RegKind::Line
    } else {
        RegKind::Char
    };
    Register::new(text, kind)
}

pub(crate) fn line_tgt(doc: &Doc, l1: usize, l2: usize, cur: usize) -> Tgt {
    Tgt {
        range: doc.line_start(l1)..doc.next_line_start(l2),
        kind: TKind::Line,
        cur,
    }
}

impl Vim {
    pub(crate) fn read_register(
        &self,
        sh: &Shared,
        h: &mut dyn Host,
        name: Option<char>,
    ) -> Option<Register> {
        match name {
            Some('+') | Some('*') => h.clipboard().map(classify),
            Some('_') => None,
            Some('%') => h.file_name().map(|n| Register::new(n, RegKind::Char)),
            None if sh.opts.system_clipboard => {
                let unnamed = sh.regs.get(None);
                match (h.clipboard(), unnamed) {
                    (Some(c), Some(u)) if u.text == c => Some(u),
                    (Some(c), _) => Some(classify(c)),
                    (None, u) => u,
                }
            }
            other => sh.regs.get(other),
        }
    }

    pub(crate) fn write_register(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        name: Option<char>,
        reg: Register,
        delete: bool,
    ) {
        let clip = matches!(name, Some('+' | '*')) || (name.is_none() && sh.opts.system_clipboard);
        if clip {
            h.set_clipboard(&reg.text);
        }
        let name = if matches!(name, Some('+' | '*')) {
            None
        } else {
            name
        };
        if delete {
            sh.regs.delete(name, reg, false);
        } else {
            sh.regs.yank(name, reg);
        }
    }

    // applies the edits and leaves a cursor where each carets
    pub(crate) fn apply_eops(&mut self, h: &mut dyn Host, mut eops: Vec<Eop>) {
        if eops.is_empty() {
            return;
        }
        eops.sort_by_key(|e| (e.range.start, e.range.end));
        let mut kept: Vec<Eop> = Vec::new();
        let mut last_end = 0;
        for e in eops {
            if !kept.is_empty() && e.range.start < last_end {
                // two deletes that overlap become one
                if let Some(last) = kept.last_mut()
                    && e.text.is_empty()
                    && last.text.is_empty()
                {
                    last.range.end = last.range.end.max(e.range.end);
                    last_end = last.range.end;
                }
                continue;
            }
            last_end = e.range.end;
            kept.push(e);
        }
        let mut delta = 0isize;
        let mut edits = Vec::new();
        let mut carets: Vec<(usize, bool)> = Vec::new();
        for e in &kept {
            let new_len = e.text.chars().count() as isize;
            let start = (e.range.start as isize + delta) as usize;
            if let Some(c) = e.caret {
                let at = match c {
                    Caret::Rel(n) => start + n,
                    Caret::Pre(p) => {
                        if p >= e.range.end && p > e.range.start {
                            (p as isize + delta + new_len - e.range.len() as isize).max(0) as usize
                        } else {
                            (p as isize + delta).max(0) as usize
                        }
                    }
                };
                carets.push((at, e.primary));
            }
            delta += new_len - e.range.len() as isize;
            edits.push((e.range.clone(), e.text.clone()));
        }
        if carets.is_empty() {
            let (old, _) = h.selections();
            carets = old.iter().map(|s| (s.head, false)).collect();
        }
        let primary = carets.iter().position(|c| c.1).unwrap_or(0);
        self.map_edits(&edits);
        let sels = carets
            .iter()
            .map(|c| crate::host::Sel::cursor(c.0))
            .collect();
        h.edit(edits, sels, primary);
        self.cur = carets.iter().map(|c| Cur::at(c.0)).collect();
        self.primary = primary;
        self.sel_dirty = true;
    }

    pub(crate) fn mark_lookup(&self, doc_len: usize, name: char) -> Option<usize> {
        match name {
            '\'' | '`' => self.jumps.last().copied(),
            _ => self.marks.get(&name).copied(),
        }
        .map(|o| o.min(doc_len))
    }

    // the range an operator works on for one cursor
    pub(crate) fn target_for(
        &self,
        env: &Env,
        i: usize,
        target: &Target,
        count: Option<usize>,
        op: Op,
    ) -> Vec<Tgt> {
        let doc = env.doc;
        let cur = self.cur[i];
        let last = doc.last_line();
        match target {
            Target::Lines => {
                let n = count.unwrap_or(1);
                let l1 = doc.line_of(cur.head).min(last);
                vec![line_tgt(doc, l1, (l1 + n - 1).min(last), i)]
            }
            Target::Object(obj, around) => {
                match object::select(doc, obj, *around, cur.head, count.unwrap_or(1)) {
                    Some(f) => {
                        // changing the inside of a block that spans whole lines leaves one empty line
                        let whole_lines = matches!(obj, object::Object::Pair(..))
                            && !*around
                            && op == Op::Change
                            && f.range.end > f.range.start
                            && f.range.start == doc.line_start(doc.line_of(f.range.start))
                            && f.range.end == doc.line_start(doc.line_of(f.range.end));
                        if whole_lines {
                            let l1 = doc.line_of(f.range.start);
                            let l2 = doc.line_of(f.range.end - 1);
                            return vec![line_tgt(doc, l1, l2, i)];
                        }
                        vec![Tgt {
                            range: f.range,
                            kind: if f.linewise { TKind::Line } else { TKind::Char },
                            cur: i,
                        }]
                    }
                    None => Vec::new(),
                }
            }
            Target::Selection => self.selection_targets(doc, i),
            Target::Motion(m) => {
                let mut m = m.clone();
                if let Motion::WordSearch { .. } = m {
                    return Vec::new();
                }
                if let Motion::VisualDown | Motion::VisualUp = m {
                    m = if m == Motion::VisualDown {
                        Motion::Down
                    } else {
                        Motion::Up
                    };
                }
                // cw on a word acts like ce
                if op == Op::Change
                    && let Motion::WordFwd(big) = m
                    && doc
                        .char_at(cur.head)
                        .is_some_and(|c| !c.is_whitespace() && c != '\n')
                {
                    let n = count.unwrap_or(1);
                    let mut p = cur.head;
                    for k in 0..n {
                        let at_end = doc.char_at(p + 1).is_none_or(|c| {
                            crate::doc::class(c, big)
                                != crate::doc::class(doc.char_at(p).unwrap_or(' '), big)
                        });
                        p = if k == 0 && at_end {
                            p
                        } else {
                            motion::word_end(doc, p, big)
                        };
                    }
                    return vec![Tgt {
                        range: cur.head..(p + 1).min(doc.len()),
                        kind: TKind::Char,
                        cur: i,
                    }];
                }
                let ctx = env.ctx(&cur, count, true);
                let Some(res) = motion::eval(&m, &ctx) else {
                    return Vec::new();
                };
                let (a, b) = (cur.head, res.pos);
                let (s, e) = (a.min(b), a.max(b));
                match res.kind {
                    Kind::Linewise => {
                        let (l1, l2) = doc.lines_of(a, b);
                        vec![line_tgt(doc, l1, l2.min(last), i)]
                    }
                    Kind::Inclusive => vec![Tgt {
                        range: s..(e + 1).min(doc.len()),
                        kind: TKind::Char,
                        cur: i,
                    }],
                    Kind::Exclusive => vec![exclusive_range(doc, s, e, i)],
                }
            }
        }
    }

    // the selection of one visual cursor as operator targets
    pub(crate) fn selection_targets(&self, doc: &Doc, i: usize) -> Vec<Tgt> {
        let c = self.cur[i];
        match self.vkind().unwrap_or(VKind::Char) {
            VKind::Char => {
                let (s, e) = (c.anchor.min(c.head), c.anchor.max(c.head));
                vec![Tgt {
                    range: s..(e + 1).min(doc.len()),
                    kind: TKind::Char,
                    cur: i,
                }]
            }
            VKind::Line => {
                let (l1, l2) = doc.lines_of(c.anchor, c.head);
                vec![line_tgt(doc, l1, l2.min(doc.last_line()), i)]
            }
            VKind::Block => {
                let (l1, l2) = doc.lines_of(c.anchor, c.head);
                let (c1, c2) = block_cols(doc, &c);
                (l1..=l2)
                    .map(|l| {
                        let (ls, len) = (doc.line_start(l), doc.line_len(l));
                        let a = ls + c1.min(len);
                        let b = ls + c2.saturating_add(1).min(len);
                        Tgt {
                            range: a..b.max(a),
                            kind: TKind::Block,
                            cur: i,
                        }
                    })
                    .collect()
            }
        }
    }

    pub(crate) fn exec_op(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        op: Op,
        target: &Target,
        cmd: &Cmd,
    ) {
        let doc = self.doc(h);
        let mut tgts = Vec::new();
        {
            let regex = sh.regex();
            let len = doc.len();
            let lookup = |c: char| self.mark_lookup(len, c);
            let env = Env {
                sh,
                doc: &doc,
                viewport: h.viewport(),
                regex: regex.as_ref(),
                mark: &lookup,
            };
            for i in 0..self.cur.len() {
                tgts.extend(self.target_for(&env, i, target, cmd.count, op));
            }
        }
        if tgts.is_empty() {
            return;
        }
        if let (Some(k), Target::Selection | Target::Lines) = (self.vkind(), target) {
            // visual `D` and `X` work on whole lines whatever the mode
            if matches!(target, Target::Lines) {
                tgts = (0..self.cur.len())
                    .map(|i| {
                        let c = self.cur[i];
                        let (l1, l2) = doc.lines_of(c.anchor, c.head);
                        line_tgt(&doc, l1, l2.min(doc.last_line()), i)
                    })
                    .collect();
            }
            let _ = k;
        }
        let times = if self.is_visual() {
            cmd.count.unwrap_or(1)
        } else {
            1
        };
        self.run_op(sh, h, op, tgts, cmd, times);
    }

    fn tgt_text(doc: &Doc, t: &Tgt) -> Register {
        let mut text = doc.slice(t.range.clone());
        match t.kind {
            TKind::Line => {
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                Register::new(text, RegKind::Line)
            }
            TKind::Block => Register::new(text, RegKind::Block),
            TKind::Char => Register::new(text, RegKind::Char),
        }
    }

    fn primary_register(&self, doc: &Doc, tgts: &[Tgt]) -> Register {
        let mine: Vec<&Tgt> = tgts.iter().filter(|t| t.cur == self.primary).collect();
        let mine = if mine.is_empty() {
            tgts.iter().collect()
        } else {
            mine
        };
        if mine.len() == 1 {
            return Self::tgt_text(doc, mine[0]);
        }
        let kind = if mine[0].kind == TKind::Block {
            RegKind::Block
        } else {
            RegKind::Char
        };
        let text = mine
            .iter()
            .map(|t| doc.slice(t.range.clone()))
            .collect::<Vec<_>>()
            .join("\n");
        Register::new(text, kind)
    }

    pub(crate) fn run_op(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        op: Op,
        tgts: Vec<Tgt>,
        cmd: &Cmd,
        times: usize,
    ) {
        let doc = self.doc(h);
        let was_visual = self.vkind();
        let first_cur = |this: &Vim, t: &Tgt| t.cur == this.primary;
        match op {
            Op::Yank => {
                let reg = self.primary_register(&doc, &tgts);
                self.write_register(sh, h, cmd.reg, reg, false);
                self.marks.insert('[', tgts[0].range.start);
                let mut placed: Vec<usize> = Vec::new();
                for t in &tgts {
                    if placed.contains(&t.cur) {
                        continue;
                    }
                    placed.push(t.cur);
                    let c = &mut self.cur[t.cur];
                    let start = t.range.start;
                    let new = if t.kind == TKind::Line {
                        // linewise yanks above the cursor move up, the column stays
                        let line = doc.line_of(start);
                        if start < c.head.min(c.anchor) || was_visual.is_some() {
                            doc.at(line, doc.col_of(c.head.min(c.anchor).max(start)))
                        } else {
                            c.head
                        }
                    } else {
                        start
                    };
                    c.head = new;
                    c.anchor = new;
                }
                if was_visual.is_some() {
                    self.exit_visual_keep(h);
                }
            }
            Op::Delete | Op::Change => {
                if was_visual.is_some() {
                    self.last_visual_snapshot(was_visual);
                }
                let reg = self.primary_register(&doc, &tgts);
                let force = false;
                let _ = force;
                self.write_register(sh, h, cmd.reg, reg, true);
                if op == Op::Change {
                    self.group_begin(h);
                }
                let mut eops = Vec::new();
                let mut seen = Vec::new();
                for t in &tgts {
                    let primary = first_cur(self, t);
                    let mut e = self.delete_eop(&doc, t, op == Op::Change, primary);
                    // the segments of a block leave one cursor, at its top left
                    if t.kind == TKind::Block && op == Op::Delete {
                        if seen.contains(&t.cur) {
                            e.caret = None;
                        }
                        seen.push(t.cur);
                    }
                    eops.push(e);
                }
                if was_visual == Some(VKind::Block) && op == Op::Change {
                    // every block line gets its own cursor at the left edge
                    let n = tgts.len();
                    self.mode = Mode::Normal;
                    self.apply_eops(h, eops);
                    let primary = self.primary.min(n.saturating_sub(1));
                    let dot = Some(cmd.clone());
                    self.start_insert(h, 1, dot, None);
                    if let Some(s) = &mut self.insert {
                        s.collapse = true;
                        s.dot = None;
                    }
                    self.primary = primary;
                    return;
                }
                self.mode = Mode::Normal;
                self.apply_eops(h, eops);
                self.marks.insert('[', self.cur[self.primary].head);
                if op == Op::Change {
                    let dot = cmd.change.then(|| cmd.clone());
                    let shape = self.visual_shape(&doc, was_visual, &tgts);
                    self.start_insert(h, 1, dot, None);
                    if let Some(s) = &mut self.insert {
                        s.visual_shape = shape;
                    }
                }
            }
            Op::Indent | Op::Outdent => {
                let width = h.tab_width();
                let mut eops = Vec::new();
                for t in &tgts {
                    let (l1, l2) = (
                        doc.line_of(t.range.start),
                        doc.line_of(t.range.end.saturating_sub(1).max(t.range.start)),
                    );
                    for l in l1..=l2.min(doc.last_line()) {
                        let ls = doc.line_start(l);
                        let indent_len = doc.indent_of(l).chars().count();
                        let mut e = if op == Op::Indent {
                            if doc.line_len(l) == 0 {
                                continue;
                            }
                            let pad = " ".repeat(width * times);
                            Eop::edit(ls..ls, pad)
                        } else {
                            let ws = doc.indent_of(l);
                            let mut remove = 0;
                            let mut budget = width * times;
                            for ch in ws.chars() {
                                if budget == 0 {
                                    break;
                                }
                                if ch == '\t' {
                                    remove += 1;
                                    budget = budget.saturating_sub(width);
                                } else {
                                    remove += 1;
                                    budget -= 1;
                                }
                            }
                            if remove == 0 {
                                continue;
                            }
                            Eop::edit(ls..ls + remove, "")
                        };
                        if l == l1 {
                            let added = if op == Op::Indent { width * times } else { 0 };
                            let removed = if op == Op::Outdent { e.range.len() } else { 0 };
                            e.caret = Some(Caret::Rel(indent_len + added - removed));
                            e.primary = first_cur(self, t);
                        }
                        eops.push(e);
                    }
                }
                self.mode = Mode::Normal;
                if eops.is_empty() {
                    self.cur_to_starts(&tgts, &doc);
                } else {
                    self.apply_eops(h, eops);
                }
            }
            Op::Format => {
                let t = tgts[0].clone();
                h.command(HostCmd::Format(t.range.clone()));
                self.mode = Mode::Normal;
                self.cur_to_starts(&tgts, &doc);
            }
            Op::Lower | Op::Upper | Op::Toggle => {
                let mut eops = Vec::new();
                let mut seen: Vec<usize> = Vec::new();
                for t in &tgts {
                    let text = doc.slice(t.range.clone());
                    let new: String = match op {
                        Op::Lower => text.to_lowercase(),
                        Op::Upper => text.to_uppercase(),
                        _ => text
                            .chars()
                            .map(|c| {
                                if c.is_lowercase() {
                                    c.to_uppercase().next().unwrap_or(c)
                                } else {
                                    c.to_lowercase().next().unwrap_or(c)
                                }
                            })
                            .collect(),
                    };
                    let mut e = Eop::new(t.range.clone(), new, Caret::Rel(0));
                    e.primary = first_cur(self, t);
                    if t.kind == TKind::Block && seen.contains(&t.cur) {
                        e.caret = None;
                    }
                    seen.push(t.cur);
                    eops.push(e);
                }
                self.mode = Mode::Normal;
                self.apply_eops(h, eops);
            }
            Op::Surround(ch) => {
                self.surround_add(sh, h, ch, tgts);
            }
        }
    }

    fn cur_to_starts(&mut self, tgts: &[Tgt], doc: &Doc) {
        for t in tgts {
            let at = if t.kind == TKind::Line {
                doc.first_non_blank(doc.line_of(t.range.start))
            } else {
                t.range.start
            };
            let c = &mut self.cur[t.cur];
            c.head = at;
            c.anchor = at;
        }
    }

    fn exit_visual_keep(&mut self, h: &mut dyn Host) {
        // cursors were already placed by the operator
        let c = self.cur[self.primary];
        let _ = c;
        self.mode = Mode::Normal;
        let _ = h;
    }

    fn last_visual_snapshot(&mut self, kind: Option<VKind>) {
        if let Some(k) = kind {
            let c = self.cur[self.primary];
            self.last_visual = Some((c.anchor, c.head, k));
            self.marks.insert('<', c.anchor.min(c.head));
            self.marks.insert('>', c.anchor.max(c.head));
        }
    }

    // lines and columns a visual change covered, to repeat it with `.`
    pub(crate) fn visual_shape(
        &self,
        doc: &Doc,
        kind: Option<VKind>,
        tgts: &[Tgt],
    ) -> Option<(VKind, usize, usize)> {
        let k = kind?;
        let t = tgts.first()?;
        let last = tgts.last()?;
        let lines = doc.line_of(last.range.end.saturating_sub(1).max(t.range.start))
            - doc.line_of(t.range.start)
            + 1;
        let cols = if k == VKind::Line {
            0
        } else if lines == 1 || k == VKind::Block {
            t.range.len()
        } else {
            doc.col_of(last.range.end.saturating_sub(1))
        };
        Some((k, lines, cols))
    }

    fn delete_eop(&self, doc: &Doc, t: &Tgt, change: bool, primary: bool) -> Eop {
        let mut e = match t.kind {
            TKind::Line => {
                let (l1, l2) = (
                    doc.line_of(t.range.start),
                    doc.line_of(t.range.end.saturating_sub(1).max(t.range.start)),
                );
                if change {
                    // keep the first line's indent, drop the rest
                    let indent = doc.indent_of(l1);
                    let end = doc.line_end(l2);
                    let n = indent.chars().count();
                    Eop::new(doc.line_start(l1)..end, indent, Caret::Rel(n))
                } else {
                    let mut start = t.range.start;
                    let end = t.range.end;
                    if end == doc.len() && !doc.ends_with_newline() && start > 0 {
                        start -= 1;
                    }
                    let caret = if l2 < doc.last_line() {
                        Caret::Pre(doc.first_non_blank(l2 + 1))
                    } else if l1 > 0 {
                        Caret::Pre(doc.first_non_blank(l1 - 1))
                    } else {
                        Caret::Rel(0)
                    };
                    Eop::new(start..end, "", caret)
                }
            }
            _ => Eop::new(t.range.clone(), "", Caret::Rel(0)),
        };
        e.primary = primary;
        e
    }

    // p and P
    pub(crate) fn paste(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        cmd: &Cmd,
        before: bool,
        cursor_after: bool,
    ) {
        let Some(reg) = self.read_register(sh, h, cmd.reg) else {
            return;
        };
        let n = cmd.count.unwrap_or(1);
        let doc = self.doc(h);
        if self.is_visual() {
            return self.paste_over_selection(sh, h, cmd, reg, before, doc);
        }
        let mut eops = Vec::new();
        for (i, c) in self.cur.iter().enumerate() {
            let line = doc.line_of(c.head);
            let mut e = match reg.kind {
                RegKind::Char | RegKind::Block => {
                    let at = if before || doc.line_len(line) == 0 {
                        c.head
                    } else {
                        (c.head + 1).min(doc.line_end(line))
                    };
                    let body = reg.text.repeat(n);
                    let len = body.chars().count();
                    let caret = if cursor_after {
                        len
                    } else if body.contains('\n') {
                        0
                    } else {
                        len.saturating_sub(1)
                    };
                    Eop::new(at..at, body, Caret::Rel(caret))
                }
                RegKind::Line => {
                    let mut body = reg.text.clone();
                    if !body.ends_with('\n') {
                        body.push('\n');
                    }
                    let body = body.repeat(n);
                    let first_indent = reg
                        .text
                        .chars()
                        .take_while(|c| *c == ' ' || *c == '\t')
                        .count();
                    if before {
                        let at = doc.line_start(line);
                        let caret = if cursor_after {
                            body.chars().count()
                        } else {
                            first_indent
                        };
                        Eop::new(at..at, body, Caret::Rel(caret))
                    } else if line >= doc.last_line() && !doc.ends_with_newline() {
                        let trimmed = body.strip_suffix('\n').unwrap_or(&body);
                        let text = format!("\n{trimmed}");
                        let len = text.chars().count();
                        let caret = if cursor_after { len } else { 1 + first_indent };
                        Eop::new(doc.len()..doc.len(), text, Caret::Rel(caret))
                    } else {
                        let at = doc.next_line_start(line);
                        let caret = if cursor_after {
                            body.chars().count()
                        } else {
                            first_indent
                        };
                        Eop::new(at..at, body, Caret::Rel(caret))
                    }
                }
            };
            e.primary = i == self.primary;
            eops.push(e);
        }
        self.apply_eops(h, eops);
    }

    fn paste_over_selection(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        cmd: &Cmd,
        reg: Register,
        keep_register: bool,
        doc: Doc,
    ) {
        let kind = self.vkind().unwrap_or(VKind::Char);
        let mut eops = Vec::new();
        let mut old = None;
        for i in 0..self.cur.len() {
            for t in self.selection_targets(&doc, i) {
                if old.is_none() && i == self.primary {
                    old = Some(Self::tgt_text(&doc, &t));
                }
                let mut text = reg.text.clone();
                let mut range = t.range.clone();
                match (reg.kind, t.kind) {
                    (RegKind::Line, TKind::Line) => {
                        if range.end == doc.len() && !doc.ends_with_newline() {
                            text = text.trim_end_matches('\n').to_string();
                        }
                    }
                    (RegKind::Line, _) => {
                        text = format!("\n{}\n", text.trim_end_matches('\n'));
                    }
                    (_, TKind::Line) => {
                        // the selected lines give way to the text, the last break stays
                        if range.end > range.start && doc.char_at(range.end - 1) == Some('\n') {
                            range.end -= 1;
                        }
                    }
                    _ => {}
                }
                let len = text.chars().count();
                let caret = if text.contains('\n') {
                    0
                } else {
                    len.saturating_sub(1)
                };
                let mut e = Eop::new(range, text.clone(), Caret::Rel(caret));
                e.primary = i == self.primary;
                eops.push(e);
            }
        }
        let _ = kind;
        // the replaced text becomes the unnamed register unless P was used
        if let (Some(o), false) = (old, keep_register) {
            self.write_register(sh, h, None, o, true);
        }
        self.last_visual_snapshot(self.vkind());
        self.mode = Mode::Normal;
        let _ = cmd;
        self.apply_eops(h, eops);
    }

    // J and gJ over `count` lines, or the selected lines
    pub(crate) fn join(&mut self, h: &mut dyn Host, count: Option<usize>, spaces: bool) {
        let doc = self.doc(h);
        let mut eops = Vec::new();
        for (i, c) in self.cur.iter().enumerate() {
            let (first, mut last) = if self.is_visual() {
                let (l1, l2) = doc.lines_of(c.anchor, c.head);
                (l1, if l1 == l2 { l1 + 1 } else { l2 })
            } else {
                let l = doc.line_of(c.head);
                (l, l + count.unwrap_or(2).max(2) - 1)
            };
            last = last.min(doc.last_line());
            if last <= first {
                continue;
            }
            let mut text = doc.line_text(first);
            let mut caret = 0;
            for l in first + 1..=last {
                let next = doc.line_text(l);
                if spaces {
                    let trimmed = next.trim_start();
                    let ends_blank = text.ends_with(' ') || text.ends_with('\t');
                    let add_space = !text.is_empty()
                        && !trimmed.is_empty()
                        && !ends_blank
                        && !trimmed.starts_with(')');
                    caret = text.chars().count();
                    if !add_space && !trimmed.is_empty() && ends_blank {
                        caret = text.chars().count().saturating_sub(1);
                    }
                    if add_space {
                        text.push(' ');
                    }
                    text.push_str(trimmed);
                } else {
                    caret = text.chars().count();
                    text.push_str(&next);
                }
            }
            let range = doc.line_start(first)..doc.line_end(last);
            let mut e = Eop::new(range, text, Caret::Rel(caret));
            e.primary = i == self.primary;
            eops.push(e);
        }
        if self.is_visual() {
            self.exit_visual_mode_only();
        }
        self.apply_eops(h, eops);
    }

    pub(crate) fn exit_visual_mode_only(&mut self) {
        if let Some(kind) = self.vkind() {
            let c = self.cur[self.primary];
            self.last_visual = Some((c.anchor, c.head, kind));
        }
        self.mode = Mode::Normal;
    }

    pub(crate) fn replace_chars(&mut self, h: &mut dyn Host, ch: char, count: usize) {
        let doc = self.doc(h);
        let mut eops = Vec::new();
        if self.is_visual() {
            for i in 0..self.cur.len() {
                for (k, t) in self.selection_targets(&doc, i).into_iter().enumerate() {
                    let text: String = doc
                        .slice(t.range.clone())
                        .chars()
                        .map(|c| if c == '\n' { c } else { ch })
                        .collect();
                    let mut e = Eop::new(t.range.clone(), text, Caret::Rel(0));
                    e.primary = i == self.primary;
                    if k > 0 {
                        e.caret = None;
                    }
                    eops.push(e);
                }
            }
            self.exit_visual_mode_only();
            self.apply_eops(h, eops);
            return;
        }
        for (i, c) in self.cur.iter().enumerate() {
            let line = doc.line_of(c.head);
            let end = doc.line_end(line);
            if c.head + count > end {
                continue;
            }
            let mut e = if ch == '\n' {
                Eop::new(c.head..c.head + count, "\n", Caret::Rel(1))
            } else {
                Eop::new(
                    c.head..c.head + count,
                    ch.to_string().repeat(count),
                    Caret::Rel(count - 1),
                )
            };
            e.primary = i == self.primary;
            eops.push(e);
        }
        self.apply_eops(h, eops);
    }

    pub(crate) fn toggle_chars(&mut self, h: &mut dyn Host, count: usize) {
        let doc = self.doc(h);
        let mut eops = Vec::new();
        for (i, c) in self.cur.iter().enumerate() {
            let line = doc.line_of(c.head);
            let end = (c.head + count).min(doc.line_end(line));
            if end <= c.head {
                continue;
            }
            let text: String = doc
                .slice(c.head..end)
                .chars()
                .map(|c| {
                    if c.is_lowercase() {
                        c.to_uppercase().next().unwrap_or(c)
                    } else {
                        c.to_lowercase().next().unwrap_or(c)
                    }
                })
                .collect();
            let mut e = Eop::new(c.head..end, text, Caret::Rel(end - c.head));
            e.primary = i == self.primary;
            eops.push(e);
        }
        self.apply_eops(h, eops);
    }

    // ctrl-a and ctrl-x on the number at or after the cursor
    pub(crate) fn increment(&mut self, h: &mut dyn Host, delta: isize) {
        let doc = self.doc(h);
        let re = regex::Regex::new(r"0[xX][0-9a-fA-F]+|-?\d+").expect("static pattern");
        let mut eops = Vec::new();
        for (i, c) in self.cur.iter().enumerate() {
            let line = doc.line_of(c.head);
            let text = doc.line_text(line);
            let col = doc.col_of(c.head);
            let byte_col: usize = text.chars().take(col).map(char::len_utf8).sum();
            let Some(m) = re.find_iter(&text).find(|m| m.end() > byte_col) else {
                continue;
            };
            let s = m.as_str();
            let new = if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                let v = i128::from_str_radix(hex, 16).unwrap_or(0) + delta as i128;
                let upper = hex.chars().any(|c| c.is_ascii_uppercase());
                let body = if upper {
                    format!("{:X}", v.max(0))
                } else {
                    format!("{:x}", v.max(0))
                };
                format!("{}{:0>w$}", &s[..2], body, w = hex.len())
            } else {
                let v: i128 = s.parse().unwrap_or(0);
                let digits = s.trim_start_matches('-');
                let new = v + delta as i128;
                let mut out = new.abs().to_string();
                // leading zeros keep their width
                if digits.len() > 1 && digits.starts_with('0') {
                    out = format!("{:0>w$}", out, w = digits.len());
                }
                if new < 0 { format!("-{out}") } else { out }
            };
            let start = doc.line_start(line) + text[..m.start()].chars().count();
            let end = start + s.chars().count();
            let len = new.chars().count();
            let mut e = Eop::new(start..end, new, Caret::Rel(len.saturating_sub(1)));
            e.primary = i == self.primary;
            eops.push(e);
        }
        if self.is_visual() {
            self.exit_visual_mode_only();
        }
        self.apply_eops(h, eops);
    }
}

// the o_v rules for an exclusive motion that ends in column 0 of a later line
fn exclusive_range(doc: &Doc, s: usize, e: usize, cur: usize) -> Tgt {
    if e > s && doc.col_of(e) == 0 && doc.line_of(e) > doc.line_of(s) {
        let sl = doc.line_of(s);
        let before: usize = doc
            .line_chars(sl)
            .take(doc.col_of(s))
            .filter(|c| *c != ' ' && *c != '\t')
            .count();
        let el = doc.line_of(e);
        if before == 0 {
            return line_tgt(doc, sl, el - 1, cur);
        }
        return Tgt {
            range: s..doc.line_end(el - 1),
            kind: TKind::Char,
            cur,
        };
    }
    Tgt {
        range: s..e,
        kind: TKind::Char,
        cur,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_motions_ending_in_column_zero_back_off() {
        let doc = Doc::of("foo\nbar\nbaz");
        // from the start of a line: linewise
        let t = exclusive_range(&doc, 0, 4, 0);
        assert_eq!(t.kind, TKind::Line);
        assert_eq!(t.range, 0..4);
        // from the middle: up to the end of the previous line
        let t = exclusive_range(&doc, 1, 4, 0);
        assert_eq!(t.kind, TKind::Char);
        assert_eq!(t.range, 1..3);
    }
}
