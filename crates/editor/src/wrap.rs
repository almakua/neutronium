use crate::{Text, change::LineEdit};

pub const TAB_WIDTH: usize = 4;

pub fn char_width(c: char) -> usize {
    if c == '\t' { TAB_WIDTH } else { 1 }
}

pub fn display_width(chars: impl Iterator<Item = char>) -> usize {
    chars.map(char_width).sum()
}

// char indices where a new visual row starts (the first row is implicit)
pub fn wrap_breaks(chars: &[char], cols: usize) -> Vec<usize> {
    let cols = cols.max(1);
    let mut breaks = Vec::new();
    let mut seg_start = 0;
    let mut width = 0;
    // earliest place after a blank where a row may start
    let mut last_blank: Option<usize> = None;
    for (i, &c) in chars.iter().enumerate() {
        let w = char_width(c);
        // blanks may hang past the edge instead of wrapping
        if width + w > cols && i > seg_start && !c.is_whitespace() {
            let at = match last_blank {
                Some(b) if b > seg_start => b,
                _ => i,
            };
            breaks.push(at);
            seg_start = at;
            last_blank = None;
            width = display_width(chars[at..i].iter().copied());
        }
        width += w;
        if c == ' ' || c == '\t' {
            last_blank = Some(i + 1);
        }
    }
    breaks
}

// visual rows of the buffer: one per line, or several per line when soft wrap is on
#[derive(Default)]
pub struct WrapMap {
    cols: Option<usize>,
    // rows of every line and the first row of every line plus a final total
    counts: Vec<u32>,
    starts: Vec<u32>,
}

impl WrapMap {
    pub fn cols(&self) -> Option<usize> {
        self.cols
    }

    // returns true when the layout changed
    pub fn set_cols(&mut self, cols: Option<usize>, text: &Text) -> bool {
        if self.cols == cols && (cols.is_none() || self.counts.len() == text.line_count()) {
            return false;
        }
        self.cols = cols;
        self.rebuild(text);
        true
    }

    fn count_line(&self, text: &Text, line: usize) -> u32 {
        let Some(cols) = self.cols else { return 1 };
        let chars: Vec<char> = text.line_chars(line).collect();
        if display_width(chars.iter().copied()) <= cols {
            return 1;
        }
        wrap_breaks(&chars, cols).len() as u32 + 1
    }

    pub fn rebuild(&mut self, text: &Text) {
        self.counts.clear();
        if self.cols.is_some() {
            self.counts = (0..text.line_count())
                .map(|line| self.count_line(text, line))
                .collect();
        }
        self.reindex();
    }

    fn reindex(&mut self) {
        self.starts.clear();
        let mut total = 0;
        for &c in &self.counts {
            self.starts.push(total);
            total += c;
        }
        self.starts.push(total);
    }

    // line level edits come from the text before the change, `text` is after it
    pub fn apply(&mut self, edits: &[LineEdit], text: &Text) {
        if self.cols.is_none() {
            return;
        }
        let mut shift = 0isize;
        for edit in edits {
            let at = (edit.line as isize + shift) as usize;
            if at + edit.removed > self.counts.len() {
                return self.rebuild(text);
            }
            let fresh: Vec<u32> = (0..edit.added)
                .map(|i| self.count_line(text, at + i))
                .collect();
            self.counts.splice(at..at + edit.removed, fresh);
            shift += edit.added as isize - edit.removed as isize;
        }
        if self.counts.len() != text.line_count() {
            return self.rebuild(text);
        }
        self.reindex();
    }

    pub fn row_count(&self, text: &Text) -> usize {
        match self.cols {
            Some(_) => *self.starts.last().unwrap_or(&0) as usize,
            None => text.line_count(),
        }
    }

    pub fn first_row(&self, line: usize) -> usize {
        match self.cols {
            Some(_) => self.starts.get(line).copied().unwrap_or(0) as usize,
            None => line,
        }
    }

    // (line, row inside the line)
    pub fn row_to_line(&self, row: usize) -> (usize, usize) {
        match self.cols {
            Some(_) => {
                let n = self.counts.len();
                let line = self
                    .starts
                    .partition_point(|&s| s as usize <= row)
                    .saturating_sub(1)
                    .min(n.saturating_sub(1));
                (line, row - self.starts[line] as usize)
            }
            None => (row, 0),
        }
    }

    // char range of a visual row inside its line, `chars` being the line
    pub fn segment(&self, chars: &[char], sub: usize) -> std::ops::Range<usize> {
        let Some(cols) = self.cols else {
            return 0..chars.len();
        };
        let breaks = wrap_breaks(chars, cols);
        let start = if sub == 0 {
            0
        } else {
            breaks.get(sub - 1).copied().unwrap_or(chars.len())
        };
        let end = breaks.get(sub).copied().unwrap_or(chars.len());
        start..end
    }

