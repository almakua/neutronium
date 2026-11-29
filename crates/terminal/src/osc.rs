use std::path::PathBuf;

use crate::blocks::{END_LINK, MarkKind, encode_link};

const MAX_PAYLOAD: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    // inside an OSC that may still turn out to be a `7;` or `133;` one
    Osc,
    OscEscape,
    // inside an OSC that is none of ours, bytes pass through
    Pass,
    PassEscape,
}

// what the filter noticed in the stream, in order
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    // OSC 7, the working directory
    Cwd(PathBuf),
    // a prompt, input or command mark with the id of its command
    Mark(MarkKind, u32),
    // the command of the id ended
    End { id: u32, exit: Option<i32> },
}

// finds OSC 7 and OSC 133 in the raw pty stream, alacritty drops them. OSC 133 A, B and C
// open and close hyperlinks the grid cells keep, D is only reported
#[derive(Default)]
pub struct OscFilter {
    state: Option<State>,
    // bytes of the sequence seen so far, handed back if it is not ours
    held: Vec<u8>,
    next_id: u32,
    current: Option<u32>,
    ran: bool,
    ended: bool,
}

impl OscFilter {
    // nothing of a sequence is held back
    pub fn idle(&self) -> bool {
        self.state() == State::Ground
    }

    fn state(&self) -> State {
        self.state.unwrap_or(State::Ground)
    }

    // filters a chunk into `out` and returns the events found in it
    pub fn feed(&mut self, bytes: &[u8], out: &mut Vec<u8>) -> Vec<Event> {
        let mut events = Vec::new();
        for &byte in bytes {
            match self.state() {
                State::Ground => {
                    if byte == 0x1b {
                        self.held.clear();
                        self.held.push(byte);
                        self.state = Some(State::Escape);
                    } else {
                        out.push(byte);
                    }
                }
                State::Escape => match byte {
                    b']' => {
                        self.held.push(byte);
                        self.state = Some(State::Osc);
                    }
                    0x1b => {
                        out.push(0x1b);
                        self.held.clear();
                        self.held.push(byte);
                    }
                    _ => {
                        out.extend_from_slice(&self.held);
                        out.push(byte);
                        self.state = Some(State::Ground);
                    }
                },
                State::Osc => match byte {
                    0x07 => self.finish(&[byte], out, &mut events),
                    0x1b => {
                        self.held.push(byte);
                        self.state = Some(State::OscEscape);
                    }
                    _ => {
                        self.held.push(byte);
                        let payload = &self.held[2..];
                        let ours = b"7;".starts_with(&payload[..payload.len().min(2)])
                            || b"133;".starts_with(&payload[..payload.len().min(4)])
                            || payload.starts_with(b"7;")
                            || payload.starts_with(b"133;");
                        if !ours || payload.len() > MAX_PAYLOAD {
                            self.give_up(out);
                        }
                    }
                },
                State::OscEscape => {
                    if byte == b'\\' {
                        self.held.pop();
                        self.finish(&[0x1b, byte], out, &mut events);
                    } else {
                        // the escape cancels the sequence, what follows is read afresh
                        self.held.pop();
                        out.extend_from_slice(&self.held);
                        self.held.clear();
                        self.held.push(0x1b);
                        self.state = Some(State::Escape);
                        events.extend(self.feed(&[byte], out));
                    }
                }
                State::Pass => {
                    out.push(byte);
                    match byte {
                        0x07 => self.state = Some(State::Ground),
                        0x1b => self.state = Some(State::PassEscape),
                        _ => {}
                    }
                }
                State::PassEscape => {
                    out.push(byte);
                    self.state = Some(if byte == b'\\' {
                        State::Ground
                    } else {
                        State::Pass
                    });
                }
            }
        }
        events
    }

    // not a sequence of ours: the held bytes go through and the rest passes
    fn give_up(&mut self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.held);
        self.held.clear();
        self.state = Some(State::Pass);
    }

    fn finish(&mut self, terminator: &[u8], out: &mut Vec<u8>, events: &mut Vec<Event>) {
        self.state = Some(State::Ground);
        let payload = self.held[2..].to_vec();
        if let Some(path) = payload.strip_prefix(b"7;").and_then(parse_uri) {
            out.extend_from_slice(&self.held);
            out.extend_from_slice(terminator);
            events.push(Event::Cwd(path));
        } else if let Some(args) = payload.strip_prefix(b"133;") {
            self.mark(args, out, events);
        } else {
            out.extend_from_slice(&self.held);
            out.extend_from_slice(terminator);
        }
        self.held.clear();
    }

    fn mark(&mut self, args: &[u8], out: &mut Vec<u8>, events: &mut Vec<Event>) {
        let kind = match args.first() {
            Some(b'A') => {
                let id = self.next_id;
                self.next_id = self.next_id.wrapping_add(1);
                self.current = Some(id);
                self.ran = false;
                self.ended = false;
                Some((MarkKind::Prompt, id))
            }
            Some(b'B') => self.current.map(|id| (MarkKind::Input, id)),
            Some(b'C') => match self.current {
                Some(id) if !self.ran => {
                    self.ran = true;
                    Some((MarkKind::Command, id))
                }
                _ => None,
            },
            Some(b'D') => {
                if let Some(id) = self.current.filter(|_| self.ran && !self.ended) {
                    self.ended = true;
                    let exit = std::str::from_utf8(&args[1..])
                        .ok()
                        .and_then(|t| t.trim_start_matches(';').split(';').next()?.parse().ok());
                    events.push(Event::End { id, exit });
                }
                None
            }
            _ => None,
        };
        if let Some((kind, id)) = kind {
            let bytes = encode_link(kind, id).unwrap_or_else(|| END_LINK.to_string());
            out.extend_from_slice(bytes.as_bytes());
            events.push(Event::Mark(kind, id));
        }
    }
}

