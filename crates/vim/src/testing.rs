use std::ops::Range;

use ropey::Rope;

use crate::{Code, Host, HostCmd, InsertAction, Key, Mode, Scroll, Sel, Shared, Vim, parse_keys};

struct Tx {
    // (range in the old text, replaced text) per edit, to put the old text back
    batches: Vec<Vec<(Range<usize>, String)>>,
    before: (Vec<Sel>, usize),
    after: (Vec<Sel>, usize),
}

// an in memory editor: text, selections, a simple history and the commands it was asked for
pub struct TestHost {
    pub rope: Rope,
    pub sels: Vec<Sel>,
    pub primary: usize,
    pub version: u64,
    undo: Vec<Tx>,
    redo: Vec<Tx>,
    group: usize,
    group_started: bool,
    pub clip: Option<String>,
    pub cmds: Vec<HostCmd>,
    pub search: Option<String>,
    pub labels: Vec<(usize, String)>,
    pub viewport: (usize, usize),
    pub messages: Vec<String>,
}

impl TestHost {
    pub fn new(text: &str, sels: Vec<Sel>) -> Self {
        Self {
            rope: Rope::from_str(text),
            sels,
            primary: 0,
            version: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            group: 0,
            group_started: false,
            clip: None,
            cmds: Vec::new(),
            search: None,
            labels: Vec::new(),
            viewport: (0, 40),
            messages: Vec::new(),
        }
    }

    fn apply(&mut self, edits: &[(Range<usize>, String)]) -> Vec<(Range<usize>, String)> {
        // the inverse in post edit coordinates
        let mut inverse = Vec::new();
        let mut delta = 0isize;
        for (range, text) in edits {
            let old = self.rope.slice(range.clone()).to_string();
            let start = (range.start as isize + delta) as usize;
            let new_len = text.chars().count();
            inverse.push((start..start + new_len, old));
            delta += new_len as isize - range.len() as isize;
        }
        for (range, text) in edits.iter().rev() {
            self.rope.remove(range.clone());
            self.rope.insert(range.start, text);
        }
        self.version += 1;
        inverse
    }

    fn push(
        &mut self,
        batch: Vec<(Range<usize>, String)>,
        before: (Vec<Sel>, usize),
        after: (Vec<Sel>, usize),
    ) {
        self.redo.clear();
        if self.group > 0 && self.group_started {
            let top = self.undo.last_mut().expect("group started");
            top.batches.push(batch);
            top.after = after;
            return;
        }
        self.undo.push(Tx {
            batches: vec![batch],
            before,
            after,
        });
        if self.group > 0 {
            self.group_started = true;
        }
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    // sorted selections without equal cursors, like the editor keeps them
    fn normalize(&mut self) {
        let primary = self.sels[self.primary.min(self.sels.len() - 1)];
        self.sels
            .sort_by_key(|s| (s.anchor.min(s.head), s.anchor.max(s.head)));
        self.sels.dedup();
        self.primary = self.sels.iter().position(|s| *s == primary).unwrap_or(0);
    }

    fn replace_selections(
        &mut self,
        texts: impl Fn(&Sel) -> (Range<usize>, String, usize),
    ) -> Vec<(Range<usize>, String)> {
        let before = (self.sels.clone(), self.primary);
        let mut edits = Vec::new();
        let mut carets = Vec::new();
        let mut delta = 0isize;
        for s in &self.sels {
            let (range, text, caret) = texts(s);
            let start = (range.start as isize + delta) as usize;
            carets.push(start + caret);
            delta += text.chars().count() as isize - range.len() as isize;
            edits.push((range, text));
        }
        let inverse = self.apply(&edits);
        self.sels = carets.iter().map(|c| Sel::cursor(*c)).collect();
        let after = (self.sels.clone(), self.primary);
        self.push(inverse, before, after);
        edits
    }
}

impl Host for TestHost {
    fn text(&self) -> Rope {
        self.rope.clone()
    }

    fn version(&self) -> u64 {
        self.version
    }

