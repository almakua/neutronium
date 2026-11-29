use crate::{
    engine::{Cur, Dot, InsertSession, Mode, Shared, Vim},
    host::{Host, InsertAction, Sel},
    key::{Code, Key},
    ops::{Caret, Eop},
    parse::Cmd,
};

impl Vim {
    pub(crate) fn ins_text(&mut self, h: &mut dyn Host, text: &str, pairs: bool) {
        let edits = h.insert_text(text, pairs);
        self.map_edits(&edits);
    }

    pub(crate) fn ins_action(&mut self, h: &mut dyn Host, action: InsertAction) {
        let edits = h.insert_action(action);
        self.map_edits(&edits);
    }

    // re-read the selections the host holds, needed after the host edited on its own
    // gives the host the cursors the engine moved, before it inserts anything
    pub(crate) fn flush_cursors(&mut self, h: &mut dyn Host) {
        if self.sel_dirty && matches!(self.mode, Mode::Insert | Mode::Replace) {
            let doc = self.doc(h);
            let sels = self
                .cur
                .iter()
                .map(|c| Sel::cursor(c.head.min(doc.len())))
                .collect();
            h.set_selections(sels, self.primary.min(self.cur.len().saturating_sub(1)));
            self.sel_dirty = false;
        }
    }

    pub(crate) fn refresh(&mut self, h: &mut dyn Host) {
        self.synced = false;
        let (sels, primary) = h.selections();
        let doc = self.doc(h);
        match self.mode {
            Mode::Insert | Mode::Replace => {
                self.cur = sels.iter().map(|s| Cur::at(s.head)).collect();
            }
            _ => {
                self.cur = sels
                    .iter()
                    .map(|s| Cur::at(doc.clamp_cursor(s.head)))
                    .collect();
            }
        }
        self.primary = primary.min(self.cur.len().saturating_sub(1));
        self.projected = sels;
        self.synced = true;
    }

    pub(crate) fn start_insert(
        &mut self,
        h: &mut dyn Host,
        count: usize,
        dot: Option<Cmd>,
        lines: Option<bool>,
    ) {
        let doc = self.doc(h);
        self.mode = Mode::Insert;
        let head = self.cur[self.primary].head;
        let shape = self.insert.take().and_then(|s| s.visual_shape);
        self.insert = Some(InsertSession {
            start: head,
            len0: doc.len(),
            count,
            lines,
            dot,
            visual_shape: shape,
            typed: String::new(),
            replaced: Vec::new(),
            rec_pos: head,
            collapse: false,
            block: false,
        });
        self.sel_dirty = true;
        self.group_begin(h);
    }

    pub(crate) fn insert_key(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        key: Key,
        synthetic: bool,
    ) -> bool {
        if self.waiting_register {
            self.waiting_register = false;
            if let Some(c) = key.char()
                && let Some(reg) = self.read_register(sh, h, Some(c))
            {
                self.flush_cursors(h);
                self.ins_text(h, &reg.text, false);
                self.refresh(h);
            }
            return true;
        }
        if key.is_esc() || key.is_ctrl('c') {
            if h.popup_open() && !synthetic {
                return false;
            }
            self.exit_insert(sh, h);
            return true;
        }
        if key.is_ctrl('o') {
            self.refresh(h);
            self.once = true;
            self.mode = Mode::Normal;
            return true;
        }
        if key.ctrl {
            let action = match key.code {
                Code::Char('w') => Some(InsertAction::DeleteWordBack),
                Code::Char('u') => Some(InsertAction::DeleteLineBack),
                Code::Char('h') => Some(InsertAction::Backspace),
                Code::Char('t') => Some(InsertAction::Indent),
                Code::Char('d') => Some(InsertAction::Outdent),
                Code::Char('r') => {
                    self.waiting_register = true;
                    return true;
                }
                _ => None,
            };
            return match action {
                Some(a) => {
                    self.flush_cursors(h);
                    self.ins_action(h, a);
                    self.refresh(h);
                    true
                }
                None => false,
            };
        }
        if !synthetic {
            return false;
        }
        self.flush_cursors(h);
        match key.code {
            Code::Char(c) => self.ins_text(h, &c.to_string(), c != '\n'),
            Code::Enter => self.ins_action(h, InsertAction::Newline),
            Code::Backspace => self.ins_action(h, InsertAction::Backspace),
            Code::Tab => self.ins_action(h, InsertAction::Indent),
            _ => return true,
        }
        self.refresh(h);
        true
    }

    // what was inserted since the session began, when it was a plain insertion
    fn inserted_text(&self, doc: &crate::doc::Doc) -> Option<String> {
        let s = self.insert.as_ref()?;
        let head = self.cur.get(self.primary)?.head;
        let grew = doc.len() as isize - s.len0 as isize;
        (self.cur.len() == 1 && head >= s.start && grew == (head - s.start) as isize)
            .then(|| doc.slice(s.start..head))
    }

