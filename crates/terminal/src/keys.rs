// translates gpui key names into the bytes a terminal program expects

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub cmd: bool,
}

impl Mods {
    fn any(self) -> bool {
        self.ctrl || self.alt || self.shift
    }

    // xterm modifier parameter: 1 plus shift, alt and ctrl bits
    fn param(self) -> u8 {
        1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.ctrl)
    }
}

fn csi(final_byte: char, mods: Mods) -> Vec<u8> {
    if mods.any() {
        format!("\x1b[1;{}{final_byte}", mods.param()).into_bytes()
    } else {
        format!("\x1b[{final_byte}").into_bytes()
    }
}

// cursor keys and home/end switch to SS3 in application cursor mode
fn cursor_key(final_byte: char, mods: Mods, app_cursor: bool) -> Vec<u8> {
    if app_cursor && !mods.any() {
        format!("\x1bO{final_byte}").into_bytes()
    } else {
        csi(final_byte, mods)
    }
}

fn tilde(code: u8, mods: Mods) -> Vec<u8> {
    if mods.any() {
        format!("\x1b[{code};{}~", mods.param()).into_bytes()
    } else {
        format!("\x1b[{code}~").into_bytes()
    }
}

fn function_key(n: u8, mods: Mods) -> Option<Vec<u8>> {
    let tilde_code = match n {
        1..=4 => {
            let final_byte = ['P', 'Q', 'R', 'S'][usize::from(n) - 1];
            return Some(if mods.any() {
                format!("\x1b[1;{}{final_byte}", mods.param()).into_bytes()
            } else {
                format!("\x1bO{final_byte}").into_bytes()
            });
        }
        5 => 15,
        6 => 17,
        7 => 18,
        8 => 19,
        9 => 20,
        10 => 21,
        11 => 23,
        12 => 24,
        13 => 25,
        14 => 26,
        15 => 28,
        16 => 29,
        17 => 31,
        18 => 32,
        19 => 33,
        20 => 34,
        _ => return None,
    };
    Some(tilde(tilde_code, mods))
}