    // visual row and display column inside the row of a char offset
    pub fn offset_to_row(&self, text: &Text, offset: usize) -> (usize, usize) {
        let (line, col) = text.point(offset);
        let chars: Vec<char> = text.line_chars(line).collect();
        let Some(cols) = self.cols else {
            return (line, display_width(chars.iter().take(col).copied()));
        };
        let breaks = wrap_breaks(&chars, cols);
        let sub = breaks.iter().take_while(|&&b| b <= col).count();
        let start = if sub == 0 { 0 } else { breaks[sub - 1] };
        let x = display_width(chars[start..col.min(chars.len())].iter().copied());
        (self.first_row(line) + sub, x)
    }

    // char offset closest to display column `x` of a visual row
    pub fn row_to_offset(&self, text: &Text, row: usize, x: usize) -> usize {
        let (line, sub) = self.row_to_line(row);
        let chars: Vec<char> = text.line_chars(line).collect();
        let seg = self.segment(&chars, sub);
        let last_row = seg.end == chars.len();
        let mut width = 0;
        let mut col = seg.start;
        for &c in &chars[seg.clone()] {
            let w = char_width(c);
            if width + w.div_ceil(2) > x {
                break;
            }
            width += w;
            col += 1;
        }
        // the break position itself belongs to the next row
        if !last_row && col >= seg.end {
            col = seg.end.saturating_sub(1).max(seg.start);
        }
        text.line_start(line) + col
    }

    // offset one or more visual rows away, keeping the goal column
    pub fn move_vertical(
        &self,
        text: &Text,
        offset: usize,
        goal: Option<usize>,
        delta: isize,
    ) -> (usize, usize) {
        let (row, x) = self.offset_to_row(text, offset);
        let goal = goal.unwrap_or(x);
        let target = row as isize + delta;
        let to = if target < 0 {
            0
        } else if target as usize >= self.row_count(text) {
            text.len()
        } else {
            self.row_to_offset(text, target as usize, goal)
        };
        (to, goal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    fn wrapped(text: &Text, cols: usize) -> WrapMap {
        let mut map = WrapMap::default();
        map.set_cols(Some(cols), text);
        map
    }

    #[test]
    fn breaks_prefer_blanks() {
        assert_eq!(wrap_breaks(&chars("aaa bbb ccc"), 6), vec![4, 8]);
        assert_eq!(wrap_breaks(&chars("abcdefghij"), 4), vec![4, 8]);
        assert!(wrap_breaks(&chars("short"), 10).is_empty());
    }

    #[test]
    fn tabs_count_as_four_columns() {
        assert_eq!(wrap_breaks(&chars("\t\tab"), 8), vec![2]);
    }

    #[test]
    fn row_mapping_with_wrap() {
        let text = Text::with_text("aaa bbb ccc\nxy");
        let map = wrapped(&text, 6);
        assert_eq!(map.row_count(&text), 4);
        assert_eq!(map.row_to_line(0), (0, 0));
        assert_eq!(map.row_to_line(2), (0, 2));
        assert_eq!(map.row_to_line(3), (1, 0));
        assert_eq!(map.first_row(1), 3);
        // offset 9 is col 9 of line 0, inside the third row
        assert_eq!(map.offset_to_row(&text, 9), (2, 1));
        assert_eq!(map.offset_to_row(&text, 4), (1, 0));
        assert_eq!(map.row_to_offset(&text, 2, 2), 10);
        assert_eq!(map.row_to_offset(&text, 3, 1), 13);
    }

    #[test]
    fn no_wrap_is_identity() {
        let text = Text::with_text("a\n\tb");
        let map = WrapMap::default();
        assert_eq!(map.row_count(&text), 2);
        assert_eq!(map.offset_to_row(&text, 3), (1, 4));
        assert_eq!(map.row_to_offset(&text, 1, 4), 3);
    }

    #[test]
    fn vertical_moves_by_visual_row_keep_goal() {
        let text = Text::with_text("aaa bbb ccc\nx");
        let map = wrapped(&text, 6);
        let (o, goal) = map.move_vertical(&text, 1, None, 1);
        assert_eq!((o, goal), (5, 1));
        let (o, _) = map.move_vertical(&text, o, Some(goal), 1);
        assert_eq!(o, 9);
        let (o, _) = map.move_vertical(&text, o, Some(1), 1);
        assert_eq!(o, 13);
        let (o, _) = map.move_vertical(&text, o, Some(1), 1);
        assert_eq!(o, text.len());
    }

    #[test]
    fn incremental_update_matches_rebuild() {
        let mut text = Text::with_text("aaa bbb ccc\nxy\nlast");
        let mut map = wrapped(&text, 6);
        let changes = [(1..1, "\n\n"), (13..14, "")];
        let edits = crate::change::line_edits(&text, &changes);
        for (range, new) in changes.iter().rev() {
            text.replace(range.clone(), new);
        }
        map.apply(&edits, &text);
        let fresh = wrapped(&text, 6);
        assert_eq!(map.counts, fresh.counts);
        assert_eq!(map.starts, fresh.starts);
    }
}
