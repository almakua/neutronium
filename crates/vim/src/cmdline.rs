use crate::{
    engine::{Mode, SearchState, Shared, Vim},
    host::Host,
    key::{Code, Key},
    motion::Motion,
    parse::{Cmd, CmdKind, Target},
    surround::{PendingSurround, pair_for},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    Ex,
    Search(bool),
    Tag,
}

pub(crate) struct Cmdline {
    pub purpose: Purpose,
    pub text: String,
    // cursor as a char index
    pub cursor: usize,
    pub history: Option<usize>,
    pub history_prefix: String,
    // an operator or motion waiting for the pattern
    pub pending: Option<Cmd>,
    pub await_register: bool,
    pub await_literal: bool,
    pub completion: Option<(Vec<String>, usize, usize)>,
    pub surround: Option<PendingSurround>,
}

impl Cmdline {
    pub fn prefix(&self) -> char {
        match self.purpose {
            Purpose::Ex => ':',
            Purpose::Search(true) => '/',
            Purpose::Search(false) => '?',
            Purpose::Tag => '<',
        }
    }

    fn new(purpose: Purpose, text: &str) -> Self {
        Self {
            purpose,
            text: text.to_string(),
            cursor: text.chars().count(),
            history: None,
            history_prefix: String::new(),
            pending: None,
            await_register: false,
            await_literal: false,
            completion: None,
            surround: None,
        }
    }

    fn byte(&self, chars: usize) -> usize {
        self.text
            .char_indices()
            .nth(chars)
            .map_or(self.text.len(), |(i, _)| i)
    }

    fn insert(&mut self, s: &str) {
        let at = self.byte(self.cursor);
        self.text.insert_str(at, s);
        self.cursor += s.chars().count();
    }

    fn remove(&mut self, from: usize, to: usize) {
        let (a, b) = (self.byte(from), self.byte(to));
        self.text.replace_range(a..b, "");
        self.cursor = from;
    }
}

impl Vim {
    pub(crate) fn open_cmdline(&mut self, prefix: char, text: &str) {
        let purpose = match prefix {
            '/' => Purpose::Search(true),
            '?' => Purpose::Search(false),
            _ => Purpose::Ex,
        };
        self.cmdline = Some(Cmdline::new(purpose, text));
    }

    // `/` or `?`, remembering the command that waits for the match
    pub(crate) fn open_search(&mut self, cmd: &Cmd) {
        let forward = match &cmd.kind {
            CmdKind::Motion(Motion::Search { forward, .. })
            | CmdKind::Op(_, Target::Motion(Motion::Search { forward, .. })) => *forward,
            _ => true,
        };
        let mut line = Cmdline::new(Purpose::Search(forward), "");
        line.pending = Some(cmd.clone());
        self.cmdline = Some(line);
    }

    pub(crate) fn open_tag_prompt(&mut self, surround: PendingSurround) {
        let mut line = Cmdline::new(Purpose::Tag, "");
        line.surround = Some(surround);
        self.cmdline = Some(line);
    }

