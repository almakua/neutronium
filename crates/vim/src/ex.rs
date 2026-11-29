use std::ops::Range;

use regex::Captures;

use crate::{
    doc::Doc,
    engine::{Confirm, Cur, Mode, Shared, SubCmd, Vim},
    host::{Host, HostCmd, Sel},
    key::{Code, Key, parse_keys},
    ops::{Caret, Eop, line_tgt},
    parse::{Cmd, CmdKind, Op, Target},
    search::{Haystack, compile_forced},
};

pub fn command_names() -> &'static [&'static str] {
    &[
        "bnext",
        "bprevious",
        "copy",
        "delete",
        "edit",
        "global",
        "join",
        "mark",
        "move",
        "noh",
        "normal",
        "qall",
        "quit",
        "redo",
        "set",
        "sort",
        "split",
        "substitute",
        "undo",
        "vglobal",
        "vsplit",
        "wall",
        "wq",
        "write",
        "xit",
    ]
}

// a line address, `-1` is the position above the first line
type Addr = isize;

// the range at the start of a command line and the text after it
type Ranged<'a> = Result<(Option<(Addr, Addr)>, &'a str), String>;

fn parse_number(s: &str) -> (Option<usize>, &str) {
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        (None, s)
    } else {
        (digits.parse().ok(), &s[digits.len()..])
    }
}

impl Vim {
    pub(crate) fn exec_ex_line(&mut self, sh: &mut Shared, h: &mut dyn Host, text: &str) {
        if let Err(e) = self.run_ex(sh, h, text) {
            h.command(HostCmd::Message(e));
        }
    }

    fn mark_line(&self, doc: &Doc, name: char) -> Result<Addr, String> {
        let at = match name {
            '<' | '>' | '.' | '^' | '[' | ']' => self.marks.get(&name).copied(),
            '\'' | '`' => self.jumps.last().copied(),
            c => self.marks.get(&c).copied(),
        };
        at.map(|a| doc.line_of(a.min(doc.len())) as Addr)
            .ok_or_else(|| "Mark not set".to_string())
    }

