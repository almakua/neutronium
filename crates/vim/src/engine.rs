use std::collections::HashMap;

use regex::Regex;

use crate::{
    doc::Doc,
    host::{Host, Sel},
    key::{Key, Step, parse_keys, to_notation},
    mapping::{MapMode, Mappings},
    parse::{Cmd, CmdKind, ParseCtx, Parsed, parse},
    register::Registers,
    search::{CaseOpts, compile, highlight_source},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VKind {
    Char,
    Line,
    Block,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    Replace,
    Visual(VKind),
}

// what the interface shows for the current state
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Normal,
    Insert,
    Replace,
    Visual,
    VisualLine,
    VisualBlock,
    OperatorPending,
    Command,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cur {
    pub anchor: usize,
    pub head: usize,
    // wished column while moving vertically, `usize::MAX` sticks to the line end
    pub goal: Option<usize>,
}

impl Cur {
    pub fn at(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
            goal: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub ignorecase: bool,
    pub smartcase: bool,
    pub system_clipboard: bool,
    pub timeout_ms: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            ignorecase: false,
            smartcase: false,
            system_clipboard: false,
            timeout_ms: 300,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SearchState {
    pub pattern: String,
    pub forward: bool,
}

#[derive(Clone, Debug)]
pub struct SubCmd {
    pub pattern: String,
    pub replacement: String,
    pub flags: String,
}

// the last change, replayed by `.`
#[derive(Clone, Debug)]
pub struct Dot {
    pub count: Option<usize>,
    pub keys: Vec<Key>,
    pub text: Option<String>,
    // visual changes repeat on the same amount of text from the cursor
    pub visual: Option<(VKind, usize, usize)>,
}

// state every editor shares: registers, search, macros, mappings
#[derive(Default)]
pub struct Shared {
    pub regs: Registers,
    pub last_find: Option<(char, bool, bool)>,
    pub search: Option<SearchState>,
    pub hl_search: bool,
    pub last_sub: Option<SubCmd>,
    pub dot: Option<Dot>,
    pub recording: Option<(char, Vec<Key>)>,
    pub last_macro: Option<char>,
    pub cmd_history: Vec<String>,
    pub search_history: Vec<String>,
    pub opts: Options,
    pub maps: Mappings,
}

impl Shared {
    pub fn case(&self) -> CaseOpts {
        CaseOpts {
            ignore: self.opts.ignorecase,
            smart: self.opts.smartcase,
        }
    }

    pub fn regex(&self) -> Option<Regex> {
        let s = self.search.as_ref()?;
        compile(&s.pattern, self.case())
    }
}

pub struct Outcome {
    pub handled: bool,
    // a mapping prefix is waiting, call `timeout` after the configured delay
    pub timeout: bool,
}

pub(crate) struct InsertSession {
    pub start: usize,
    pub len0: usize,
    pub count: usize,
    // how a counted `o` or `O` repeats its line
    pub lines: Option<bool>,
    // what to record for `.` once the session ends
    pub dot: Option<Cmd>,
    pub visual_shape: Option<(VKind, usize, usize)>,
    // chars typed in replace mode and what they replaced
    pub typed: String,
    pub replaced: Vec<Option<char>>,
    // offset up to which the insert was already added to the macro being recorded
    pub rec_pos: usize,
    pub collapse: bool,
    pub block: bool,
}

pub(crate) struct Confirm {
    pub items: Vec<(std::ops::Range<usize>, String)>,
    pub index: usize,
    // how far the applied replacements moved the later matches
    pub delta: isize,
    pub prompt: String,
    pub last_applied: Option<usize>,
}

pub struct Vim {
    pub(crate) mode: Mode,
    pub(crate) pending: Vec<Key>,
    pub(crate) map_buf: Vec<Key>,
    pub(crate) cur: Vec<Cur>,
    pub(crate) primary: usize,
    pub(crate) projected: Vec<Sel>,
    pub(crate) synced: bool,
    pub(crate) sel_dirty: bool,
    pub(crate) marks: HashMap<char, usize>,
    pub(crate) jumps: Vec<usize>,
    pub(crate) jump_ix: usize,
    pub(crate) last_visual: Option<(usize, usize, VKind)>,
    pub(crate) insert: Option<InsertSession>,
    pub(crate) cmdline: Option<crate::cmdline::Cmdline>,
    pub(crate) confirm: Option<Confirm>,
    pub(crate) group: bool,
    pub(crate) compound: usize,
    pub(crate) host_group: bool,
    pub(crate) synth: usize,
    pub(crate) macro_depth: usize,
    pub(crate) once: bool,
    pub(crate) last_insert_pos: Option<usize>,
    pub(crate) tracked: Vec<usize>,
    pub(crate) norm_tracked: Vec<usize>,
    pub(crate) waiting_register: bool,
    pub(crate) replay: bool,
    pub(crate) label_state: bool,
    pub(crate) shape: Option<(VKind, usize, usize)>,
}

impl Default for Vim {
    fn default() -> Self {
        Self::new()
    }
}

fn derive_visual(s: &Sel) -> Cur {
    if s.head > s.anchor {
        Cur {
            anchor: s.anchor,
            head: s.head - 1,
            goal: None,
        }
    } else if s.head < s.anchor {
        Cur {
            anchor: s.anchor - 1,
            head: s.head,
            goal: None,
        }
    } else {
        Cur::at(s.head)
    }
}

impl Vim {
    pub fn new() -> Self {
        Self {
            mode: Mode::Normal,
            pending: Vec::new(),
            map_buf: Vec::new(),
            cur: vec![Cur::at(0)],
            primary: 0,
            projected: Vec::new(),
            synced: false,
            sel_dirty: false,
            marks: HashMap::new(),
            jumps: Vec::new(),
            jump_ix: 0,
            last_visual: None,
            insert: None,
            cmdline: None,
            confirm: None,
            group: false,
            compound: 0,
            host_group: false,
            synth: 0,
            macro_depth: 0,
            once: false,
            last_insert_pos: None,
            tracked: Vec::new(),
            norm_tracked: Vec::new(),
            waiting_register: false,
            replay: false,
            label_state: false,
            shape: None,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn view(&self) -> View {
        if self.cmdline.is_some() || self.confirm.is_some() {
            return View::Command;
        }
        match self.mode {
            Mode::Insert => View::Insert,
            Mode::Replace => View::Replace,
            Mode::Visual(VKind::Char) => View::Visual,
            Mode::Visual(VKind::Line) => View::VisualLine,
            Mode::Visual(VKind::Block) => View::VisualBlock,
            Mode::Normal => {
                if self.is_op_pending() {
                    View::OperatorPending
                } else {
                    View::Normal
                }
            }
        }
    }

    // the command line text with its prefix, for the overlay
    pub fn cmdline_view(&self) -> Option<(String, usize)> {
        if let Some(c) = &self.cmdline {
            let prefix = c.prefix();
            let text = format!("{prefix}{}", c.text);
            return Some((text, 1 + c.cursor));
        }
        self.confirm.as_ref().map(|c| {
            (
                format!("replace with {} (y/n/a/q/l)?", c.prompt),
                usize::MAX,
            )
        })
    }

    // pending keys as typed, for the status bar
    pub fn pending_text(&self) -> String {
        to_notation(&self.pending)
    }

    // caret positions to draw in visual modes
    pub fn carets(&self) -> Option<Vec<usize>> {
        matches!(self.mode, Mode::Visual(_)).then(|| self.cur.iter().map(|c| c.head).collect())
    }

    pub(crate) fn is_visual(&self) -> bool {
        matches!(self.mode, Mode::Visual(_))
    }

    pub(crate) fn vkind(&self) -> Option<VKind> {
        match self.mode {
            Mode::Visual(k) => Some(k),
            _ => None,
        }
    }

    fn is_op_pending(&self) -> bool {
        if self.pending.is_empty() || self.is_visual() {
            return false;
        }
        let mut keys = self.pending.clone();
        keys.push(Key::ch('l'));
        matches!(
            parse(
                &keys,
                false,
                &ParseCtx {
                    label_matches: &|_, _| vec![]
                }
            ),
            Parsed::Done(Cmd {
                kind: CmdKind::Op(..),
                ..
            })
        )
    }

    pub(crate) fn doc(&self, h: &dyn Host) -> Doc {
        Doc::new(h.text())
    }

    // marks follow the edits, offsets inside a deleted range are dropped
    pub(crate) fn map_edits(&mut self, edits: &[(std::ops::Range<usize>, String)]) {
        let map = |o: usize| -> Option<usize> {
            if o == usize::MAX {
                return Some(o);
            }
            let mut o = o as isize;
            let mut delta = 0isize;
            let orig = o;
            for (range, text) in edits {
                let (s, e) = (range.start as isize, range.end as isize);
                let new_len = text.chars().count() as isize;
                if orig >= e {
                    delta += new_len - (e - s);
                } else if orig > s {
                    return None;
                }
            }
            o += delta;
            Some(o.max(0) as usize)
        };
        self.marks.retain(|_, v| match map(*v) {
            Some(n) => {
                *v = n;
                true
            }
            None => false,
        });
        for j in &mut self.jumps {
            *j = map(*j).unwrap_or(*j);
        }
        if let Some((a, b, _)) = &mut self.last_visual {
            *a = map(*a).unwrap_or(*a);
            *b = map(*b).unwrap_or(*b);
        }
        self.tracked = self
            .tracked
            .iter()
            .map(|o| map(*o).unwrap_or(usize::MAX))
            .collect();
        self.norm_tracked = self
            .norm_tracked
            .iter()
            .map(|o| map(*o).unwrap_or(usize::MAX))
            .collect();
        if let Some(p) = &mut self.last_insert_pos {
            *p = map(*p).unwrap_or(*p);
        }
    }

    // the editor changed the text on its own: keep marks in place
    pub fn text_edited(&mut self, edits: &[(std::ops::Range<usize>, String)]) {
        self.map_edits(edits);
    }

    fn sync_group(&mut self, h: &mut dyn Host) {
        let want = self.group || self.compound > 0;
        if want && !self.host_group {
            h.begin_group();
            self.host_group = true;
        } else if !want && self.host_group {
            h.end_group();
            self.host_group = false;
        }
    }

    // an insert session or a change that waits for typed text: one undo step
    pub(crate) fn group_begin(&mut self, h: &mut dyn Host) {
        self.group = true;
        self.sync_group(h);
    }

    pub(crate) fn group_end(&mut self, h: &mut dyn Host) {
        self.group = false;
        self.sync_group(h);
    }

    // commands that run other commands, ex `:g` and `:normal` and `.`: nested, one undo step
    pub(crate) fn compound_begin(&mut self, h: &mut dyn Host) {
        self.compound += 1;
        self.sync_group(h);
    }

    pub(crate) fn compound_end(&mut self, h: &mut dyn Host) {
        self.compound = self.compound.saturating_sub(1);
        self.sync_group(h);
    }

    // follow what the host did to the selections behind our back
    fn sync(&mut self, h: &mut dyn Host) {
        let (sels, primary) = h.selections();
        if self.synced && sels == self.projected {
            return;
        }
        self.synced = true;
        let doc = self.doc(h);
        match self.mode {
            Mode::Insert | Mode::Replace => {
                self.cur = sels.iter().map(|s| Cur::at(s.head)).collect();
            }
            Mode::Normal | Mode::Visual(_) => {
                if sels.iter().any(|s| s.anchor != s.head) {
                    if !self.is_visual() {
                        self.mode = Mode::Visual(VKind::Char);
                        self.pending.clear();
                    }
                    self.cur = sels.iter().map(derive_visual).collect();
                } else {
                    if self.is_visual() {
                        self.mode = Mode::Normal;
                    }
                    self.cur = sels
                        .iter()
                        .map(|s| Cur::at(doc.clamp_cursor(s.head)))
                        .collect();
                }
            }
        }
        self.primary = primary.min(self.cur.len().saturating_sub(1));
        self.projected = sels;
    }

    pub(crate) fn visual_sels(&self, doc: &Doc) -> (Vec<Sel>, usize) {
        let kind = self.vkind().unwrap_or(VKind::Char);
        let mut out = Vec::new();
        let mut primary = 0;
        for (i, c) in self.cur.iter().enumerate() {
            let forward = c.head >= c.anchor;
            if i == self.primary {
                primary = out.len();
            }
            match kind {
                VKind::Char => out.push(if forward {
                    Sel {
                        anchor: c.anchor,
                        head: (c.head + 1).min(doc.len()),
                    }
                } else {
                    Sel {
                        anchor: (c.anchor + 1).min(doc.len()),
                        head: c.head,
                    }
                }),
                VKind::Line => {
                    let (l1, l2) = doc.lines_of(c.anchor, c.head);
                    let (start, end) = (doc.line_start(l1), doc.next_line_start(l2));
                    out.push(if forward {
                        Sel {
                            anchor: start,
                            head: end,
                        }
                    } else {
                        Sel {
                            anchor: end,
                            head: start,
                        }
                    });
                }
                VKind::Block => {
                    let (l1, l2) = doc.lines_of(c.anchor, c.head);
                    let (c1, c2) = block_cols(doc, c);
                    let head_line = doc.line_of(c.head);
                    for l in l1..=l2 {
                        if l == head_line && i == self.primary {
                            primary = out.len();
                        }
                        let (ls, len) = (doc.line_start(l), doc.line_len(l));
                        let a = ls + c1.min(len);
                        let b = ls + c2.saturating_add(1).min(len);
                        out.push(Sel {
                            anchor: a,
                            head: b.max(a),
                        });
                    }
                }
            }
        }
        (out, primary)
    }

    fn finish(&mut self, sh: &mut Shared, h: &mut dyn Host) {
        let doc = self.doc(h);
        let want = match self.mode {
            _ if self.confirm.is_some() => self.confirm_highlight().map(|s| (vec![s], 0)),
            Mode::Normal => {
                let once = self.once;
                for c in &mut self.cur {
                    if once {
                        c.head = c.head.min(doc.line_end(doc.line_of(c.head)));
                        c.anchor = c.head;
                        continue;
                    }
                    c.head = doc.clamp_cursor(c.head);
                    c.anchor = c.head;
                }
                self.cur.dedup_by_key(|c| c.head);
                self.primary = self.primary.min(self.cur.len() - 1);
                Some((
                    self.cur.iter().map(|c| Sel::cursor(c.head)).collect(),
                    self.primary,
                ))
            }
            Mode::Visual(_) => {
                for c in &mut self.cur {
                    c.head = c.head.min(doc.len());
                    c.anchor = c.anchor.min(doc.len());
                }
                Some(self.visual_sels(&doc))
            }
            Mode::Insert | Mode::Replace => self.sel_dirty.then(|| {
                (
                    self.cur
                        .iter()
                        .map(|c| Sel::cursor(c.head.min(doc.len())))
                        .collect(),
                    self.primary.min(self.cur.len() - 1),
                )
            }),
        };
        self.sel_dirty = false;
        if let Some((sels, primary)) = want
            && h.selections().0 != sels
        {
            h.set_selections(sels, primary);
        }
        self.projected = h.selections().0;
        self.sync_search(sh, h);
        self.sync_labels(sh, h);
    }

    pub(crate) fn sync_search(&mut self, sh: &Shared, h: &mut dyn Host) {
        let source = if sh.hl_search {
            sh.search
                .as_ref()
                .and_then(|s| highlight_source(&s.pattern, sh.case()))
        } else {
            None
        };
        h.set_search(source);
    }

    // labels show while `gs` and its two chars are typed
    fn sync_labels(&mut self, _sh: &Shared, h: &mut dyn Host) {
        let mut shown = Vec::new();
        if let Some(at) = self
            .pending
            .windows(4)
            .position(|w| w[0].char() == Some('g') && w[1].char() == Some('s'))
            && let (Some(a), Some(b)) = (self.pending[at + 2].char(), self.pending[at + 3].char())
        {
            let doc = self.doc(h);
            let vp = h.viewport();
            let found = self.label_matches(&doc, vp, a, b);
            if found.len() > 1 {
                let names = crate::labels::assign(found.len());
                let typed: String = self.pending[at + 4..]
                    .iter()
                    .filter_map(Key::char)
                    .collect();
                shown = found
                    .into_iter()
                    .zip(names)
                    .filter(|(_, n)| n.starts_with(&typed))
                    .collect();
            }
        }
        if !shown.is_empty() || self.label_state {
            self.label_state = !shown.is_empty();
            h.set_labels(shown);
        }
    }

    pub(crate) fn label_matches(
        &self,
        doc: &Doc,
        vp: (usize, usize),
        a: char,
        b: char,
    ) -> Vec<usize> {
        let ignore = a.is_lowercase() && b.is_lowercase();
        let eq = |x: char, y: char| {
            if ignore {
                x.to_lowercase().eq(y.to_lowercase())
            } else {
                x == y
            }
        };
        let cursor = self.cur.get(self.primary).map_or(0, |c| c.head);
        let mut out = Vec::new();
        let last = vp.1.min(doc.last_line());
        for line in vp.0.min(last)..=last {
            let chars: Vec<char> = doc.line_chars(line).collect();
            let start = doc.line_start(line);
            for i in 0..chars.len().saturating_sub(1) {
                if eq(chars[i], a) && eq(chars[i + 1], b) && start + i != cursor {
                    out.push(start + i);
                }
            }
        }
        out
    }

    // a key typed by the user, the interface asks whether it was consumed
    pub fn key(&mut self, sh: &mut Shared, h: &mut dyn Host, key: Key) -> Outcome {
        self.sync(h);
        self.flush_before_key(sh, h);
        let was_recording = sh.recording.is_some();
        self.map_buf.push(key);
        let out = self.resolve(sh, h, false, 0);
        if out.handled && was_recording {
            self.record_key(sh, key);
        }
        self.finish(sh, h);
        out
    }

    // the mapping timeout passed
    pub fn timeout(&mut self, sh: &mut Shared, h: &mut dyn Host) {
        self.sync(h);
        self.resolve(sh, h, true, 0);
        self.finish(sh, h);
    }

    pub fn has_pending_map(&self) -> bool {
        !self.map_buf.is_empty()
    }

    // keys from `:normal`, macros and replays
    pub(crate) fn feed_synth(&mut self, sh: &mut Shared, h: &mut dyn Host, keys: &[Key]) {
        self.synth += 1;
        for k in keys {
            self.map_buf.push(*k);
            self.resolve(sh, h, false, 0);
        }
        // a pending mapping prefix is settled at once
        self.resolve(sh, h, true, 0);
        self.synth -= 1;
    }

    fn flush_before_key(&mut self, sh: &mut Shared, h: &mut dyn Host) {
        if self.macro_depth == 0 && sh.recording.is_some() && self.mode == Mode::Insert {
            self.flush_insert_recording(sh, h);
        }
    }

    // keys the engine took are recorded, typed text joins the macro through the insert flush
    fn record_key(&mut self, sh: &mut Shared, key: Key) {
        if self.macro_depth > 0 {
            return;
        }
        if let Some((_, keys)) = &mut sh.recording {
            keys.push(key);
        }
    }

    // typed text reaches the editor without us, so it joins the macro when a key comes in
    fn flush_insert_recording(&mut self, sh: &mut Shared, h: &mut dyn Host) {
        let doc = self.doc(h);
        let head = self.cur.get(self.primary).map_or(0, |c| c.head);
        let (head, cursors) = (head, self.cur.len());
        let Some(session) = &mut self.insert else {
            return;
        };
        if cursors == 1 && head >= session.rec_pos {
            let text = doc.slice(session.rec_pos..head);
            session.rec_pos = head;
            if let Some((_, keys)) = &mut sh.recording {
                keys.extend(text.chars().map(Key::ch));
            }
        }
    }

    fn map_mode(&self) -> Option<MapMode> {
        if self.cmdline.is_some() || self.confirm.is_some() {
            return None;
        }
        match self.mode {
            Mode::Insert | Mode::Replace => Some(MapMode::Insert),
            Mode::Visual(_) => self.pending.is_empty().then_some(MapMode::Visual),
            Mode::Normal => {
                if self.pending.is_empty() {
                    Some(MapMode::Normal)
                } else if self.is_op_pending() {
                    Some(MapMode::Operator)
                } else {
                    None
                }
            }
        }
    }

    fn resolve(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        timed_out: bool,
        depth: usize,
    ) -> Outcome {
        let mut handled = false;
        let mut waiting = false;
        let flushing = timed_out;
        let mut timed_out = timed_out;
        while !self.map_buf.is_empty() {
            let (exact, longer) = match self.map_mode() {
                Some(mode) if depth < 20 => {
                    let (e, l) = sh.maps.lookup(mode, &self.map_buf);
                    (e.cloned(), l)
                }
                _ => (None, false),
            };
            if longer && !timed_out {
                handled = true;
                waiting = true;
                break;
            }
            if let Some(map) = exact {
                self.map_buf.clear();
                handled = true;
                self.run_map(sh, h, &map.rhs, map.noremap, depth);
                timed_out = false;
                continue;
            }
            let key = self.map_buf.remove(0);
            let current = !flushing && self.map_buf.is_empty() && self.synth == 0;
            let consumed = self.plain(sh, h, key, !current);
            if current {
                handled = consumed;
            } else {
                handled |= consumed;
            }
        }
        Outcome {
            handled,
            timeout: waiting,
        }
    }

    fn run_map(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        rhs: &[Step],
        noremap: bool,
        depth: usize,
    ) {
        self.synth += 1;
        for step in rhs {
            match step {
                Step::Key(k) => {
                    if noremap {
                        self.plain(sh, h, *k, true);
                    } else {
                        self.map_buf.push(*k);
                        self.resolve(sh, h, false, depth + 1);
                    }
                }
                Step::Action(name) => {
                    if self.mode == Mode::Insert {
                        self.exit_insert(sh, h);
                    }
                    h.command(crate::host::HostCmd::Action(name.clone()));
                }
            }
        }
        if !noremap {
            self.resolve(sh, h, true, depth + 1);
        }
        self.synth -= 1;
    }

    // one key to the active mode, `synthetic` keys must be applied here rather than by the editor
    pub(crate) fn plain(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        key: Key,
        synthetic: bool,
    ) -> bool {
        let synthetic = synthetic || self.synth > 0;
        if self.cmdline.is_some() {
            return self.cmdline_key(sh, h, key);
        }
        if self.confirm.is_some() {
            return self.confirm_key(sh, h, key);
        }
        match self.mode {
            Mode::Insert => self.insert_key(sh, h, key, synthetic),
            Mode::Replace => self.replace_key(sh, h, key),
            Mode::Normal | Mode::Visual(_) => self.command_key(sh, h, key),
        }
    }

    fn command_key(&mut self, sh: &mut Shared, h: &mut dyn Host, key: Key) -> bool {
        if key.is_esc() {
            if !self.pending.is_empty() {
                self.pending.clear();
                return true;
            }
            if self.is_visual() {
                self.exit_visual(h);
                return true;
            }
            return false;
        }
        if self.waiting_register {
            self.waiting_register = false;
        }
        // `q` ends a recording even though it has no register char
        if self.pending.is_empty()
            && key == Key::ch('q')
            && !self.is_visual()
            && sh.recording.is_some()
        {
            self.stop_recording(sh);
            return true;
        }
        self.pending.push(key);
        let doc = self.doc(h);
        let vp = h.viewport();
        let this: &Vim = self;
        let labels = |a: char, b: char| this.label_matches(&doc, vp, a, b);
        let parsed = parse(
            &self.pending,
            self.is_visual(),
            &ParseCtx {
                label_matches: &labels,
            },
        );
        match parsed {
            Parsed::Incomplete => true,
            Parsed::Invalid => {
                let unknown_ctrl = self.pending.len() == 1 && key.ctrl;
                self.pending.clear();
                !unknown_ctrl
            }
            Parsed::Done(cmd) => {
                self.pending.clear();
                self.run_command(sh, h, cmd);
                if self.once && self.cmdline.is_none() {
                    // the one command of ctrl-o is done: back to typing, unless it went elsewhere
                    if self.mode == Mode::Normal && self.pending.is_empty() {
                        self.mode = Mode::Insert;
                        self.sel_dirty = true;
                    }
                    self.once = false;
                }
                true
            }
        }
    }

    pub(crate) fn exit_visual(&mut self, h: &mut dyn Host) {
        if let Some(kind) = self.vkind() {
            let c = self.cur[self.primary];
            self.last_visual = Some((c.anchor, c.head, kind));
            self.marks.insert('<', c.anchor.min(c.head));
            self.marks.insert('>', c.anchor.max(c.head));
            let doc = self.doc(h);
            for c in &mut self.cur {
                c.head = doc.clamp_cursor(c.head);
                c.anchor = c.head;
            }
        }
        self.mode = Mode::Normal;
    }

    pub(crate) fn stop_recording(&mut self, sh: &mut Shared) {
        if let Some((reg, keys)) = sh.recording.take() {
            let text = to_notation(&keys);
            if reg.is_ascii_uppercase() {
                let lower = reg.to_ascii_lowercase();
                let old = sh.regs.get(Some(lower)).map(|r| r.text).unwrap_or_default();
                sh.regs.set_text(lower, format!("{old}{text}"));
            } else {
                sh.regs.set_text(reg, text);
            }
        }
    }

    pub(crate) fn run_macro(&mut self, sh: &mut Shared, h: &mut dyn Host, reg: char, count: usize) {
        let text = if reg == ':' {
            format!(":{}\r", sh.regs.last_command).replace('\r', "<cr>")
        } else {
            match self.read_register(sh, h, Some(reg)) {
                Some(r) => r.text,
                None => return,
            }
        };
        let keys = parse_keys(&text);
        if reg != ':' {
            sh.last_macro = Some(reg);
        }
        self.macro_depth += 1;
        for _ in 0..count.max(1) {
            self.feed_synth(sh, h, &keys);
        }
        self.macro_depth -= 1;
    }
}

// columns a block covers, the right edge sticks to the line ends after `$`
pub(crate) fn block_cols(doc: &Doc, c: &Cur) -> (usize, usize) {
    let (a, b) = (doc.col_of(c.anchor), doc.col_of(c.head));
    let left = a.min(b);
    let right = if c.goal == Some(usize::MAX) {
        usize::MAX - 1
    } else {
        a.max(b)
    };
    (left, right)
}
