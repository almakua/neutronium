use std::{
    fs::File,
    io::{self, BufReader, BufWriter},
    ops::Range,
    path::Path,
};

use ropey::Rope;

// rope backed text storage, all offsets are char indices
#[derive(Default, Clone)]
pub struct Text {
    rope: Rope,
}

impl Text {
    pub fn with_text(text: &str) -> Self {
        Self {
            rope: Rope::from_str(text),
        }
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let rope = Rope::from_reader(BufReader::new(File::open(path)?))?;
        Ok(Self { rope })
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        self.rope.write_to(BufWriter::new(File::create(path)?))
    }

    pub fn len(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_chars() == 0
    }

    // a buffer always has at least one line, the last one may be empty
    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    // line content without its terminator
    pub fn line(&self, ix: usize) -> String {
        self.line_chars(ix).collect()
    }

    pub fn line_len(&self, ix: usize) -> usize {
        let line = self.rope.line(ix);
        let mut n = line.len_chars();
        if n > 0 && line.char(n - 1) == '\n' {
            n -= 1;
            if n > 0 && line.char(n - 1) == '\r' {
                n -= 1;
            }
        } else if n > 0 && line.char(n - 1) == '\r' {
            n -= 1;
        }
        n
    }

    pub fn line_chars(&self, ix: usize) -> impl Iterator<Item = char> + '_ {
        self.rope.line(ix).chars().take(self.line_len(ix))
    }

    pub fn char_at(&self, offset: usize) -> Option<char> {
        self.rope.get_char(offset)
    }

    pub fn chars_in(&self, range: Range<usize>) -> impl Iterator<Item = char> + '_ {
        self.rope.slice(range).chars()
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn char_to_byte(&self, offset: usize) -> usize {
        self.rope.char_to_byte(offset)
    }

    pub fn byte_to_char(&self, byte: usize) -> usize {
        self.rope.byte_to_char(byte)
    }

    // (row, byte column) as tree-sitter wants it
    pub fn ts_point(&self, offset: usize) -> (usize, usize) {
        let line = self.rope.char_to_line(offset);
        let start = self.rope.line_to_byte(line);
        (line, self.rope.char_to_byte(offset) - start)
    }

    pub fn line_start(&self, ix: usize) -> usize {
        self.rope.line_to_char(ix)
    }

    pub fn line_end(&self, ix: usize) -> usize {
        self.line_start(ix) + self.line_len(ix)
    }

    // (line, column), both 0 based
    pub fn point(&self, offset: usize) -> (usize, usize) {
        let line = self.rope.char_to_line(offset);
        (line, offset - self.line_start(line))
    }

    pub fn offset(&self, line: usize, col: usize) -> usize {
        let line = line.min(self.line_count() - 1);
        self.line_start(line) + col.min(self.line_len(line))
    }

    pub fn replace(&mut self, range: Range<usize>, text: &str) {
        self.rope.remove(range.clone());
        self.rope.insert(range.start, text);
    }

    pub fn text_for_range(&self, range: Range<usize>) -> String {
        self.rope.slice(range).to_string()
    }

    pub fn offset_to_utf16(&self, offset: usize) -> usize {
        self.rope.char_to_utf16_cu(offset)
    }

    pub fn offset_from_utf16(&self, offset: usize) -> usize {
        self.rope.utf16_cu_to_char(offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_strip_terminators() {
        let text = Text::with_text("ab\r\ncd\n");
        assert_eq!(text.line_count(), 3);
        assert_eq!(text.line(0), "ab");
        assert_eq!(text.line(1), "cd");
        assert_eq!(text.line(2), "");
    }

    #[test]
    fn point_and_offset_roundtrip() {
        let text = Text::with_text("héllo\nwörld");
        assert_eq!(text.point(8), (1, 2));
        assert_eq!(text.offset(1, 2), 8);
        assert_eq!(text.offset(0, 99), 5);
    }

    #[test]
    fn replace_inserts_and_removes() {
        let mut text = Text::with_text("hello");
        text.replace(1..4, "ipp");
        assert_eq!(text.text_for_range(0..text.len()), "hippo");
    }

    #[test]
    fn utf16_offsets_count_surrogates() {
        let text = Text::with_text("a😀b");
        assert_eq!(text.offset_to_utf16(2), 3);
        assert_eq!(text.offset_from_utf16(3), 2);
    }
}