    // one address with its offsets, the rest of the text and whether there was one
    fn parse_addr<'a>(
        &self,
        sh: &Shared,
        doc: &Doc,
        text: &'a str,
        cur: usize,
    ) -> Result<(Option<Addr>, &'a str), String> {
        let t = text.trim_start();
        let mut rest = t;
        let last = doc.last_line() as Addr;
        let mut base: Option<Addr> = None;
        let first = t.chars().next();
        match first {
            Some(c) if c.is_ascii_digit() => {
                let (n, r) = parse_number(t);
                base = Some(n.unwrap_or(1) as Addr - 1);
                rest = r;
            }
            Some('.') => {
                base = Some(cur as Addr);
                rest = &t[1..];
            }
            Some('$') => {
                base = Some(last);
                rest = &t[1..];
            }
            Some('\'') => {
                let name = t.chars().nth(1).ok_or("Mark not set")?;
                base = Some(self.mark_line(doc, name)?);
                rest = &t[1 + name.len_utf8()..];
            }
            Some(d @ ('/' | '?')) => {
                let body = &t[1..];
                let end = find_delim(body, d).unwrap_or(body.len());
                let pattern = &body[..end];
                let re = compile_forced(pattern, sh.case(), None)
                    .ok_or_else(|| format!("Invalid pattern: {pattern}"))?;
                let from = if d == '/' {
                    doc.line_end(cur)
                } else {
                    doc.line_start(cur)
                };
                let at = crate::search::find(doc, &re, from, d == '/', 1)
                    .ok_or_else(|| format!("Pattern not found: {pattern}"))?;
                base = Some(doc.line_of(at) as Addr);
                rest = &body[(end + 1).min(body.len())..];
            }
            _ => {}
        }
        loop {
            let r = rest.trim_start();
            let Some(sign) = r.chars().next().filter(|c| *c == '+' || *c == '-') else {
                break;
            };
            let (n, after) = parse_number(&r[1..]);
            let n = n.unwrap_or(1) as Addr;
            let b = base.unwrap_or(cur as Addr);
            base = Some(if sign == '+' { b + n } else { b - n });
            rest = after;
        }
        Ok((base, rest))
    }

    // the range at the start of a command line: the lines (as they were typed) and the rest
    fn parse_range<'a>(&self, sh: &Shared, doc: &Doc, text: &'a str, cur: usize) -> Ranged<'a> {
        let t = text.trim_start();
        let last = doc.last_line() as Addr;
        if let Some(rest) = t.strip_prefix('%') {
            return Ok((Some((0, last)), rest));
        }
        let mut here = cur;
        let (first, mut rest) = self.parse_addr(sh, doc, t, here)?;
        let mut addrs: Vec<Option<Addr>> = vec![first];
        loop {
            let r = rest.trim_start();
            let Some(sep) = r.chars().next().filter(|c| *c == ',' || *c == ';') else {
                break;
            };
            if sep == ';'
                && let Some(Some(a)) = addrs.last()
            {
                here = (*a).clamp(0, last) as usize;
            }
            let (next, after) = self.parse_addr(sh, doc, &r[1..], here)?;
            addrs.push(next);
            rest = after;
        }
        let range = match addrs.len() {
            1 => addrs[0].map(|a| (a, a)),
            _ => {
                let a = addrs[addrs.len() - 2].unwrap_or(cur as Addr);
                let b = addrs[addrs.len() - 1].unwrap_or(cur as Addr);
                Some((a, b))
            }
        };
        Ok((range, rest))
    }

    pub(crate) fn run_ex(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        text: &str,
    ) -> Result<(), String> {
        let text = text.trim_start_matches([' ', ':']);
        if text.trim().is_empty() {
            return Ok(());
        }
        let doc = self.doc(h);
        let last = doc.last_line();
        let cur_line = doc.line_of(self.cur[self.primary].head).min(last);
        let (range, rest) = self.parse_range(sh, &doc, text, cur_line)?;
        let rest = rest.trim_start();
        let clamp = |a: Addr| a.clamp(0, last as Addr) as usize;
        let lines = range.map(|(a, b)| {
            let (a, b) = (clamp(a), clamp(b));
            (a.min(b), a.max(b))
        });
        if rest.is_empty() {
            if let Some((_, b)) = range {
                let line = clamp(b);
                self.push_jump(self.cur[self.primary].head);
                self.set_head(h, doc.first_non_blank(line));
            }
            return Ok(());
        }
        let (name, args) = split_name(rest);
        let (bang, args) = match args.strip_prefix('!') {
            Some(a) if !matches!(name, "s" | "su" | "sub" | "substitute" | "&" | "&&") => (true, a),
            _ => (false, args),
        };
        let args = args.trim_start();
        let default_line = (cur_line, cur_line);
        let whole = (0, last);
        match name {
            "w" | "wr" | "wri" | "writ" | "write" => {
                h.command(HostCmd::Save);
            }
            "q" | "qu" | "qui" | "quit" | "clo" | "close" => {
                h.command(HostCmd::Close { force: bang });
            }
            "wq" | "x" | "xi" | "xit" | "exi" | "exit" => {
                h.command(HostCmd::Save);
                h.command(HostCmd::Close { force: false });
            }
            "wa" | "wall" => {
                h.command(HostCmd::SaveAll);
            }
            "qa" | "qall" | "quita" | "quitall" => {
                h.command(HostCmd::QuitAll);
            }
            "wqa" | "wqall" | "xa" | "xall" => {
                h.command(HostCmd::SaveAll);
                h.command(HostCmd::QuitAll);
            }
            "e" | "ed" | "edi" | "edit" => {
                if !args.is_empty() {
                    h.command(HostCmd::Open(args.to_string()));
                }
            }
            "sp" | "spl" | "spli" | "split" | "new" => {
                h.command(HostCmd::SplitDown);
                if !args.is_empty() {
                    h.command(HostCmd::Open(args.to_string()));
                }
            }
            "vs" | "vsp" | "vspl" | "vspli" | "vsplit" | "vnew" => {
                h.command(HostCmd::SplitRight);
                if !args.is_empty() {
                    h.command(HostCmd::Open(args.to_string()));
                }
            }
            "bn" | "bnext" => {
                h.command(HostCmd::NextTab);
            }
            "bp" | "bprev" | "bprevious" | "bN" | "bNext" => {
                h.command(HostCmd::PrevTab);
            }
            "noh" | "nohl" | "nohls" | "nohlsearch" => sh.hl_search = false,
            "s" | "su" | "sub" | "substitute" => {
                self.substitute(sh, h, lines.unwrap_or(default_line), args)?
            }
            "&" | "&&" => self.repeat_substitute(sh, h, lines.unwrap_or(default_line))?,
            "g" | "gl" | "glo" | "global" => {
                self.global(sh, h, lines.unwrap_or(whole), args, bang)?
            }
            "v" | "vg" | "vglobal" => self.global(sh, h, lines.unwrap_or(whole), args, true)?,
            "norm" | "norma" | "normal" => {
                self.normal(sh, h, lines.unwrap_or(default_line), args, lines.is_some())
            }
            "sort" | "sor" => self.sort(h, lines.unwrap_or(whole), args, bang),
            "d" | "de" | "del" | "dele" | "delet" | "delete" => {
                self.line_op(sh, h, Op::Delete, lines.unwrap_or(default_line), args, 1)
            }
            "y" | "ya" | "yan" | "yank" => {
                self.line_op(sh, h, Op::Yank, lines.unwrap_or(default_line), args, 1)
            }
            ">" | ">>" | ">>>" => {
                let n = name.len();
                self.line_op(sh, h, Op::Indent, lines.unwrap_or(default_line), "", n)
            }
            "<" | "<<" | "<<<" => {
                let n = name.len();
                self.line_op(sh, h, Op::Outdent, lines.unwrap_or(default_line), "", n)
            }
            "m" | "mo" | "mov" | "move" | "t" | "co" | "cop" | "copy" => {
                let copy = matches!(name, "t" | "co" | "cop" | "copy");
                let (dest, _) = self.parse_addr(sh, &doc, args, cur_line)?;
                let dest = dest.ok_or("Invalid address")?;
                self.move_lines(h, lines.unwrap_or(default_line), dest, copy)?;
            }
            "j" | "jo" | "joi" | "join" => {
                let (a, b) = lines.unwrap_or(default_line);
                // one line, or none given, joins with the next one
                let b = if a == b { (a + 1).min(last) } else { b };
                self.cur = vec![Cur::at(doc.line_start(a))];
                self.primary = 0;
                self.mode = Mode::Normal;
                self.join(h, Some(b - a + 1), !bang);
            }
            "u" | "un" | "und" | "undo" => self.undo(h, false, 1),
            "red" | "redo" => self.undo(h, true, 1),
            "se" | "set" => self.set_options(sh, h, args)?,
            "k" | "ma" | "mar" | "mark" => {
                let c = args.chars().next().ok_or("Argument required")?;
                let line = lines.map_or(cur_line, |l| l.1);
                self.marks.insert(c, doc.line_start(line));
            }
            other => return Err(format!("Not an editor command: {other}")),
        }
        Ok(())
    }

    fn set_options(&mut self, sh: &mut Shared, h: &mut dyn Host, args: &str) -> Result<(), String> {
        for opt in args.split_whitespace() {
            let (name, on) = match opt.strip_prefix("no") {
                Some(n) if !n.is_empty() => (n, false),
                _ => (opt.trim_end_matches('!'), true),
            };
            match name {
                "ic" | "ignorecase" => sh.opts.ignorecase = on,
                "scs" | "smartcase" => sh.opts.smartcase = on,
                "hls" | "hlsearch" => sh.hl_search = on,
                "wrap" => {
                    h.command(HostCmd::SetWrap(on));
                }
                "nu" | "number" | "rnu" | "relativenumber" | "list" | "et" | "expandtab" | "ai"
                | "autoindent" | "is" | "incsearch" | "cul" | "cursorline" | "ru" | "ruler"
                | "smd" | "showmode" | "wrapscan" | "ws" | "ts" | "sw" | "tabstop" => {}
                other if other.contains('=') => {}
                other => return Err(format!("Unknown option: {other}")),
            }
        }
        Ok(())
    }

    fn line_op(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        op: Op,
        (l1, l2): (usize, usize),
        args: &str,
        times: usize,
    ) {
        let doc = self.doc(h);
        let mut args = args.trim();
        let mut reg = None;
        if let Some(c) = args.chars().next()
            && !c.is_ascii_digit()
            && crate::register::Registers::is_valid(c)
        {
            reg = Some(c);
            args = args[c.len_utf8()..].trim();
        }
        let (mut l1, mut l2) = (l1, l2);
        if let Ok(n) = args.parse::<usize>() {
            l1 = l2;
            l2 = (l1 + n.max(1) - 1).min(doc.last_line());
        }
        let tgt = line_tgt(&doc, l1, l2, self.primary);
        let cmd = Cmd {
            reg,
            count: None,
            kind: CmdKind::Op(op, Target::Lines),
            dot_keys: Vec::new(),
            change: false,
            needs_pattern: false,
        };
        self.mode = Mode::Normal;
        let keep = self.cur.clone();
        self.run_op(sh, h, op, vec![tgt], &cmd, times);
        if op == Op::Yank {
            self.cur = keep;
        }
    }

    fn move_lines(
        &mut self,
        h: &mut dyn Host,
        (l1, l2): (usize, usize),
        dest: Addr,
        copy: bool,
    ) -> Result<(), String> {
        let doc = self.doc(h);
        let last = doc.last_line();
        let dest = dest.clamp(-1, last as Addr);
        if !copy && dest >= l1 as Addr - 1 && dest <= l2 as Addr {
            if dest > l1 as Addr - 1 && dest < l2 as Addr {
                return Err("Cannot move a range of lines into itself".into());
            }
            return Ok(());
        }
        let mut text = doc.slice(doc.line_start(l1)..doc.next_line_start(l2));
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let mut eops = Vec::new();
        if !copy {
            let mut start = doc.line_start(l1);
            let end = doc.next_line_start(l2);
            if end == doc.len() && !doc.ends_with_newline() && start > 0 {
                start -= 1;
            }
            eops.push(Eop::edit(start..end, ""));
        }
        let moved_lines = l2 - l1 + 1;
        let lastline_len = text
            .trim_end_matches('\n')
            .rsplit('\n')
            .next()
            .map_or(0, |l| l.chars().count());
        let indent = text
            .trim_end_matches('\n')
            .rsplit('\n')
            .next()
            .map_or(0, |l| {
                l.chars().take_while(|c| *c == ' ' || *c == '\t').count()
            });
        let _ = (moved_lines, lastline_len);
        let at_end = dest >= last as Addr;
        let (at, body, caret) = if at_end && !doc.ends_with_newline() {
            let trimmed = text.trim_end_matches('\n');
            let body = format!("\n{trimmed}");
            let n = body.chars().count();
            let caret_off =
                n - trimmed.rsplit('\n').next().map_or(0, |l| l.chars().count()) + indent;
            (doc.len(), body, caret_off)
        } else {
            let at = if dest < 0 {
                0
            } else {
                doc.next_line_start(dest as usize)
            };
            let n = text.chars().count();
            let last_len = text
                .trim_end_matches('\n')
                .rsplit('\n')
                .next()
                .map_or(0, |l| l.chars().count());
            (at, text.clone(), n - 1 - last_len + indent)
        };
        let mut e = Eop::new(at..at, body, Caret::Rel(caret));
        e.primary = true;
        eops.push(e);
        self.mode = Mode::Normal;
        self.apply_eops(h, eops);
        Ok(())
    }

    fn sort(&mut self, h: &mut dyn Host, (l1, l2): (usize, usize), args: &str, reverse: bool) {
        let doc = self.doc(h);
        let (mut numeric, mut fold, mut unique) = (false, false, false);
        for c in args.chars() {
            match c {
                'n' => numeric = true,
                'i' => fold = true,
                'u' => unique = true,
                _ => {}
            }
        }
        let mut lines: Vec<String> = (l1..=l2).map(|l| doc.line_text(l)).collect();
        let key = |s: &String| -> (i128, String) {
            if numeric {
                let re = regex::Regex::new(r"-?\d+").expect("static pattern");
                let n = re
                    .find(s)
                    .and_then(|m| m.as_str().parse::<i128>().ok())
                    .unwrap_or(i128::MIN);
                (n, String::new())
            } else if fold {
                (0, s.to_lowercase())
            } else {
                (0, s.clone())
            }
        };
        lines.sort_by_key(|s| key(s));
        if reverse {
            lines.reverse();
        }
        if unique {
            lines.dedup_by(|a, b| key(a) == key(b));
        }
        let range = doc.line_start(l1)..doc.line_end(l2);
        let mut e = Eop::new(range, lines.join("\n"), Caret::Rel(0));
        e.primary = true;
        self.mode = Mode::Normal;
        self.apply_eops(h, vec![e]);
    }

    fn normal(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        (l1, l2): (usize, usize),
        args: &str,
        ranged: bool,
    ) {
        let keys = parse_keys(args);
        let doc = self.doc(h);
        self.compound_begin(h);
        let targets: Vec<usize> = if ranged {
            (l1..=l2).map(|l| doc.line_start(l)).collect()
        } else {
            vec![self.cur[self.primary].head]
        };
        let saved = std::mem::replace(&mut self.norm_tracked, targets);
        let n = self.norm_tracked.len();
        for i in 0..n {
            let at = self.norm_tracked[i];
            if at == usize::MAX {
                continue;
            }
            if ranged {
                self.mode = Mode::Normal;
                self.pending.clear();
                self.cur = vec![Cur::at(at)];
                self.primary = 0;
            }
            self.feed_synth(sh, h, &keys);
            self.end_normal_keys(sh, h);
        }
        self.norm_tracked = saved;
        self.compound_end(h);
    }

    // leaves whatever a `:normal` command left half done
    pub(crate) fn end_normal_keys(&mut self, sh: &mut Shared, h: &mut dyn Host) {
        self.cmdline = None;
        self.pending.clear();
        match self.mode {
            Mode::Insert => self.exit_insert(sh, h),
            Mode::Replace => self.exit_replace(sh, h),
            Mode::Visual(_) => self.exit_visual(h),
            Mode::Normal => {}
        }
        let _ = Key::plain(Code::Esc);
    }

    fn global(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        (l1, l2): (usize, usize),
        args: &str,
        invert: bool,
    ) -> Result<(), String> {
        let mut chars = args.chars();
        let delim = chars
            .next()
            .ok_or("Regular expression missing from :global")?;
        let body = &args[delim.len_utf8()..];
        let end = find_delim(body, delim).unwrap_or(body.len());
        let pattern = &body[..end];
        let command = body.get(end + delim.len_utf8()..).unwrap_or("").trim();
        let command = if command.is_empty() { "p" } else { command };
        let pattern = if pattern.is_empty() {
            sh.search
                .as_ref()
                .map(|s| s.pattern.clone())
                .unwrap_or_default()
        } else {
            pattern.to_string()
        };
        let re = compile_forced(&pattern, sh.case(), None)
            .ok_or_else(|| format!("Invalid pattern: {pattern}"))?;
        let doc = self.doc(h);
        let hay = Haystack::new(&doc);
        let mut matching = vec![false; doc.line_count()];
        for m in re.find_iter(&hay.text) {
            let line = doc.line_of(doc.rope.byte_to_char(m.start()));
            matching[line] = true;
        }
        let marked: Vec<usize> = (l1..=l2)
            .filter(|l| matching[*l] != invert)
            .map(|l| doc.line_start(l))
            .collect();
        if marked.is_empty() {
            return Err(format!("Pattern not found: {pattern}"));
        }
        self.compound_begin(h);
        let saved = std::mem::replace(&mut self.tracked, marked);
        let n = self.tracked.len();
        for i in 0..n {
            let at = self.tracked[i];
            if at == usize::MAX {
                continue;
            }
            self.mode = Mode::Normal;
            self.cur = vec![Cur::at(at)];
            self.primary = 0;
            if let Err(e) = self.run_ex(sh, h, command) {
                self.tracked = saved;
                self.compound_end(h);
                return Err(e);
            }
        }
        self.tracked = saved;
        self.compound_end(h);
        Ok(())
    }

    pub(crate) fn repeat_substitute(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        range: (usize, usize),
    ) -> Result<(), String> {
        let Some(last) = sh.last_sub.clone() else {
            return Err("No previous substitute".into());
        };
        self.do_substitute(sh, h, range, &last.pattern, &last.replacement, "")
    }

    fn substitute(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        range: (usize, usize),
        args: &str,
    ) -> Result<(), String> {
        let Some(delim) = args
            .chars()
            .next()
            .filter(|c| !c.is_alphanumeric() && !c.is_whitespace() && *c != '"' && *c != '|')
        else {
            // `:s` with flags or nothing repeats the last one
            if sh.last_sub.is_none() {
                return Err("No previous substitute".into());
            }
            let last = sh.last_sub.clone().expect("checked");
            let flags: String = args
                .chars()
                .filter(|c| c.is_alphabetic() || *c == '&')
                .collect();
            return self.do_substitute(sh, h, range, &last.pattern, &last.replacement, &flags);
        };
        let body = &args[delim.len_utf8()..];
        let end = find_delim(body, delim).unwrap_or(body.len());
        let pattern = &body[..end];
        let after = body.get(end + delim.len_utf8()..).unwrap_or("");
        let end2 = find_delim(after, delim).unwrap_or(after.len());
        let replacement = &after[..end2];
        let tail = after.get(end2 + delim.len_utf8()..).unwrap_or("").trim();
        let flags: String = tail
            .chars()
            .take_while(|c| c.is_alphabetic() || *c == '&')
            .collect();
        let count_text = tail[flags.len()..].trim();
        let mut range = range;
        if let Ok(n) = count_text.parse::<usize>() {
            let doc = self.doc(h);
            range = (range.1, (range.1 + n.max(1) - 1).min(doc.last_line()));
        }
        let pattern = if pattern.is_empty() {
            sh.search
                .as_ref()
                .map(|s| s.pattern.clone())
                .unwrap_or_default()
        } else {
            pattern.to_string()
        };
        self.do_substitute(sh, h, range, &pattern, replacement, &flags)
    }

    fn do_substitute(
        &mut self,
        sh: &mut Shared,
        h: &mut dyn Host,
        (l1, l2): (usize, usize),
        pattern: &str,
        replacement: &str,
        flags: &str,
    ) -> Result<(), String> {
        if pattern.is_empty() {
            return Err("No previous regular expression".into());
        }
        let force = if flags.contains('I') {
            Some(false)
        } else if flags.contains('i') {
            Some(true)
        } else {
            None
        };
        let re = compile_forced(pattern, sh.case(), force)
            .ok_or_else(|| format!("Invalid pattern: {pattern}"))?;
        sh.last_sub = Some(SubCmd {
            pattern: pattern.to_string(),
            replacement: replacement.to_string(),
            flags: flags.to_string(),
        });
        sh.search = Some(crate::engine::SearchState {
            pattern: pattern.to_string(),
            forward: true,
        });
        sh.regs.last_search = pattern.to_string();
        sh.hl_search = true;
        let doc = self.doc(h);
        let hay = Haystack::new(&doc);
        let start = doc.rope.char_to_byte(doc.line_start(l1));
        let end = doc.rope.char_to_byte(doc.next_line_start(l2));
        let global = flags.contains('g');
        let mut items: Vec<(Range<usize>, String)> = Vec::new();
        let mut last_line = None;
        for caps in re.captures_iter(&hay.text) {
            let m = caps.get(0).expect("whole match");
            let tail_ok = m.start() == end && end == hay.text.len() && !doc.ends_with_newline();
            if m.start() < start || m.start() > end || (m.start() == end && !tail_ok) {
                continue;
            }
            // an empty match at the very end of the text after a final newline is not a line
            if m.is_empty() && m.start() == hay.text.len() && doc.ends_with_newline() {
                continue;
            }
            let from = doc.rope.byte_to_char(m.start());
            let to = doc.rope.byte_to_char(m.end());
            if !global {
                let line = doc.line_of(from);
                if last_line == Some(line) {
                    continue;
                }
                last_line = Some(line);
            }
            items.push((from..to, expand(&caps, replacement)));
        }
        if items.is_empty() {
            return Err(format!("Pattern not found: {pattern}"));
        }
        if flags.contains('n') {
            h.command(HostCmd::Message(format!("{} matches", items.len())));
            return Ok(());
        }
        self.mode = Mode::Normal;
        if flags.contains('c') {
            self.group_begin(h);
            self.confirm = Some(Confirm {
                items,
                index: 0,
                delta: 0,
                prompt: replacement.to_string(),
                last_applied: None,
            });
            return Ok(());
        }
        let n = items.len();
        let mut eops: Vec<Eop> = items.into_iter().map(|(r, t)| Eop::edit(r, t)).collect();
        if let Some(e) = eops.last_mut() {
            let line = doc.line_of(e.range.start);
            e.caret = Some(Caret::Pre(doc.line_start(line)));
            e.primary = true;
        }
        self.apply_eops(h, eops);
        if n > 2 {
            h.command(HostCmd::Message(format!("{n} substitutions")));
        }
        Ok(())
    }

    pub(crate) fn confirm_step(&mut self, sh: &mut Shared, h: &mut dyn Host, key: Key) {
        let _ = sh;
        let Some(mut c) = self.confirm.take() else {
            return;
        };
        let apply_one = |this: &mut Vim, h: &mut dyn Host, c: &mut Confirm| {
            let (range, text) = c.items[c.index].clone();
            let shifted =
                (range.start as isize + c.delta) as usize..(range.end as isize + c.delta) as usize;
            let len = text.chars().count();
            c.delta += len as isize - range.len() as isize;
            let doc = this.doc(h);
            let line = doc.line_of(shifted.start);
            let mut e = Eop::new(shifted.clone(), text, Caret::Rel(0));
            e.primary = true;
            this.apply_eops(h, vec![e]);
            c.last_applied = Some(doc.line_start(line).min(shifted.start));
            c.index += 1;
        };
        let mut done = false;
        match key.char() {
            Some('y') => apply_one(self, h, &mut c),
            Some('n') => c.index += 1,
            Some('l') => {
                apply_one(self, h, &mut c);
                done = true;
            }
            Some('a') => {
                while c.index < c.items.len() {
                    apply_one(self, h, &mut c);
                }
            }
            Some('q') => done = true,
            _ if key.is_esc() => done = true,
            _ => {}
        }
        if done || c.index >= c.items.len() {
            if let Some(at) = c.last_applied {
                self.cur = vec![Cur::at(at)];
                self.primary = 0;
            }
            self.mode = Mode::Normal;
            self.sel_dirty = true;
            self.group_end(h);
            return;
        }
        self.confirm = Some(c);
    }

    pub(crate) fn confirm_highlight(&self) -> Option<Sel> {
        let c = self.confirm.as_ref()?;
        let (range, _) = c.items.get(c.index)?;
        Some(Sel {
            anchor: (range.start as isize + c.delta) as usize,
            head: (range.end as isize + c.delta) as usize,
        })
    }
}

