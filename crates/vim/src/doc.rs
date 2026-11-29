use std::ops::Range;

use ropey::Rope;

// read only view of the text with the line helpers every motion needs
#[derive(Clone)]
pub struct Doc {
    pub rope: Rope,
}

impl Doc {
    pub fn new(rope: Rope) -> Self {
        Self { rope }
    }

    pub fn of(text: &str) -> Self {
        Self::new(Rope::from_str(text))
    }

    pub fn len(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_char(line.min(self.line_count()))
    }

    pub fn line_len(&self, line: usize) -> usize {
        let l = self.rope.line(line);
        let mut n = l.len_chars();
        if n > 0 && l.char(n - 1) == '\n' {
            n -= 1;
            if n > 0 && l.char(n - 1) == '\r' {
                n -= 1;
            }
        } else if n > 0 && l.char(n - 1) == '\r' {
            n -= 1;
        }
        n
    }

    pub fn line_end(&self, line: usize) -> usize {
        self.line_start(line) + self.line_len(line)
    }

    pub fn line_of(&self, offset: usize) -> usize {
        self.rope.char_to_line(offset.min(self.len()))
    }

    pub fn col_of(&self, offset: usize) -> usize {
        let offset = offset.min(self.len());
        offset - self.line_start(self.line_of(offset))
    }

    pub fn char_at(&self, offset: usize) -> Option<char> {
        self.rope.get_char(offset)
    }

    // last line a vim cursor can sit on, the empty line after a final newline does not count
    pub fn last_line(&self) -> usize {
        let n = self.line_count();
        if n > 1 && self.line_start(n - 1) == self.len() {
            n - 2
        } else {
            n - 1
        }
    }

    pub fn ends_with_newline(&self) -> bool {
        !self.is_empty() && self.char_at(self.len() - 1) == Some('\n')
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        let end = range.end.min(self.len());
        let start = range.start.min(end);
        self.rope.slice(start..end).to_string()
    }

    pub fn line_text(&self, line: usize) -> String {
        let start = self.line_start(line);
        self.slice(start..start + self.line_len(line))
    }

    pub fn line_chars(&self, line: usize) -> impl Iterator<Item = char> + '_ {
        self.rope.line(line).chars().take(self.line_len(line))
    }

    pub fn first_non_blank(&self, line: usize) -> usize {
        let start = self.line_start(line);
        let blanks = self
            .line_chars(line)
            .take_while(|c| *c == ' ' || *c == '\t')
            .count();
        let len = self.line_len(line);
        if blanks == len && len > 0 {
            start + len - 1
        } else {
            start + blanks
        }
    }

    pub fn indent_of(&self, line: usize) -> String {
        self.line_chars(line)
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect()
    }

    // lines intersecting the offsets, as the first line and the last line
    pub fn lines_of(&self, a: usize, b: usize) -> (usize, usize) {
        let (a, b) = (a.min(b), a.max(b));
        (self.line_of(a), self.line_of(b))
    }

    // start of the line after `line`, the end of the text for the last one
    pub fn next_line_start(&self, line: usize) -> usize {
        if line + 1 < self.line_count() {
            self.line_start(line + 1)
        } else {
            self.len()
        }
    }

    // offset valid for a normal mode cursor
    pub fn clamp_cursor(&self, offset: usize) -> usize {
        // the empty line after a final newline is a place for the cursor when it is already there
        if offset >= self.len() && self.ends_with_newline() {
            return self.len();
        }
        let line = self.line_of(offset.min(self.len())).min(self.last_line());
        let start = self.line_start(line);
        let len = self.line_len(line);
        let max = if len == 0 { start } else { start + len - 1 };
        let at = if self.line_of(offset.min(self.len())) > self.last_line() {
            start
        } else {
            offset
        };
        at.clamp(start, max)
    }

    pub fn at(&self, line: usize, col: usize) -> usize {
        let line = line.min(self.line_count() - 1);
        self.line_start(line) + col.min(self.line_len(line))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Blank,
    Punct,
    Word,
}

pub fn class(c: char, big: bool) -> Class {
    if c.is_whitespace() {
        Class::Blank
    } else if big || c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_line_skips_the_phantom_line() {
        assert_eq!(Doc::of("a\nb").last_line(), 1);
        assert_eq!(Doc::of("a\nb\n").last_line(), 1);
        assert_eq!(Doc::of("a\n\n").last_line(), 1);
        assert_eq!(Doc::of("").last_line(), 0);
    }

    #[test]
    fn cursor_clamps_to_last_char() {
        let d = Doc::of("abc\n\nxy\n");
        assert_eq!(d.clamp_cursor(3), 2);
        assert_eq!(d.clamp_cursor(4), 4);
        assert_eq!(d.clamp_cursor(8), 8);
    }
}