    pub(crate) fn exit_insert(&mut self, sh: &mut Shared, h: &mut dyn Host) {
        self.flush_cursors(h);
        self.refresh(h);
        let doc = self.doc(h);
        let text = self.inserted_text(&doc);
        let session = self.insert.take();
        if let (Some(s), Some(t)) = (&session, &text)
            && s.count > 1
            && !t.is_empty()
        {
            let indent = doc.indent_of(doc.line_of(self.cur[self.primary].head));
            let one = if s.lines.is_some() {
                format!("\n{indent}{t}")
            } else {
                t.clone()
            };
            self.flush_cursors(h);
            self.ins_text(h, &one.repeat(s.count - 1), false);
            self.refresh(h);
        }
        if let Some(t) = &text {
            sh.regs.last_insert = t.clone();
        }
        let doc = self.doc(h);
        let collapse = session.as_ref().is_some_and(|s| s.collapse);
        if let Some(c) = self.cur.get(self.primary) {
            self.last_insert_pos = Some(c.head);
            self.marks.insert('^', c.head);
            self.marks.insert('.', c.head.saturating_sub(1));
        }
        for c in &mut self.cur {
            let col = doc.col_of(c.head);
            if col > 0 {
                c.head -= 1;
            }
            c.anchor = c.head;
        }
        if collapse {
            let keep = self.cur[self.primary];
            self.cur = vec![keep];
            self.primary = 0;
        }
        self.mode = Mode::Normal;
        self.sel_dirty = true;
        if let Some(s) = session
            && let Some(cmd) = s.dot
            && !self.replay_keeps_dot()
        {
            sh.dot = Some(Dot {
                count: cmd.count,
                keys: cmd.dot_keys,
                text,
                visual: s.visual_shape,
            });
        }
        self.group_end(h);
        h.command(crate::host::HostCmd::DismissPopups);
    }

    fn replay_keeps_dot(&self) -> bool {
        false
    }

    pub(crate) fn replace_key(&mut self, sh: &mut Shared, h: &mut dyn Host, key: Key) -> bool {
        if key.is_esc() || key.is_ctrl('c') {
            self.exit_replace(sh, h);
            return true;
        }
        let doc = self.doc(h);
        let mut eops = Vec::new();
        let mut restored = Vec::new();
        for (i, c) in self.cur.iter().enumerate() {
            let line = doc.line_of(c.head);
            let at_end = c.head >= doc.line_end(line);
            match key.code {
                Code::Char(ch) if !key.ctrl => {
                    let range = if at_end {
                        c.head..c.head
                    } else {
                        c.head..c.head + 1
                    };
                    if i == self.primary {
                        restored.push(if at_end { None } else { doc.char_at(c.head) });
                    }
                    let mut e = Eop::new(range, ch.to_string(), Caret::Rel(1));
                    e.primary = i == self.primary;
                    eops.push(e);
                }
                Code::Enter => {
                    self.flush_cursors(h);
                    self.ins_action(h, InsertAction::Newline);
                    self.refresh(h);
                    if let Some(s) = &mut self.insert {
                        s.typed.push('\n');
                        s.replaced.push(None);
                    }
                    return true;
                }
                Code::Backspace => {
                    let Some(s) = &mut self.insert else {
                        return true;
                    };
                    let Some(orig) = s.replaced.pop() else {
                        return true;
                    };
                    s.typed.pop();
                    let text = orig.map(|c| c.to_string()).unwrap_or_default();
                    let mut e = Eop::new(c.head - 1..c.head, text, Caret::Rel(0));
                    e.primary = i == self.primary;
                    eops.push(e);
                }
                _ => return false,
            }
        }
        if let Code::Char(ch) = key.code
            && let Some(s) = &mut self.insert
        {
            s.typed.push(ch);
            s.replaced.extend(restored);
        }
        self.apply_eops(h, eops);
        self.sel_dirty = true;
        true
    }

    pub(crate) fn exit_replace(&mut self, sh: &mut Shared, h: &mut dyn Host) {
        let session = self.insert.take();
        let doc = self.doc(h);
        for c in &mut self.cur {
            if doc.col_of(c.head) > 0 {
                c.head -= 1;
            }
            c.anchor = c.head;
        }
        self.mode = Mode::Normal;
        self.sel_dirty = true;
        if let Some(s) = session {
            sh.regs.last_insert = s.typed.clone();
            if let Some(cmd) = s.dot {
                sh.dot = Some(Dot {
                    count: cmd.count,
                    keys: cmd.dot_keys,
                    text: Some(s.typed),
                    visual: None,
                });
            }
        }
        self.group_end(h);
    }

    pub(crate) fn start_replace(&mut self, h: &mut dyn Host, dot: Option<Cmd>) {
        self.start_insert(h, 1, dot, None);
        self.mode = Mode::Replace;
    }

    // block insert: cursors on every line of the block
    pub(crate) fn start_block_insert(
        &mut self,
        h: &mut dyn Host,
        positions: Vec<usize>,
        primary: usize,
    ) {
        self.cur = positions.into_iter().map(Cur::at).collect();
        self.primary = primary.min(self.cur.len().saturating_sub(1));
        self.mode = Mode::Normal;
        self.start_insert(h, 1, None, None);
        if let Some(s) = &mut self.insert {
            s.collapse = true;
            s.block = true;
        }
    }
}
