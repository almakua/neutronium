use crate::{
    doc::Doc,
    engine::{Cur, Dot, Mode, SearchState, Shared, VKind, Vim},
    host::{Host, HostCmd, Scroll},
    key::Key,
    motion::{self, Kind, Motion},
    object,
    ops::{Caret, Env, Eop},
    parse::{Act, Cmd, CmdKind, InsertAt, Op, Pos, Target},
};

impl Vim {
    pub(crate) fn run_command(&mut self, sh: &mut Shared, h: &mut dyn Host, cmd: Cmd) {
        if cmd.needs_pattern {
            self.open_search(&cmd);
            return;
        }
        let doc = self.doc(h);
        self.shape = None;
        if self.is_visual() && cmd.change {
            self.shape = self.current_shape(&doc);
        }
        let before_mode = self.mode;
        match cmd.kind.clone() {
            CmdKind::Motion(m) => self.exec_motion(sh, h, &m, &cmd),
            CmdKind::Op(op, target) => {
                self.exec_op(sh, h, op, &target, &cmd);
            }
            CmdKind::Act(act) => self.exec_act(sh, h, act, &cmd),
        }
        // a change that does not wait for typed text is repeatable right away
        if cmd.change
            && !matches!(self.mode, Mode::Insert | Mode::Replace)
            && !(self.mode == Mode::Normal && self.once)
            && !self.is_dot_cmd(&cmd)
            && before_mode != Mode::Insert
        {
            sh.dot = Some(Dot {
                count: cmd.count,
                keys: cmd.dot_keys.clone(),
                text: None,
                visual: self.shape,
            });
        }
    }

    fn is_dot_cmd(&self, cmd: &Cmd) -> bool {
        matches!(cmd.kind, CmdKind::Act(Act::Dot))
    }

    fn current_shape(&self, doc: &Doc) -> Option<(VKind, usize, usize)> {
        let kind = self.vkind()?;
        let c = self.cur[self.primary];
        let (l1, l2) = doc.lines_of(c.anchor, c.head);
        let lines = l2 - l1 + 1;
        let cols = match kind {
            VKind::Line => 0,
            VKind::Char if lines == 1 => c.anchor.abs_diff(c.head) + 1,
            VKind::Char => doc.col_of(c.anchor.max(c.head)) + 1,
            VKind::Block => {
                let (a, b) = (doc.col_of(c.anchor), doc.col_of(c.head));
                a.abs_diff(b) + 1
            }
        };
        Some((kind, lines, cols))
    }

    pub(crate) fn push_jump(&mut self, at: usize) {
        if self.jumps.last() != Some(&at) {
            self.jumps.push(at);
        }
        if self.jumps.len() > 100 {
            self.jumps.remove(0);
        }
        self.jump_ix = self.jumps.len();
    }

