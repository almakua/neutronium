// keys as the state machine sees them, plus the `<esc>` style notation of mappings

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Code {
    Char(char),
    Esc,
    Enter,
    Backspace,
    Tab,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub code: Code,
    pub ctrl: bool,
}

impl Key {
    pub fn ch(c: char) -> Self {
        Self {
            code: Code::Char(c),
            ctrl: false,
        }
    }

    pub fn ctrl(c: char) -> Self {
        Self {
            code: Code::Char(c),
            ctrl: true,
        }
    }

    pub fn plain(code: Code) -> Self {
        Self { code, ctrl: false }
    }

    pub fn esc() -> Self {
        Self::plain(Code::Esc)
    }

    pub fn is_esc(&self) -> bool {
        self.code == Code::Esc || (self.ctrl && self.code == Code::Char('['))
    }

    // the plain character, when the key has no modifier
    pub fn char(&self) -> Option<char> {
        match self.code {
            Code::Char(c) if !self.ctrl => Some(c),
            _ => None,
        }
    }

    pub fn is_ctrl(&self, c: char) -> bool {
        self.ctrl && self.code == Code::Char(c)
    }
}

// one step of a mapping's right hand side
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Key(Key),
    // a palette action by registered name
    Action(String),
}

fn named(name: &str) -> Option<Key> {
    Some(match name {
        "esc" => Key::esc(),
        "cr" | "enter" | "return" => Key::plain(Code::Enter),
        "bs" | "backspace" => Key::plain(Code::Backspace),
        "tab" => Key::plain(Code::Tab),
        "del" | "delete" => Key::plain(Code::Delete),
        "space" => Key::ch(' '),
        "lt" => Key::ch('<'),
        "bar" => Key::ch('|'),
        "bslash" => Key::ch('\\'),
        "up" => Key::plain(Code::Up),
        "down" => Key::plain(Code::Down),
        "left" => Key::plain(Code::Left),
        "right" => Key::plain(Code::Right),
        "home" => Key::plain(Code::Home),
        "end" => Key::plain(Code::End),
        "pageup" => Key::plain(Code::PageUp),
        "pagedown" => Key::plain(Code::PageDown),
        _ => return None,
    })
}

fn special(name: &str, leader: &str) -> Option<Vec<Key>> {
    let lower = name.to_ascii_lowercase();
    if lower == "leader" {
        return Some(leader.chars().map(Key::ch).collect());
    }
    if let Some(key) = named(&lower) {
        return Some(vec![key]);
    }
    let rest = lower.strip_prefix("c-")?;
    let mut chars = rest.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return named(rest).map(|k| vec![Key { ctrl: true, ..k }]);
    }
    Some(vec![Key::ctrl(c)])
}

// `jk<esc><c-r><leader>w`, or `<action>name` as the whole string
pub fn parse_steps(text: &str, leader: &str) -> Vec<Step> {
    if let Some(name) = text.strip_prefix("<action>") {
        return vec![Step::Action(name.trim().to_string())];
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '<'
            && let Some(end) = chars[i + 1..].iter().position(|&c| c == '>')
        {
            let name: String = chars[i + 1..i + 1 + end].iter().collect();
            if let Some(keys) = special(&name, leader) {
                out.extend(keys.into_iter().map(Step::Key));
                i += end + 2;
                continue;
            }
        }
        out.push(Step::Key(Key::ch(chars[i])));
        i += 1;
    }
    out
}

pub fn parse_keys(text: &str) -> Vec<Key> {
    parse_steps(text, " ")
        .into_iter()
        .filter_map(|s| match s {
            Step::Key(k) => Some(k),
            Step::Action(_) => None,
        })
        .collect()
}

pub fn to_notation(keys: &[Key]) -> String {
    let mut out = String::new();
    for key in keys {
        match (key.code, key.ctrl) {
            (Code::Char('<'), false) => out.push_str("<lt>"),
            (Code::Char(c), false) => out.push(c),
            (Code::Char(c), true) => out.push_str(&format!("<c-{c}>")),
            (code, ctrl) => {
                let name = match code {
                    Code::Esc => "esc",
                    Code::Enter => "cr",
                    Code::Backspace => "bs",
                    Code::Tab => "tab",
                    Code::Delete => "del",
                    Code::Up => "up",
                    Code::Down => "down",
                    Code::Left => "left",
                    Code::Right => "right",
                    Code::Home => "home",
                    Code::End => "end",
                    Code::PageUp => "pageup",
                    Code::PageDown => "pagedown",
                    Code::Char(_) => unreachable!(),
                };
                if ctrl {
                    out.push_str(&format!("<c-{name}>"));
                } else {
                    out.push_str(&format!("<{name}>"));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notation_roundtrip() {
        let keys = parse_keys("ihi<esc><c-r>a<cr><lt>");
        assert_eq!(keys.len(), 8);
        assert_eq!(keys[3], Key::esc());
        assert_eq!(keys[4], Key::ctrl('r'));
        assert_eq!(parse_keys(&to_notation(&keys)), keys);
    }

    #[test]
    fn leader_and_actions() {
        let steps = parse_steps("<leader>w", ",");
        assert_eq!(
            steps,
            vec![Step::Key(Key::ch(',')), Step::Key(Key::ch('w'))]
        );
        assert_eq!(
            parse_steps("<action>workspace::SplitRight", " "),
            vec![Step::Action("workspace::SplitRight".into())]
        );
    }

    #[test]
    fn unknown_names_stay_literal() {
        assert_eq!(parse_keys("<x>").len(), 3);
    }
}