    pub(crate) fn cmdline_key(&mut self, sh: &mut Shared, h: &mut dyn Host, key: Key) -> bool {
        let Some(line) = &mut self.cmdline else {
            return false;
        };
        if line.await_literal {
            line.await_literal = false;
            let text = match key.code {
                Code::Char(c) if !key.ctrl => c.to_string(),
                _ => crate::key::to_notation(&[key]),
            };
            line.insert(&text);
            return true;
        }
        if line.await_register {
            line.await_register = false;
            if key.is_ctrl('w') {
                let doc = crate::doc::Doc::new(h.text());
                let c = self.cur.get(self.primary).map_or(0, |c| c.head);
                let word = self.plain_word(&doc, c);
                if let Some(line) = &mut self.cmdline {
                    line.insert(&word);
                }
            } else if let Some(c) = key.char() {
                let reg = self.read_register(sh, h, Some(c));
                if let (Some(reg), Some(line)) = (reg, &mut self.cmdline) {
                    line.insert(reg.text.trim_end_matches('\n').replace('\n', " ").as_str());
                }
            }
            return true;
        }
        if key.is_esc() || key.is_ctrl('c') {
            self.cmdline = None;
            return true;
        }
        let history_len = |sh: &Shared, p: &Purpose| match p {
            Purpose::Ex => sh.cmd_history.len(),
            _ => sh.search_history.len(),
        };
        let line = self.cmdline.as_mut().expect("checked above");
        if !matches!(key.code, Code::Tab) {
            line.completion = None;
        }
        match key.code {
            Code::Enter => {
                self.submit(sh, h);
            }
            Code::Backspace => {
                if line.text.is_empty() {
                    self.cmdline = None;
                } else if line.cursor > 0 {
                    line.remove(line.cursor - 1, line.cursor);
                }
            }
            Code::Delete => {
                if line.cursor < line.text.chars().count() {
                    line.remove(line.cursor, line.cursor + 1);
                }
            }
            Code::Left => line.cursor = line.cursor.saturating_sub(1),
            Code::Right => line.cursor = (line.cursor + 1).min(line.text.chars().count()),
            Code::Home => line.cursor = 0,
            Code::End => line.cursor = line.text.chars().count(),
            Code::Up | Code::Down => {
                let up = key.code == Code::Up;
                self.history_step(
                    sh,
                    up,
                    history_len(sh, &self.cmdline.as_ref().expect("open").purpose),
                );
            }
            Code::Tab => self.complete(h),
            Code::Char(c) if key.ctrl => match c {
                'b' => line.cursor = 0,
                'e' => line.cursor = line.text.chars().count(),
                'u' => line.remove(0, line.cursor),
                'w' => {
                    let chars: Vec<char> = line.text.chars().collect();
                    let mut i = line.cursor;
                    while i > 0 && chars[i - 1].is_whitespace() {
                        i -= 1;
                    }
                    while i > 0 && !chars[i - 1].is_whitespace() {
                        i -= 1;
                    }
                    line.remove(i, line.cursor);
                }
                'h' => {
                    if line.cursor > 0 {
                        line.remove(line.cursor - 1, line.cursor);
                    } else if line.text.is_empty() {
                        self.cmdline = None;
                    }
                }
                'r' => line.await_register = true,
                'p' => {
                    let n = history_len(sh, &line.purpose);
                    self.history_step(sh, true, n);
                }
                'n' => {
                    let n = history_len(sh, &line.purpose);
                    self.history_step(sh, false, n);
                }
                'v' | 'q' => line.await_literal = true,
                _ => {}
            },
            Code::Char(c) => {
                if line.purpose == Purpose::Tag && c == '>' {
                    self.submit(sh, h);
                } else {
                    let mut buf = [0u8; 4];
                    line.insert(c.encode_utf8(&mut buf));
                }
            }
            _ => {}
        }
        true
    }

    fn plain_word(&self, doc: &crate::doc::Doc, at: usize) -> String {
        let line = doc.line_of(at);
        let chars: Vec<char> = doc.line_chars(line).collect();
        let col = doc.col_of(at).min(chars.len().saturating_sub(1));
        if chars.is_empty() {
            return String::new();
        }
        let (mut a, mut b) = (col, col);
        while a > 0 && crate::doc::is_word(chars[a - 1]) {
            a -= 1;
        }
        while b < chars.len() && crate::doc::is_word(chars[b]) {
            b += 1;
        }
        chars[a..b].iter().collect()
    }

    fn history_step(&mut self, sh: &Shared, up: bool, len: usize) {
        let Some(line) = &mut self.cmdline else {
            return;
        };
        let list = match line.purpose {
            Purpose::Ex => &sh.cmd_history,
            _ => &sh.search_history,
        };
        if len == 0 {
            return;
        }
        if line.history.is_none() {
            line.history_prefix = line.text.clone();
        }
        let prefix = line.history_prefix.clone();
        let mut ix = line.history.unwrap_or(len);
        loop {
            if up {
                if ix == 0 {
                    return;
                }
                ix -= 1;
            } else {
                ix += 1;
                if ix >= len {
                    line.history = None;
                    line.text = prefix;
                    line.cursor = line.text.chars().count();
                    return;
                }
            }
            if list[ix].starts_with(&prefix) {
                line.history = Some(ix);
                line.text = list[ix].clone();
                line.cursor = line.text.chars().count();
                return;
            }
        }
    }