    pub(crate) fn exec_motion(&mut self, sh: &mut Shared, h: &mut dyn Host, m: &Motion, cmd: &Cmd) {
        let doc = self.doc(h);
        let mut m = m.clone();
        if let Motion::WordSearch { forward } = m {
            let Some(word) = self.word_under_cursor(&doc) else {
                return;
            };
            sh.search = Some(SearchState {
                pattern: word,
                forward,
            });
            sh.hl_search = true;
            m = Motion::Search {
                pattern: String::new(),
                forward,
            };
        }
        if let Motion::Search { pattern, forward } = &m
            && !pattern.is_empty()
        {
            sh.search = Some(SearchState {
                pattern: pattern.clone(),
                forward: *forward,
            });
            sh.hl_search = true;
            sh.regs.last_search = pattern.clone();
        }
        if let Motion::Find { ch, forward, till } = m {
            sh.last_find = Some((ch, forward, till));
        }
        if matches!(m, Motion::SearchNext { .. }) {
            sh.hl_search = true;
        }
        let regex = sh.regex();
        let len = doc.len();
        let viewport = h.viewport();
        let mut results = Vec::new();
        for i in 0..self.cur.len() {
            let c = self.cur[i];
            let res = if matches!(m, Motion::VisualDown | Motion::VisualUp) {
                let rows = cmd.count.unwrap_or(1) as isize;
                let rows = if m == Motion::VisualUp { -rows } else { rows };
                let (to, goal) = h.move_rows(c.head, c.goal, rows);
                Some(motion::Res {
                    pos: to,
                    kind: Kind::Exclusive,
                    goal: Some(goal),
                    jump: false,
                    eol: false,
                })
            } else {
                let lookup = |name: char| self.mark_lookup(len, name);
                let env = Env {
                    sh,
                    doc: &doc,
                    viewport,
                    regex: regex.as_ref(),
                    mark: &lookup,
                };
                motion::eval(&m, &env.ctx(&c, cmd.count, false))
            };
            results.push(res);
        }
        let mut jumped = false;
        let visual = self.is_visual();
        for (i, res) in results.into_iter().enumerate() {
            let Some(res) = res else { continue };
            let c = &mut self.cur[i];
            if res.jump && !jumped {
                jumped = true;
                let from = c.head;
                self.push_jump(from);
            }
            let c = &mut self.cur[i];
            let mut pos = res.pos;
            if res.eol && visual {
                pos = doc.line_end(doc.line_of(pos));
            } else if visual {
                let line = doc.line_of(pos.min(len)).min(doc.last_line());
                let max = doc
                    .line_end(line)
                    .saturating_sub(1)
                    .max(doc.line_start(line));
                pos = pos.min(max);
            }
            c.head = pos;
            if !visual {
                c.anchor = pos;
            }
            c.goal = res.goal;
        }
    }

    pub(crate) fn word_under_cursor(&self, doc: &Doc) -> Option<String> {
        let pos = self.cur[self.primary].head;
        let line = doc.line_of(pos);
        let chars: Vec<char> = doc.line_chars(line).collect();
        let col = doc.col_of(pos);
        let is_kw = |c: char| crate::doc::is_word(c);
        // the keyword under or after the cursor, else the next run of other non blanks
        let mut start = col;
        while start < chars.len() && !is_kw(chars[start]) {
            start += 1;
        }
        if start < chars.len() {
            let mut a = start;
            if col <= start && col < chars.len() && is_kw(chars[col]) {
                a = col;
            }
            while a > 0 && is_kw(chars[a - 1]) {
                a -= 1;
            }
            let mut b = start;
            while b < chars.len() && is_kw(chars[b]) {
                b += 1;
            }
            let word: String = chars[a..b].iter().collect();
            return Some(format!("\\<{}\\>", escape_pattern(&word)));
        }
        let mut s = col;
        while s < chars.len() && chars[s].is_whitespace() {
            s += 1;
        }
        let e = (s..chars.len())
            .find(|i| chars[*i].is_whitespace())
            .unwrap_or(chars.len());
        (s < e).then(|| escape_pattern(&chars[s..e].iter().collect::<String>()))
    }

    fn enter_visual(&mut self, kind: VKind) {
        for c in &mut self.cur {
            c.anchor = c.head;
        }
        self.mode = Mode::Visual(kind);
    }

