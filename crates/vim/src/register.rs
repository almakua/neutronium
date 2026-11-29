use std::collections::{HashMap, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegKind {
    Char,
    Line,
    Block,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Register {
    pub text: String,
    pub kind: RegKind,
}

impl Register {
    pub fn new(text: impl Into<String>, kind: RegKind) -> Self {
        Self {
            text: text.into(),
            kind,
        }
    }
}

#[derive(Default)]
pub struct Registers {
    named: HashMap<char, Register>,
    unnamed: Option<Register>,
    yank: Option<Register>,
    // "1 to "9, newest first
    history: VecDeque<Register>,
    small: Option<Register>,
    pub last_insert: String,
    pub last_command: String,
    pub last_search: String,
}

impl Registers {
    // a register by name, clipboard ones are the caller's business
    pub fn get(&self, name: Option<char>) -> Option<Register> {
        match name {
            None | Some('"') => self.unnamed.clone(),
            Some('0') => self.yank.clone(),
            Some(c @ '1'..='9') => self.history.get(c as usize - '1' as usize).cloned(),
            Some('-') => self.small.clone(),
            Some('.') => Some(Register::new(self.last_insert.clone(), RegKind::Char)),
            Some(':') => Some(Register::new(self.last_command.clone(), RegKind::Char)),
            Some('/') => Some(Register::new(self.last_search.clone(), RegKind::Char)),
            Some(c) => self
                .named
                .get(&c.to_ascii_lowercase())
                .cloned()
                .filter(|_| c.is_ascii_alphabetic()),
        }
    }

    pub fn is_valid(name: char) -> bool {
        name.is_ascii_alphanumeric()
            || matches!(name, '"' | '-' | '_' | '+' | '*' | '.' | ':' | '/' | '%')
    }

    fn put_named(&mut self, name: char, reg: Register) {
        let key = name.to_ascii_lowercase();
        if name.is_ascii_uppercase()
            && let Some(old) = self.named.get(&key)
        {
            // appending to a linewise register or with a linewise text makes it linewise
            let line = old.kind == RegKind::Line || reg.kind == RegKind::Line;
            let mut text = old.text.clone();
            if line && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&reg.text);
            let kind = if line { RegKind::Line } else { old.kind };
            self.named.insert(key, Register::new(text, kind));
            return;
        }
        self.named.insert(key, reg);
    }

    pub fn set_named(&mut self, name: char, reg: Register) {
        self.put_named(name, reg.clone());
        self.unnamed = self.get(Some(name)).or(Some(reg));
    }

    // a yank: `"0` unless a register was named
    pub fn yank(&mut self, name: Option<char>, reg: Register) {
        match name {
            Some('_') => {}
            Some(c) if c.is_ascii_alphabetic() => self.set_named(c, reg),
            Some(_) | None => {
                self.yank = Some(reg.clone());
                self.unnamed = Some(reg);
            }
        }
    }

    // a delete: `"1` shifted down for lines and long text, `"-` for small ones
    pub fn delete(&mut self, name: Option<char>, reg: Register, force_history: bool) {
        match name {
            Some('_') => return,
            Some(c) if c.is_ascii_alphabetic() => {
                self.set_named(c, reg.clone());
                self.shift(reg);
                return;
            }
            _ => {}
        }
        self.unnamed = Some(reg.clone());
        if reg.kind == RegKind::Line || reg.text.contains('\n') || force_history {
            self.shift(reg);
        } else {
            self.small = Some(reg);
        }
    }

    fn shift(&mut self, reg: Register) {
        self.history.push_front(reg);
        self.history.truncate(9);
    }

    // a macro or other text stored as a register
    pub fn set_text(&mut self, name: char, text: String) {
        self.put_named(name, Register::new(text, RegKind::Char));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(t: &str) -> Register {
        Register::new(t, RegKind::Char)
    }

    #[test]
    fn yank_goes_to_zero_and_unnamed() {
        let mut r = Registers::default();
        r.yank(None, c("a"));
        r.delete(None, c("b"), false);
        assert_eq!(r.get(None).unwrap().text, "b");
        assert_eq!(r.get(Some('0')).unwrap().text, "a");
        assert_eq!(r.get(Some('-')).unwrap().text, "b");
    }

    #[test]
    fn line_deletes_shift_the_history() {
        let mut r = Registers::default();
        r.delete(None, Register::new("one\n", RegKind::Line), false);
        r.delete(None, Register::new("two\n", RegKind::Line), false);
        assert_eq!(r.get(Some('1')).unwrap().text, "two\n");
        assert_eq!(r.get(Some('2')).unwrap().text, "one\n");
        assert!(r.get(Some('-')).is_none());
    }

    #[test]
    fn uppercase_appends() {
        let mut r = Registers::default();
        r.yank(Some('a'), c("foo"));
        r.yank(Some('A'), c("bar"));
        assert_eq!(r.get(Some('a')).unwrap().text, "foobar");
        r.yank(Some('A'), Register::new("x\n", RegKind::Line));
        let reg = r.get(Some('a')).unwrap();
        assert_eq!(reg.text, "foobar\nx\n");
        assert_eq!(reg.kind, RegKind::Line);
    }

    #[test]
    fn black_hole_keeps_everything() {
        let mut r = Registers::default();
        r.yank(None, c("keep"));
        r.delete(Some('_'), c("gone"), false);
        assert_eq!(r.get(None).unwrap().text, "keep");
    }
}