    fn selections(&self) -> (Vec<Sel>, usize) {
        (self.sels.clone(), self.primary)
    }

    fn set_selections(&mut self, sels: Vec<Sel>, primary: usize) {
        self.sels = sels;
        self.primary = primary.min(self.sels.len().saturating_sub(1));
        self.normalize();
    }

    fn edit(&mut self, edits: Vec<(Range<usize>, String)>, after: Vec<Sel>, primary: usize) {
        let before = (self.sels.clone(), self.primary);
        let edits: Vec<_> = edits
            .into_iter()
            .filter(|(r, t)| !(r.is_empty() && t.is_empty()))
            .collect();
        if edits.is_empty() {
            return;
        }
        let inverse = self.apply(&edits);
        self.sels = after;
        self.primary = primary;
        self.normalize();
        let after = (self.sels.clone(), self.primary);
        self.push(inverse, before, after);
    }

    fn insert_text(&mut self, text: &str, _pairs: bool) -> Vec<(Range<usize>, String)> {
        let n = text.chars().count();
        self.replace_selections(|s| {
            (
                s.anchor.min(s.head)..s.anchor.max(s.head),
                text.to_string(),
                n,
            )
        })
    }

    fn insert_action(&mut self, action: InsertAction) -> Vec<(Range<usize>, String)> {
        let rope = self.rope.clone();
        match action {
            InsertAction::Newline => self.replace_selections(|s| {
                let at = s.anchor.min(s.head);
                let line = rope.char_to_line(at);
                let start = rope.line_to_char(line);
                let indent: String = rope
                    .line(line)
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();
                let text = format!("\n{indent}");
                let n = text.chars().count();
                let _ = start;
                (s.anchor.min(s.head)..s.anchor.max(s.head), text, n)
            }),
            InsertAction::Backspace => self.replace_selections(|s| {
                if s.anchor != s.head {
                    (s.anchor.min(s.head)..s.anchor.max(s.head), String::new(), 0)
                } else {
                    let from = s.head.saturating_sub(1);
                    (from..s.head, String::new(), 0)
                }
            }),
            InsertAction::DeleteWordBack => self.replace_selections(|s| {
                let mut from = s.head;
                while from > 0 && rope.char(from - 1).is_whitespace() {
                    from -= 1;
                }
                while from > 0 && !rope.char(from - 1).is_whitespace() {
                    from -= 1;
                }
                (from..s.head, String::new(), 0)
            }),
            InsertAction::DeleteLineBack => self.replace_selections(|s| {
                let start = rope.line_to_char(rope.char_to_line(s.head));
                (start..s.head, String::new(), 0)
            }),
            InsertAction::Indent => {
                self.replace_selections(|s| (s.head..s.head, "    ".to_string(), 4))
            }
            InsertAction::Outdent => Vec::new(),
        }
    }

    fn begin_group(&mut self) {
        self.group += 1;
        if self.group == 1 {
            self.group_started = false;
        }
    }

    fn end_group(&mut self) {
        self.group = self.group.saturating_sub(1);
        if self.group == 0 {
            self.group_started = false;
        }
    }

    fn undo(&mut self) -> bool {
        self.group_started = false;
        let Some(tx) = self.undo.pop() else {
            return false;
        };
        let mut forward = Vec::new();
        for batch in tx.batches.iter().rev() {
            forward.push(self.apply(batch));
        }
        forward.reverse();
        self.sels = tx.before.0.clone();
        self.primary = tx.before.1;
        self.redo.push(Tx {
            batches: forward,
            before: tx.before,
            after: tx.after,
        });
        true
    }

    fn redo(&mut self) -> bool {
        let Some(tx) = self.redo.pop() else {
            return false;
        };
        let mut inverse = Vec::new();
        for batch in &tx.batches {
            inverse.push(self.apply(batch));
        }
        self.sels = tx.after.0.clone();
        self.primary = tx.after.1;
        self.undo.push(Tx {
            batches: inverse,
            before: tx.before,
            after: tx.after,
        });
        true
    }

    fn clipboard(&mut self) -> Option<String> {
        self.clip.clone()
    }

