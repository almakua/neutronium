use lsp_types::{Position, PositionEncodingKind};
use ropey::Rope;

// unit of `Position::character` agreed with the server
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    #[default]
    Utf16,
    Utf32,
}

impl Encoding {
    pub fn kind(self) -> PositionEncodingKind {
        match self {
            Encoding::Utf8 => PositionEncodingKind::UTF8,
            Encoding::Utf16 => PositionEncodingKind::UTF16,
            Encoding::Utf32 => PositionEncodingKind::UTF32,
        }
    }

    // what the server picked, utf-16 when it did not say
    pub fn from_kind(kind: Option<&PositionEncodingKind>) -> Self {
        match kind {
            Some(k) if *k == PositionEncodingKind::UTF8 => Encoding::Utf8,
            Some(k) if *k == PositionEncodingKind::UTF32 => Encoding::Utf32,
            _ => Encoding::Utf16,
        }
    }

    // what we offer, best first
    pub fn offered() -> Vec<PositionEncodingKind> {
        vec![
            PositionEncodingKind::UTF8,
            PositionEncodingKind::UTF16,
            PositionEncodingKind::UTF32,
        ]
    }
}

// chars of a line without its terminator
pub fn line_len(rope: &Rope, line: usize) -> usize {
    let slice = rope.line(line);
    let mut n = slice.len_chars();
    if n > 0 && slice.char(n - 1) == '\n' {
        n -= 1;
    }
    if n > 0 && slice.char(n - 1) == '\r' {
        n -= 1;
    }
    n
}

pub fn to_position(rope: &Rope, offset: usize, enc: Encoding) -> Position {
    let offset = offset.min(rope.len_chars());
    let line = rope.char_to_line(offset);
    let start = rope.line_to_char(line);
    let character = match enc {
        Encoding::Utf32 => offset - start,
        Encoding::Utf16 => rope.char_to_utf16_cu(offset) - rope.char_to_utf16_cu(start),
        Encoding::Utf8 => rope.char_to_byte(offset) - rope.char_to_byte(start),
    };
    Position::new(line as u32, character as u32)
}

// positions past the end of a line or of the document clamp to it
pub fn to_offset(rope: &Rope, pos: Position, enc: Encoding) -> usize {
    let lines = rope.len_lines();
    let line = pos.line as usize;
    if line >= lines {
        return rope.len_chars();
    }
    let start = rope.line_to_char(line);
    let max = start + line_len(rope, line);
    let col = pos.character as usize;
    let offset = match enc {
        Encoding::Utf32 => start + col,
        Encoding::Utf16 => {
            let base = rope.char_to_utf16_cu(start);
            let limit = rope.char_to_utf16_cu(max);
            rope.utf16_cu_to_char((base + col).min(limit))
        }
        Encoding::Utf8 => {
            let byte = (rope.line_to_byte(line) + col).min(rope.char_to_byte(max));
            rope.byte_to_char(byte)
        }
    };
    offset.min(max)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "héllo\r\na😀b\nlast";

    #[test]
    fn utf16_counts_surrogates() {
        let rope = Rope::from_str(TEXT);
        // the offset of `b` in line 1
        let b = rope.line_to_char(1) + 2;
        assert_eq!(to_position(&rope, b, Encoding::Utf16), Position::new(1, 3));
        assert_eq!(to_position(&rope, b, Encoding::Utf8), Position::new(1, 5));
        assert_eq!(to_position(&rope, b, Encoding::Utf32), Position::new(1, 2));
    }

    #[test]
    fn roundtrip_every_offset() {
        let rope = Rope::from_str(TEXT);
        for enc in [Encoding::Utf8, Encoding::Utf16, Encoding::Utf32] {
            for offset in 0..=rope.len_chars() {
                let line = rope.char_to_line(offset);
                let inside = offset <= rope.line_to_char(line) + line_len(&rope, line);
                if !inside {
                    continue;
                }
                let pos = to_position(&rope, offset, enc);
                assert_eq!(to_offset(&rope, pos, enc), offset, "{enc:?} {offset}");
            }
        }
    }

    #[test]
    fn clamps_past_line_and_document_end() {
        let rope = Rope::from_str(TEXT);
        // line 0 is 5 chars, the terminator is not addressable
        assert_eq!(to_offset(&rope, Position::new(0, 99), Encoding::Utf16), 5);
        assert_eq!(
            to_offset(&rope, Position::new(9, 0), Encoding::Utf16),
            rope.len_chars()
        );
    }

    #[test]
    fn negotiation_defaults_to_utf16() {
        assert_eq!(Encoding::from_kind(None), Encoding::Utf16);
        assert_eq!(
            Encoding::from_kind(Some(&PositionEncodingKind::UTF8)),
            Encoding::Utf8
        );
    }
}