fn control_byte(c: char) -> Option<u8> {
    Some(match c {
        'a'..='z' => c as u8 - b'a' + 1,
        'A'..='Z' => c as u8 - b'A' + 1,
        '@' | '2' | ' ' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '/' | '7' | '-' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

fn with_meta(mut bytes: Vec<u8>, alt: bool) -> Vec<u8> {
    if alt {
        bytes.insert(0, 0x1b);
    }
    bytes
}

// bytes for a key press, None when the key is plain text (left to the input handler)
// or has no terminal meaning
pub fn encode_key(key: &str, mods: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    if mods.cmd {
        return None;
    }
    let bytes = match key {
        "enter" => with_meta(b"\r".to_vec(), mods.alt),
        "tab" if mods.shift => b"\x1b[Z".to_vec(),
        "tab" => with_meta(b"\t".to_vec(), mods.alt),
        "escape" => with_meta(b"\x1b".to_vec(), mods.alt),
        "backspace" if mods.ctrl => with_meta(vec![0x08], mods.alt),
        "backspace" => with_meta(vec![0x7f], mods.alt),
        "delete" => tilde(3, mods),
        "insert" => tilde(2, mods),
        "pageup" => tilde(5, mods),
        "pagedown" => tilde(6, mods),
        "up" => cursor_key('A', mods, app_cursor),
        "down" => cursor_key('B', mods, app_cursor),
        "right" => cursor_key('C', mods, app_cursor),
        "left" => cursor_key('D', mods, app_cursor),
        "home" => cursor_key('H', mods, app_cursor),
        "end" => cursor_key('F', mods, app_cursor),
        "space" if mods.ctrl => with_meta(vec![0], mods.alt),
        "space" if mods.alt => b"\x1b ".to_vec(),
        _ => {
            if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
                return function_key(n, mods);
            }
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return None;
            };
            if mods.ctrl {
                with_meta(vec![control_byte(c)?], mods.alt)
            } else if mods.alt {
                let c = if mods.shift {
                    c.to_ascii_uppercase()
                } else {
                    c
                };
                with_meta(c.to_string().into_bytes(), true)
            } else {
                return None;
            }
        }
    };
    Some(bytes)
}

// text to send for a paste: bracketed when the program asked for it
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        // an embedded escape could end the bracket early
        let clean = text.replace('\x1b', "");
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: false,
        cmd: false,
    };
    const CTRL: Mods = Mods { ctrl: true, ..NONE };
    const ALT: Mods = Mods { alt: true, ..NONE };
    const SHIFT: Mods = Mods {
        shift: true,
        ..NONE
    };

    fn enc(key: &str, mods: Mods) -> Option<String> {
        encode_key(key, mods, false).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    #[test]
    fn plain_text_is_left_to_the_input_handler() {
        assert_eq!(enc("a", NONE), None);
        assert_eq!(enc("a", SHIFT), None);
        assert_eq!(enc("space", NONE), None);
    }

    #[test]
    fn special_keys() {
        assert_eq!(enc("enter", NONE).as_deref(), Some("\r"));
        assert_eq!(enc("tab", NONE).as_deref(), Some("\t"));
        assert_eq!(enc("tab", SHIFT).as_deref(), Some("\x1b[Z"));
        assert_eq!(enc("escape", NONE).as_deref(), Some("\x1b"));
        assert_eq!(enc("backspace", NONE).as_deref(), Some("\x7f"));
        assert_eq!(enc("delete", NONE).as_deref(), Some("\x1b[3~"));
        assert_eq!(enc("pageup", NONE).as_deref(), Some("\x1b[5~"));
    }

    #[test]
    fn arrows_follow_the_cursor_mode() {
        assert_eq!(enc("up", NONE).as_deref(), Some("\x1b[A"));
        let app = encode_key("up", NONE, true).unwrap();
        assert_eq!(app, b"\x1bOA");
        assert_eq!(enc("left", CTRL).as_deref(), Some("\x1b[1;5D"));
        // modifiers force the CSI form even in application mode
        let app = encode_key("right", ALT, true).unwrap();
        assert_eq!(app, b"\x1b[1;3C");
        assert_eq!(enc("home", NONE).as_deref(), Some("\x1b[H"));
        assert_eq!(enc("end", SHIFT).as_deref(), Some("\x1b[1;2F"));
    }

    #[test]
    fn function_keys() {
        assert_eq!(enc("f1", NONE).as_deref(), Some("\x1bOP"));
        assert_eq!(enc("f1", SHIFT).as_deref(), Some("\x1b[1;2P"));
        assert_eq!(enc("f5", NONE).as_deref(), Some("\x1b[15~"));
        assert_eq!(enc("f12", CTRL).as_deref(), Some("\x1b[24;5~"));
        assert_eq!(enc("f21", NONE), None);
    }

    #[test]
    fn control_combos() {
        assert_eq!(encode_key("c", CTRL, false).unwrap(), vec![3]);
        assert_eq!(encode_key("a", CTRL, false).unwrap(), vec![1]);
        assert_eq!(encode_key("z", CTRL, false).unwrap(), vec![26]);
        assert_eq!(encode_key("space", CTRL, false).unwrap(), vec![0]);
        assert_eq!(encode_key("[", CTRL, false).unwrap(), vec![0x1b]);
        assert_eq!(encode_key("\\", CTRL, false).unwrap(), vec![0x1c]);
        assert_eq!(encode_key("/", CTRL, false).unwrap(), vec![0x1f]);
        assert_eq!(encode_key("backspace", CTRL, false).unwrap(), vec![8]);
        assert_eq!(enc("1", CTRL), None);
    }

    #[test]
    fn alt_acts_as_meta() {
        assert_eq!(enc("b", ALT).as_deref(), Some("\x1bb"));
        assert_eq!(enc(".", ALT).as_deref(), Some("\x1b."));
        assert_eq!(enc("enter", ALT).as_deref(), Some("\x1b\r"));
        assert_eq!(enc("backspace", ALT).as_deref(), Some("\x1b\x7f"));
        let alt_shift = Mods {
            alt: true,
            shift: true,
            ..NONE
        };
        assert_eq!(enc("b", alt_shift).as_deref(), Some("\x1bB"));
        let ctrl_alt = Mods {
            ctrl: true,
            alt: true,
            ..NONE
        };
        assert_eq!(encode_key("b", ctrl_alt, false).unwrap(), vec![0x1b, 2]);
    }

    #[test]
    fn command_combos_are_never_sent() {
        let cmd = Mods { cmd: true, ..NONE };
        assert_eq!(enc("c", cmd), None);
        assert_eq!(enc("left", cmd), None);
    }

    #[test]
    fn paste_modes() {
        assert_eq!(paste_bytes("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(
            paste_bytes("x\x1by", true),
            b"\x1b[200~xy\x1b[201~".to_vec()
        );
    }
}