    pub(crate) fn exec_act(&mut self, sh: &mut Shared, h: &mut dyn Host, act: Act, cmd: &Cmd) {
        let count = cmd.count.unwrap_or(1);
        let doc = self.doc(h);
        match act {
            Act::Insert(at) => self.do_insert(sh, h, at, cmd),
            Act::Replace => self.start_replace(h, Some(cmd.clone())),
            Act::Visual(kind) => match self.vkind() {
                Some(k) if k == kind => self.exit_visual(h),
                Some(_) => self.mode = Mode::Visual(kind),
                None => self.enter_visual(kind),
            },
            Act::DeleteChar { back } => {
                let m = if back { Motion::Left } else { Motion::Right };
                self.exec_op(sh, h, Op::Delete, &Target::Motion(m), cmd);
            }
            Act::Subst { line } => {
                let empty = self
                    .cur
                    .iter()
                    .all(|c| doc.line_len(doc.line_of(c.head)) == 0);
                if empty && !line {
                    self.group_begin(h);
                    self.start_insert(h, 1, Some(cmd.clone()), None);
                    return;
                }
                let target = if line {
                    Target::Lines
                } else {
                    Target::Motion(Motion::Right)
                };
                self.exec_op(sh, h, Op::Change, &target, cmd);
            }
            Act::ReplaceChar(ch) => self.replace_chars(h, ch, count),
            Act::Paste {
                before,
                cursor_after,
            } => self.paste(sh, h, cmd, before, cursor_after),
            Act::Join { spaces } => self.join(h, cmd.count, spaces),
            Act::Undo => self.undo(h, false, count),
            Act::Redo => self.undo(h, true, count),
            Act::Dot => self.replay_dot(sh, h, cmd.count),
            Act::Record(r) => {
                if sh.recording.is_none() {
                    sh.recording = Some((r, Vec::new()));
                }
            }
            Act::Macro(r) => self.run_macro(sh, h, r, count),
            Act::MacroLast => {
                if let Some(r) = sh.last_macro {
                    self.run_macro(sh, h, r, count);
                }
            }
            Act::ToEnd(op) => {
                let target = if op == Op::Yank {
                    Target::Lines
                } else {
                    Target::Motion(Motion::LineEnd)
                };
                if op == Op::Change {
                    let empty = self
                        .cur
                        .iter()
                        .all(|c| doc.line_len(doc.line_of(c.head)) == 0);
                    if empty {
                        self.start_insert(h, 1, Some(cmd.clone()), None);
                        return;
                    }
                }
                self.exec_op(sh, h, op, &target, cmd);
            }
            Act::ToggleCase => self.toggle_chars(h, count),
            Act::Incr(d) => self.increment(h, d * count as isize),
            Act::SetMark(c) => {
                let at = self.cur[self.primary].head;
                self.marks.insert(c, at);
            }
            Act::ScrollTo {
                pos,
                first_non_blank,
            } => {
                h.scroll(match pos {
                    Pos::Center => Scroll::Center,
                    Pos::Top => Scroll::Top,
                    Pos::Bottom => Scroll::Bottom,
                });
                if first_non_blank {
                    for c in &mut self.cur {
                        c.head = doc.first_non_blank(doc.line_of(c.head));
                        c.anchor = c.head;
                    }
                }
            }
            Act::ScrollLines(d) => {
                h.scroll(Scroll::By(d * count as isize));
                self.keep_in_view(h, &doc);
            }
            Act::ScrollHalf(d) => {
                let (top, bottom) = h.viewport();
                let rows = bottom.saturating_sub(top).div_ceil(2).max(1) * count;
                self.scroll_cursor(h, &doc, d * rows as isize);
            }
            Act::ScrollPage(d) => {
                let (top, bottom) = h.viewport();
                let rows = bottom.saturating_sub(top).max(1) * count;
                self.scroll_cursor(h, &doc, d * rows as isize);
            }
            Act::Reselect => {
                if let Some((a, b, k)) = self.last_visual {
                    self.mode = Mode::Visual(k);
                    self.cur = vec![Cur {
                        anchor: a.min(doc.len()),
                        head: b.min(doc.len()),
                        goal: None,
                    }];
                    self.primary = 0;
                }
            }
            Act::Colon => {
                let prefill = if self.is_visual() {
                    self.exit_visual(h);
                    "'<,'>"
                } else if let Some(n) = cmd.count {
                    // a count before `:` makes a range
                    if n == 1 { "." } else { "" }
                } else {
                    ""
                };
                let prefill = match cmd.count {
                    Some(n) if n > 1 => format!(".,.+{}", n - 1),
                    _ => prefill.to_string(),
                };
                self.open_cmdline(':', &prefill);
            }
            Act::RepeatSubst => {
                let line = doc.line_of(self.cur[self.primary].head);
                if let Err(e) = self.repeat_substitute(sh, h, (line, line)) {
                    h.command(HostCmd::Message(e));
                }
            }
            Act::Definition => {
                let at = self.cur[self.primary].head;
                self.push_jump(at);
                h.command(HostCmd::Definition);
            }
            Act::Declaration => {
                let at = self.cur[self.primary].head;
                self.push_jump(at);
                h.command(HostCmd::Declaration);
            }
            Act::Hover => {
                h.command(HostCmd::Hover);
            }
            Act::JumpBack => self.jump_back(h, count),
            Act::JumpForward => self.jump_forward(h, count),
            Act::Window(c) => {
                let cmd = match c {
                    'h' | 'j' | 'k' | 'l' => Some(HostCmd::FocusPane(c)),
                    'w' => Some(HostCmd::FocusPane('l')),
                    'W' => Some(HostCmd::FocusPane('h')),
                    's' | 'S' => Some(HostCmd::SplitDown),
                    'v' => Some(HostCmd::SplitRight),
                    'c' | 'q' => Some(HostCmd::Close { force: false }),
                    _ => None,
                };
                if let Some(cmd) = cmd {
                    h.command(cmd);
                }
            }
            Act::SaveClose => {
                h.command(HostCmd::Save);
                h.command(HostCmd::Close { force: false });
            }
            Act::CloseNoSave => {
                h.command(HostCmd::Close { force: true });
            }
            Act::SurroundDelete(c) => self.surround_delete(h, c),
            Act::SurroundChange(old, new) => self.surround_change(sh, h, old, new),
            Act::Swap { corner } => {
                for c in &mut self.cur {
                    if corner && self.mode == Mode::Visual(VKind::Block) {
                        let (a, b) = (doc.col_of(c.anchor), doc.col_of(c.head));
                        let (la, lb) = (doc.line_of(c.anchor), doc.line_of(c.head));
                        c.anchor = doc.at(la, b);
                        c.head = doc.at(lb, a);
                    } else {
                        std::mem::swap(&mut c.anchor, &mut c.head);
                    }
                }
            }
            Act::BlockInsert { append } => self.visual_insert(sh, h, append, cmd),
            Act::VisualObject(obj, around) => {
                let mut to_line = false;
                for c in &mut self.cur {
                    let forward = c.head >= c.anchor;
                    let pos = if c.anchor == c.head {
                        c.head
                    } else if forward {
                        c.head + 1
                    } else {
                        c.head.saturating_sub(1)
                    };
                    let Some(f) = object::select(&doc, &obj, around, pos, count) else {
                        continue;
                    };
                    if f.range.is_empty() {
                        continue;
                    }
                    if c.anchor == c.head {
                        c.anchor = f.range.start;
                        c.head = f.range.end - 1;
                    } else if forward {
                        c.head = f.range.end - 1;
                    } else {
                        c.head = f.range.start;
                    }
                    to_line |= f.linewise;
                }
                if to_line && self.mode == Mode::Visual(VKind::Char) {
                    self.mode = Mode::Visual(VKind::Line);
                }
            }
            Act::VisualSurround(ch) => {
                let mut tgts = Vec::new();
                for i in 0..self.cur.len() {
                    tgts.extend(self.selection_targets(&doc, i));
                }
                self.mode = Mode::Normal;
                self.surround_add(sh, h, ch, tgts);
            }
            Act::Exit => {}
        }
    }