    fn submit(&mut self, sh: &mut Shared, h: &mut dyn Host) {
        let Some(line) = self.cmdline.take() else {
            return;
        };
        let text = line.text.clone();
        match line.purpose {
            Purpose::Ex => {
                if !text.trim().is_empty() {
                    sh.cmd_history.retain(|c| *c != text);
                    sh.cmd_history.push(text.clone());
                    sh.regs.last_command = text.clone();
                }
                self.exec_ex_line(sh, h, &text);
            }
            Purpose::Search(forward) => {
                let pattern = if text.is_empty() {
                    sh.search
                        .as_ref()
                        .map(|s| s.pattern.clone())
                        .unwrap_or_default()
                } else {
                    text
                };
                if pattern.is_empty() {
                    return;
                }
                sh.search_history.retain(|c| *c != pattern);
                sh.search_history.push(pattern.clone());
                sh.regs.last_search = pattern.clone();
                sh.search = Some(SearchState {
                    pattern: pattern.clone(),
                    forward,
                });
                sh.hl_search = true;
                let motion = Motion::Search { pattern, forward };
                let mut cmd = line.pending.unwrap_or(Cmd {
                    reg: None,
                    count: None,
                    kind: CmdKind::Motion(motion.clone()),
                    dot_keys: Vec::new(),
                    change: false,
                    needs_pattern: false,
                });
                cmd.needs_pattern = false;
                cmd.kind = match cmd.kind {
                    CmdKind::Op(op, _) => CmdKind::Op(op, Target::Motion(motion)),
                    _ => CmdKind::Motion(motion),
                };
                // the search keys of an operator are part of what `.` repeats
                if let CmdKind::Op(..) = cmd.kind
                    && cmd.change
                {
                    let mut keys = cmd.dot_keys.clone();
                    keys.extend(crate::key::parse_keys(&format!(
                        "{}\r",
                        sh.regs.last_search
                    )));
                    cmd.dot_keys = keys
                        .into_iter()
                        .filter(|k| k.char() != Some('\r'))
                        .chain([Key::plain(Code::Enter)])
                        .collect();
                }
                self.run_command(sh, h, cmd);
            }
            Purpose::Tag => {
                let Some(pending) = line.surround else { return };
                if let Some(found) = pending.change {
                    // the new surround char is the one typed in `cs`, a tag here
                    self.finish_surround_change(h, 't', Some(&text), found);
                } else if let Some((_, _)) = pair_for('t', Some(&text)) {
                    self.finish_surround_add(h, 't', Some(&text), pending.tgts);
                }
            }
        }
        if self.mode == Mode::Visual(crate::engine::VKind::Char) && self.cmdline.is_none() {
            // an ex command leaves visual mode behind
        }
    }

    fn complete(&mut self, h: &mut dyn Host) {
        let dir = h.working_dir();
        let Some(line) = &mut self.cmdline else {
            return;
        };
        if line.purpose != Purpose::Ex {
            return;
        }
        if let Some((items, ix, base)) = &mut line.completion {
            *ix = (*ix + 1) % items.len();
            let text: String = line.text.chars().take(*base).collect::<String>() + &items[*ix];
            line.text = text;
            line.cursor = line.text.chars().count();
            return;
        }
        let text = line.text.clone();
        let (head, word_start) = match text.rfind(' ') {
            Some(i) => (&text[..i], i + 1),
            None => ("", 0),
        };
        let word = &text[word_start..];
        let items: Vec<String> = if head.is_empty() && !text.contains(' ') {
            crate::ex::command_names()
                .iter()
                .filter(|n| n.starts_with(word))
                .map(|n| n.to_string())
                .collect()
        } else {
            complete_path(dir, word)
        };
        if items.is_empty() {
            return;
        }
        let base = text[..word_start].chars().count();
        line.text = format!("{}{}", &text[..word_start], items[0]);
        line.cursor = line.text.chars().count();
        if items.len() > 1 {
            line.completion = Some((items, 0, base));
        }
    }

    pub(crate) fn confirm_key(&mut self, sh: &mut Shared, h: &mut dyn Host, key: Key) -> bool {
        self.confirm_step(sh, h, key);
        true
    }
}

fn complete_path(dir: Option<std::path::PathBuf>, word: &str) -> Vec<String> {
    let base = dir.unwrap_or_default();
    let (folder, prefix) = match word.rfind('/') {
        Some(i) => (&word[..=i], &word[i + 1..]),
        None => ("", word),
    };
    let path = if folder.starts_with('/') {
        std::path::PathBuf::from(folder)
    } else {
        base.join(folder)
    };
    let mut out: Vec<String> = std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.')) {
                return None;
            }
            let dir = e.file_type().is_ok_and(|t| t.is_dir());
            Some(format!("{folder}{name}{}", if dir { "/" } else { "" }))
        })
        .collect();
    out.sort();
    out
}