// position of the next unescaped delimiter
fn find_delim(text: &str, delim: char) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == delim {
            return Some(i);
        }
    }
    None
}

// the command name and what follows it
fn split_name(text: &str) -> (&str, &str) {
    let first = text.chars().next().unwrap_or(' ');
    if first.is_alphabetic() {
        let end = text
            .char_indices()
            .find(|(_, c)| !c.is_alphabetic())
            .map_or(text.len(), |(i, _)| i);
        let name = &text[..end];
        return (name, &text[end..]);
    }
    let run: usize = text
        .chars()
        .take_while(|c| *c == first)
        .map(char::len_utf8)
        .sum();
    if matches!(first, '<' | '>' | '&') {
        return (&text[..run], &text[run..]);
    }
    (&text[..first.len_utf8()], &text[first.len_utf8()..])
}

// the replacement text of a match: `&`, `\1`, escapes and the case modifiers
fn expand(caps: &Captures, rep: &str) -> String {
    let mut out = String::new();
    let mut one_shot: Option<bool> = None;
    let mut mode: Option<bool> = None;
    let push = |out: &mut String, s: &str, one_shot: &mut Option<bool>, mode: Option<bool>| {
        for c in s.chars() {
            let up = match one_shot.take() {
                Some(u) => Some(u),
                None => mode,
            };
            match up {
                Some(true) => out.extend(c.to_uppercase()),
                Some(false) => out.extend(c.to_lowercase()),
                None => out.push(c),
            }
        }
    };
    let whole = caps.get(0).map_or("", |m| m.as_str());
    let mut chars = rep.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '&' => push(&mut out, whole, &mut one_shot, mode),
            '\\' => match chars.next() {
                Some('&') => push(&mut out, "&", &mut one_shot, mode),
                Some(d @ '0'..='9') => {
                    let n = d as usize - '0' as usize;
                    let text = caps.get(n).map_or("", |m| m.as_str());
                    push(&mut out, text, &mut one_shot, mode)
                }
                Some('n' | 'r') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('u') => one_shot = Some(true),
                Some('l') => one_shot = Some(false),
                Some('U') => mode = Some(true),
                Some('L') => mode = Some(false),
                Some('e' | 'E') => mode = None,
                Some(other) => push(&mut out, &other.to_string(), &mut one_shot, mode),
                None => out.push('\\'),
            },
            other => push(&mut out, &other.to_string(), &mut one_shot, mode),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_split_from_their_arguments() {
        assert_eq!(split_name("s/a/b/g"), ("s", "/a/b/g"));
        assert_eq!(split_name("g/foo/d"), ("g", "/foo/d"));
        assert_eq!(split_name("norm A;"), ("norm", " A;"));
        assert_eq!(split_name(">>"), (">>", ""));
        assert_eq!(split_name("sort u"), ("sort", " u"));
        assert_eq!(split_name("&&"), ("&&", ""));
        assert_eq!(split_name("w"), ("w", ""));
    }

    #[test]
    fn replacement_expansion() {
        let re = regex::Regex::new(r"(\w+)-(\w+)").unwrap();
        let caps = re.captures("ab-cd").unwrap();
        assert_eq!(expand(&caps, r"\2-\1"), "cd-ab");
        assert_eq!(expand(&caps, "[&]"), "[ab-cd]");
        assert_eq!(expand(&caps, r"\u\1 \U\2\e!"), "Ab CD!");
        assert_eq!(expand(&caps, r"a\rb"), "a\nb");
        assert_eq!(expand(&caps, r"\&"), "&");
    }

    #[test]
    fn delimiters_skip_escaped_ones() {
        assert_eq!(find_delim(r"a\/b/c", '/'), Some(4));
        assert_eq!(find_delim("abc", '/'), None);
    }
}