    fn keep_in_view(&mut self, h: &mut dyn Host, doc: &Doc) {
        let (top, bottom) = h.viewport();
        let visual = self.is_visual();
        for c in &mut self.cur {
            let line = doc.line_of(c.head);
            let target = line.clamp(top, bottom.max(top)).min(doc.last_line());
            if target != line {
                let col = c.goal.unwrap_or(doc.col_of(c.head));
                c.head = doc.at(target, col);
                if !visual {
                    c.anchor = c.head;
                }
            }
        }
    }

    fn scroll_cursor(&mut self, h: &mut dyn Host, doc: &Doc, rows: isize) {
        h.scroll(Scroll::By(rows));
        let last = doc.last_line() as isize;
        let visual = self.is_visual();
        for c in &mut self.cur {
            let line = doc.line_of(c.head) as isize;
            let target = (line + rows).clamp(0, last) as usize;
            let col = c.goal.unwrap_or(doc.col_of(c.head));
            c.head = doc.at(target, col);
            if !visual {
                c.anchor = c.head;
            }
            c.goal = Some(col);
        }
    }

    pub(crate) fn jump_back(&mut self, h: &mut dyn Host, count: usize) {
        let here = self.cur[self.primary].head;
        if self.jump_ix >= self.jumps.len() {
            if self.jumps.last() != Some(&here) {
                self.jumps.push(here);
            }
            self.jump_ix = self.jumps.len() - 1;
        }
        if self.jump_ix < count {
            h.command(HostCmd::NavBack);
            return;
        }
        self.jump_ix -= count;
        let at = self.jumps[self.jump_ix];
        self.set_head(h, at);
    }

