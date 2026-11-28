use std::path::PathBuf;

const MAX_PAYLOAD: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    Osc,
    OscEscape,
}

// finds OSC 7 sequences in the raw pty stream, alacritty drops them
pub struct Osc7Scanner {
    state: State,
    payload: Vec<u8>,
}

impl Default for Osc7Scanner {
    fn default() -> Self {
        Self {
            state: State::Ground,
            payload: Vec::new(),
        }
    }
}

impl Osc7Scanner {
    // feeds a chunk, returns the working directories reported in it
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for &byte in bytes {
            match self.state {
                State::Ground => {
                    if byte == 0x1b {
                        self.state = State::Escape;
                    }
                }
                State::Escape => {
                    self.state = match byte {
                        b']' => {
                            self.payload.clear();
                            State::Osc
                        }
                        0x1b => State::Escape,
                        _ => State::Ground,
                    };
                }
                State::Osc => match byte {
                    0x07 => self.finish(&mut found),
                    0x1b => self.state = State::OscEscape,
                    _ => self.push(byte),
                },
                State::OscEscape => {
                    if byte == b'\\' {
                        self.finish(&mut found);
                    } else {
                        self.state = State::Ground;
                    }
                }
            }
        }
        found
    }

    fn push(&mut self, byte: u8) {
        self.payload.push(byte);
        // only `7;` payloads matter, give up on anything else early
        let prefix_ok = b"7;".starts_with(&self.payload[..self.payload.len().min(2)]);
        if !prefix_ok || self.payload.len() > MAX_PAYLOAD {
            self.state = State::Ground;
        }
    }

    fn finish(&mut self, found: &mut Vec<PathBuf>) {
        self.state = State::Ground;
        if let Some(path) = self.payload.strip_prefix(b"7;").and_then(parse_uri) {
            found.push(path);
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

    fn scan(chunks: &[&[u8]]) -> Vec<PathBuf> {
        let mut scanner = Osc7Scanner::default();
        chunks.iter().flat_map(|c| scanner.feed(c)).collect()
    }

    #[test]
    fn bel_and_st_terminators() {
        assert_eq!(
            scan(&[b"\x1b]7;file://host/Users/me\x07"]),
            [PathBuf::from("/Users/me")]
        );
        assert_eq!(
            scan(&[b"\x1b]7;file:///tmp/x\x1b\\"]),
            [PathBuf::from("/tmp/x")]
        );
    }

    #[test]
    fn percent_escapes_and_unicode() {
        assert_eq!(
            scan(&[b"\x1b]7;file://h/a%20b/%C3%A8\x07"]),
            [PathBuf::from("/a b/\u{e8}")]
        );
    }

    #[test]
    fn split_across_chunks_and_surrounding_text() {
        let found = scan(&[
            b"prompt \x1b]7;fi",
            b"le://h/one",
            b"\x07more\x1b]7;file://h/two\x07",
        ]);
        assert_eq!(found, [PathBuf::from("/one"), PathBuf::from("/two")]);
    }

    #[test]
    fn other_sequences_are_ignored() {
        assert!(scan(&[b"\x1b]0;title\x07\x1b[31mred\x1b[0m"]).is_empty());
        assert!(scan(&[b"\x1b]7;http://h/x\x07"]).is_empty());
        assert!(scan(&[b"\x1b]7;file://host\x07"]).is_empty());
    }

    #[test]
    fn broken_escape_recovers() {
        let found = scan(&[b"\x1b]7;file://h/a\x1bX\x1b]7;file://h/b\x07"]);
        assert_eq!(found, [PathBuf::from("/b")]);
    }

    #[test]
    fn truncated_percent_is_kept() {
        assert_eq!(percent_decode(b"/a%2"), b"/a%2");
        assert_eq!(percent_decode(b"/a%zz"), b"/a%zz");
    }
}