    fn set_clipboard(&mut self, text: &str) {
        self.clip = Some(text.to_string());
    }

    fn viewport(&self) -> (usize, usize) {
        self.viewport
    }

    fn scroll(&mut self, how: Scroll) {
        if let Scroll::By(n) = how {
            let (a, b) = self.viewport;
            let a = (a as isize + n).max(0) as usize;
            self.viewport = (a, a + (b - self.viewport.0));
        }
    }

    fn move_rows(&mut self, from: usize, goal: Option<usize>, rows: isize) -> (usize, usize) {
        let line = self.rope.char_to_line(from);
        let col = goal.unwrap_or(from - self.rope.line_to_char(line));
        let target = (line as isize + rows).clamp(0, self.rope.len_lines() as isize - 1) as usize;
        (self.rope.line_to_char(target) + col, col)
    }

    fn command(&mut self, cmd: HostCmd) -> bool {
        if let HostCmd::Message(m) = &cmd {
            self.messages.push(m.clone());
        }
        self.cmds.push(cmd);
        true
    }

    fn set_search(&mut self, regex: Option<String>) {
        self.search = regex;
    }

    fn set_labels(&mut self, labels: Vec<(usize, String)>) {
        self.labels = labels;
    }

    fn working_dir(&self) -> Option<std::path::PathBuf> {
        None
    }

    fn file_name(&self) -> Option<String> {
        Some("test.txt".into())
    }
}

// the engine, its shared state and the host together, driven with key text
pub struct T {
    pub vim: Vim,
    pub sh: Shared,
    pub host: TestHost,
}

impl T {
    // `|` marks a cursor, more than one makes multi cursors
    pub fn new(marked: &str) -> Self {
        let mut text = String::new();
        let mut cursors = Vec::new();
        for c in marked.chars() {
            if c == '|' {
                cursors.push(Sel::cursor(text.chars().count()));
            } else {
                text.push(c);
            }
        }
        if cursors.is_empty() {
            cursors.push(Sel::cursor(0));
        }
        Self {
            vim: Vim::new(),
            sh: Shared::default(),
            host: TestHost::new(&text, cursors),
        }
    }

    pub fn keys(&mut self, keys: &str) -> &mut Self {
        for key in parse_keys(keys) {
            self.key(key);
        }
        self
    }

    pub fn key(&mut self, key: Key) {
        let out = self.vim.key(&mut self.sh, &mut self.host, key);
        if !out.handled {
            // what the editor does with a key the engine leaves alone
            let edits = match key.code {
                Code::Char(c) if !key.ctrl => self.host.insert_text(&c.to_string(), true),
                Code::Enter => self.host.insert_action(InsertAction::Newline),
                Code::Backspace => self.host.insert_action(InsertAction::Backspace),
                _ => Vec::new(),
            };
            self.vim.text_edited(&edits);
        }
    }

    pub fn timeout(&mut self) -> &mut Self {
        self.vim.timeout(&mut self.sh, &mut self.host);
        self
    }

    pub fn text(&self) -> String {
        self.host.text()
    }

    // the text with `|` at every cursor
    pub fn render(&self) -> String {
        let mut out = String::new();
        let text = self.host.text();
        let mut heads: Vec<usize> = self.host.sels.iter().map(|s| s.head).collect();
        heads.sort_unstable();
        for (i, c) in text.chars().enumerate() {
            while heads.first() == Some(&i) {
                out.push('|');
                heads.remove(0);
            }
            out.push(c);
        }
        for _ in heads {
            out.push('|');
        }
        out
    }

    pub fn mode(&self) -> Mode {
        self.vim.mode()
    }

    // the primary selection as (anchor, head)
    pub fn sel(&self) -> (usize, usize) {
        let s = self.host.sels[self.host.primary];
        (s.anchor, s.head)
    }
}

#[track_caller]
pub fn check(before: &str, keys: &str, after: &str) {
    let mut t = T::new(before);
    t.keys(keys);
    assert_eq!(t.render(), after, "keys {keys:?} on {before:?}");
}