    pub(crate) fn jump_forward(&mut self, h: &mut dyn Host, count: usize) {
        if self.jump_ix + count < self.jumps.len() {
            self.jump_ix += count;
            let at = self.jumps[self.jump_ix];
            self.set_head(h, at);
        } else {
            h.command(HostCmd::NavForward);
        }
    }

    pub(crate) fn set_head(&mut self, h: &mut dyn Host, at: usize) {
        let doc = self.doc(h);
        let at = at.min(doc.len());
        self.cur = vec![Cur::at(at)];
        self.primary = 0;
        self.sel_dirty = true;
    }

    fn do_insert(&mut self, _sh: &mut Shared, h: &mut dyn Host, at: InsertAt, cmd: &Cmd) {
        let doc = self.doc(h);
        let count = cmd.count.unwrap_or(1);
        let dot = cmd.change.then(|| cmd.clone());
        match at {
            InsertAt::Here => {}
            InsertAt::After => {
                for c in &mut self.cur {
                    let line = doc.line_of(c.head);
                    if doc.line_len(line) > 0 {
                        c.head = (c.head + 1).min(doc.line_end(line));
                    }
                }
            }
            InsertAt::LineStart => {
                for c in &mut self.cur {
                    let line = doc.line_of(c.head);
                    let blanks = doc.indent_of(line).chars().count();
                    c.head = doc.line_start(line) + blanks;
                }
            }
            InsertAt::LineEnd => {
                for c in &mut self.cur {
                    c.head = doc.line_end(doc.line_of(c.head));
                }
            }
            InsertAt::Column0 => {
                for c in &mut self.cur {
                    c.head = doc.line_start(doc.line_of(c.head));
                }
            }
            InsertAt::LastInsert => {
                if let Some(p) = self.last_insert_pos {
                    self.cur = vec![Cur::at(p.min(doc.len()))];
                    self.primary = 0;
                }
            }
            InsertAt::Below => {
                self.group_begin(h);
                self.mode = Mode::Insert;
                let heads: Vec<crate::host::Sel> = self
                    .cur
                    .iter()
                    .map(|c| crate::host::Sel::cursor(doc.line_end(doc.line_of(c.head))))
                    .collect();
                h.set_selections(heads, self.primary);
                self.ins_action(h, crate::host::InsertAction::Newline);
                self.refresh(h);
                self.start_insert(h, count, dot, Some(true));
                return;
            }
            InsertAt::Above => {
                self.group_begin(h);
                let mut eops = Vec::new();
                for (i, c) in self.cur.iter().enumerate() {
                    let line = doc.line_of(c.head);
                    let indent = doc.indent_of(line);
                    let n = indent.chars().count();
                    let start = doc.line_start(line);
                    let mut e = Eop::new(start..start, format!("{indent}\n"), Caret::Rel(n));
                    e.primary = i == self.primary;
                    eops.push(e);
                }
                self.apply_eops(h, eops);
                self.mode = Mode::Insert;
                self.start_insert(h, count, dot, Some(false));
                return;
            }
        }
        self.start_insert(h, count, dot, None);
    }

