// mouse reports for programs that ask for them (vim, htop, tmux)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    // motion without a pressed button
    None,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Press,
    Release,
    Motion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    pub button: Button,
    pub kind: Kind,
    // zero based cell
    pub col: usize,
    pub row: usize,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Sgr,
    Utf8,
    Legacy,
}

fn button_code(button: Button) -> u32 {
    match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
        Button::None => 3,
        Button::WheelUp => 64,
        Button::WheelDown => 65,
    }
}

// None when the position cannot be expressed in the chosen encoding
pub fn encode(report: Report, encoding: Encoding) -> Option<Vec<u8>> {
    let mut code = button_code(report.button);
    if report.kind == Kind::Motion {
        code += 32;
    }
    code += 4 * u32::from(report.shift) + 8 * u32::from(report.alt) + 16 * u32::from(report.ctrl);
    let (col, row) = (report.col + 1, report.row + 1);
    match encoding {
        Encoding::Sgr => {
            let end = if report.kind == Kind::Release {
                'm'
            } else {
                'M'
            };
            Some(format!("\x1b[<{code};{col};{row}{end}").into_bytes())
        }
        Encoding::Utf8 | Encoding::Legacy => {
            // legacy reports have no release button, it is always 3
            let code = if report.kind == Kind::Release {
                code - button_code(report.button) + 3
            } else {
                code
            };
            let limit = if encoding == Encoding::Utf8 {
                2015
            } else {
                223
            };
            if col > limit || row > limit {
                return None;
            }
            let mut out = b"\x1b[M".to_vec();
            for value in [32 + code, 32 + col as u32, 32 + row as u32] {
                let c = char::from_u32(value)?;
                let mut buf = [0u8; 4];
                if encoding == Encoding::Utf8 {
                    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                } else {
                    out.push(value as u8);
                }
            }
            Some(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(button: Button, kind: Kind, col: usize, row: usize) -> Report {
        Report {
            button,
            kind,
            col,
            row,
            shift: false,
            alt: false,
            ctrl: false,
        }
    }

    #[test]
    fn sgr_press_and_release() {
        let press = report(Button::Left, Kind::Press, 4, 9);
        assert_eq!(encode(press, Encoding::Sgr).unwrap(), b"\x1b[<0;5;10M");
        let release = report(Button::Left, Kind::Release, 4, 9);
        assert_eq!(encode(release, Encoding::Sgr).unwrap(), b"\x1b[<0;5;10m");
    }

    #[test]
    fn sgr_motion_wheel_and_modifiers() {
        let motion = report(Button::Left, Kind::Motion, 0, 0);
        assert_eq!(encode(motion, Encoding::Sgr).unwrap(), b"\x1b[<32;1;1M");
        let wheel = Report {
            ctrl: true,
            ..report(Button::WheelUp, Kind::Press, 1, 2)
        };
        assert_eq!(encode(wheel, Encoding::Sgr).unwrap(), b"\x1b[<80;2;3M");
        let hover = report(Button::None, Kind::Motion, 0, 0);
        assert_eq!(encode(hover, Encoding::Sgr).unwrap(), b"\x1b[<35;1;1M");
    }

    #[test]
    fn legacy_encoding() {
        let press = report(Button::Right, Kind::Press, 0, 0);
        assert_eq!(encode(press, Encoding::Legacy).unwrap(), b"\x1b[M\"!!");
        let release = report(Button::Right, Kind::Release, 0, 0);
        assert_eq!(encode(release, Encoding::Legacy).unwrap(), b"\x1b[M#!!");
        let far = report(Button::Left, Kind::Press, 300, 0);
        assert_eq!(encode(far, Encoding::Legacy), None);
        assert!(encode(far, Encoding::Utf8).is_some());
    }
}