// `file://host/path%20x` into a path, the host is ignored
fn parse_uri(uri: &[u8]) -> Option<PathBuf> {
    let rest = uri.strip_prefix(b"file://")?;
    let start = rest.iter().position(|&b| b == b'/')?;
    let decoded = percent_decode(&rest[start..]);
    Some(PathBuf::from(
        String::from_utf8_lossy(&decoded).into_owned(),
    ))
}

fn percent_decode(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(hi * 16 + lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn hex(byte: u8) -> Option<u8> {
    (byte as char).to_digit(16).map(|d| d as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(chunks: &[&[u8]]) -> (String, Vec<Event>) {
        let mut filter = OscFilter::default();
        let mut out = Vec::new();
        let mut events = Vec::new();
        for chunk in chunks {
            events.extend(filter.feed(chunk, &mut out));
        }
        (String::from_utf8(out).unwrap(), events)
    }

    fn cwds(chunks: &[&[u8]]) -> Vec<PathBuf> {
        run(chunks)
            .1
            .into_iter()
            .filter_map(|e| match e {
                Event::Cwd(p) => Some(p),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn bel_and_st_terminators() {
        assert_eq!(
            cwds(&[b"\x1b]7;file://host/Users/me\x07"]),
            [PathBuf::from("/Users/me")]
        );
        assert_eq!(
            cwds(&[b"\x1b]7;file:///tmp/x\x1b\\"]),
            [PathBuf::from("/tmp/x")]
        );
    }

    #[test]
    fn percent_escapes_and_unicode() {
        assert_eq!(
            cwds(&[b"\x1b]7;file://h/a%20b/%C3%A8\x07"]),
            [PathBuf::from("/a b/\u{e8}")]
        );
    }

    #[test]
    fn split_across_chunks_and_surrounding_text() {
        let found = cwds(&[
            b"prompt \x1b]7;fi",
            b"le://h/one",
            b"\x07more\x1b]7;file://h/two\x07",
        ]);
        assert_eq!(found, [PathBuf::from("/one"), PathBuf::from("/two")]);
    }

    #[test]
    fn other_sequences_pass_through_untouched() {
        for input in [
            &b"\x1b]0;title\x07\x1b[31mred\x1b[0m"[..],
            b"\x1b]7;http://h/x\x07",
            b"\x1b]7;file://host\x07",
            b"\x1b]1337;x\x1b\\tail",
            b"plain \x1b[1;2H text",
        ] {
            let (out, events) = run(&[input]);
            assert_eq!(out.as_bytes(), input);
            assert!(events.iter().all(|e| !matches!(e, Event::Mark(..))));
        }
        assert!(cwds(&[b"\x1b]7;http://h/x\x07"]).is_empty());
    }

    #[test]
    fn osc7_is_still_forwarded_to_the_parser() {
        let (out, _) = run(&[b"a\x1b]7;file://h/x\x07b"]);
        assert_eq!(out, "a\x1b]7;file://h/x\x07b");
    }

    #[test]
    fn broken_escape_recovers() {
        let found = cwds(&[b"\x1b]7;file://h/a\x1bX\x1b]7;file://h/b\x07"]);
        assert_eq!(found, [PathBuf::from("/b")]);
    }

    #[test]
    fn truncated_percent_is_kept() {
        assert_eq!(percent_decode(b"/a%2"), b"/a%2");
        assert_eq!(percent_decode(b"/a%zz"), b"/a%zz");
    }

    #[test]
    fn marks_become_hyperlinks() {
        let (out, events) =
            run(&[b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07out\r\n\x1b]133;D;3\x07"]);
        assert_eq!(
            events,
            [
                Event::Mark(MarkKind::Prompt, 0),
                Event::Mark(MarkKind::Input, 0),
                Event::Mark(MarkKind::Command, 0),
                Event::End {
                    id: 0,
                    exit: Some(3)
                },
            ]
        );
        assert_eq!(
            out,
            "\x1b]8;;neutronium-mark:A:0\x1b\\$ \x1b]8;;neutronium-mark:B:0\x1b\\ls\r\n\x1b]8;;\x1b\\out\r\n"
        );
    }

    #[test]
    fn marks_split_across_chunks() {
        let (out, events) = run(&[b"x\x1b]13", b"3;", b"A\x1b", b"\\y"]);
        assert_eq!(events, [Event::Mark(MarkKind::Prompt, 0)]);
        assert_eq!(out, "x\x1b]8;;neutronium-mark:A:0\x1b\\y");
    }

    #[test]
    fn stray_marks_are_dropped() {
        // no prompt yet, a repeated command mark, an end without a command
        let (out, events) = run(&[
            b"\x1b]133;B\x07\x1b]133;C\x07\x1b]133;D;0\x07\x1b]133;A\x07",
            b"\x1b]133;D;0\x07\x1b]133;C\x07\x1b]133;C\x07\x1b]133;D\x07\x1b]133;D;5\x07",
        ]);
        assert_eq!(
            events,
            [
                Event::Mark(MarkKind::Prompt, 0),
                Event::Mark(MarkKind::Command, 0),
                Event::End { id: 0, exit: None },
            ]
        );
        assert_eq!(out.matches("\x1b]8;;").count(), 2);
    }

    #[test]
    fn every_prompt_gets_a_new_id() {
        let (_, events) = run(&[b"\x1b]133;A\x07\x1b]133;A\x07"]);
        assert_eq!(
            events,
            [
                Event::Mark(MarkKind::Prompt, 0),
                Event::Mark(MarkKind::Prompt, 1)
            ]
        );
    }
}