    fn visual_insert(&mut self, sh: &mut Shared, h: &mut dyn Host, append: bool, cmd: &Cmd) {
        let _ = sh;
        let doc = self.doc(h);
        let c = self.cur[self.primary];
        let kind = self.vkind().unwrap_or(VKind::Char);
        self.last_visual = Some((c.anchor, c.head, kind));
        if kind != VKind::Block {
            let (s, e) = (c.anchor.min(c.head), c.anchor.max(c.head));
            self.mode = Mode::Normal;
            let at = if append { (e + 1).min(doc.len()) } else { s };
            self.cur = vec![Cur::at(at)];
            self.primary = 0;
            self.start_insert(h, 1, Some(cmd.clone()), None);
            return;
        }
        let (l1, l2) = doc.lines_of(c.anchor, c.head);
        let (c1, c2) = crate::engine::block_cols(&doc, &c);
        let eol = c.goal == Some(usize::MAX);
        self.mode = Mode::Normal;
        let column = |len: usize| if eol { len } else { c2 + 1 };
        if append {
            // short lines are padded up to the column
            let pads: Vec<Eop> = (l1..=l2)
                .filter(|l| doc.line_len(*l) < column(doc.line_len(*l)))
                .map(|l| {
                    let len = doc.line_len(l);
                    Eop::edit(
                        doc.line_end(l)..doc.line_end(l),
                        " ".repeat(column(len) - len),
                    )
                })
                .collect();
            if !pads.is_empty() {
                self.group_begin(h);
                self.apply_eops(h, pads);
            }
        }
        let doc = self.doc(h);
        let mut at = Vec::new();
        for l in l1..=l2 {
            let (ls, len) = (doc.line_start(l), doc.line_len(l));
            if append {
                at.push(ls + column(len));
            } else if len > c1 {
                at.push(ls + c1);
            }
        }
        if at.is_empty() {
            return;
        }
        self.start_block_insert(h, at, 0);
    }

    pub(crate) fn undo(&mut self, h: &mut dyn Host, redo: bool, count: usize) {
        self.group_end(h);
        for _ in 0..count {
            let ok = if redo { h.redo() } else { h.undo() };
            if !ok {
                break;
            }
        }
        let (sels, _) = h.selections();
        let doc = self.doc(h);
        let mut cur: Vec<Cur> = sels
            .iter()
            .map(|s| Cur::at(doc.clamp_cursor(s.anchor.min(s.head))))
            .collect();
        cur.dedup_by_key(|c| c.head);
        self.cur = cur;
        self.primary = 0;
        self.mode = Mode::Normal;
        self.sel_dirty = true;
    }

    pub(crate) fn replay_dot(&mut self, sh: &mut Shared, h: &mut dyn Host, count: Option<usize>) {
        let Some(dot) = sh.dot.clone() else { return };
        let count = count.or(dot.count);
        self.compound_begin(h);
        let doc = self.doc(h);
        if let Some((kind, lines, cols)) = dot.visual {
            let c = self.cur[self.primary];
            let line = doc.line_of(c.head);
            let col = doc.col_of(c.head);
            let end_line = (line + lines - 1).min(doc.last_line());
            let head = match kind {
                VKind::Line => doc.at(end_line, col),
                VKind::Char if lines == 1 => c.head + cols.saturating_sub(1),
                VKind::Char => doc.at(end_line, cols.saturating_sub(1)),
                VKind::Block => doc.at(end_line, col + cols.saturating_sub(1)),
            };
            self.cur = vec![Cur {
                anchor: c.head,
                head,
                goal: None,
            }];
            self.primary = 0;
            self.mode = Mode::Visual(kind);
        }
        let mut keys: Vec<Key> = Vec::new();
        if let Some(n) = count {
            keys.extend(n.to_string().chars().map(Key::ch));
        }
        keys.extend(dot.keys.iter().copied());
        self.replay = true;
        for k in keys {
            self.plain(sh, h, k, true);
        }
        self.replay = false;
        match self.mode {
            Mode::Insert => {
                if let Some(t) = &dot.text {
                    self.flush_cursors(h);
                    self.ins_text(h, t, false);
                    self.refresh(h);
                }
                self.exit_insert(sh, h);
            }
            Mode::Replace => {
                if let Some(t) = &dot.text {
                    for ch in t.chars() {
                        self.replace_key(sh, h, Key::ch(ch));
                    }
                }
                self.exit_replace(sh, h);
            }
            _ => {}
        }
        self.compound_end(h);
    }
}

fn escape_pattern(word: &str) -> String {
    let mut out = String::new();
    for c in word.chars() {
        if "\\/.*$^~[]".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
