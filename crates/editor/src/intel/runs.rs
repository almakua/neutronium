use std::ops::Range;

use gpui::HighlightStyle;

// byte offset in the displayed text of every char of a segment, plus the end
// (tabs are shown as four spaces)
pub(crate) fn byte_offsets(chars: &[char]) -> Vec<usize> {
    let mut out = Vec::with_capacity(chars.len() + 1);
    let mut at = 0;
    for &c in chars {
        out.push(at);
        at += if c == '\t' { 4 } else { c.len_utf8() };
    }
    out.push(at);
    out
}

// a hint shown before the char at `col` (char index in the line)
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LineHint {
    pub col: usize,
    pub text: String,
}

// columns the hints of a line take before the char at `col`
pub(crate) fn hint_cols_before(hints: &[LineHint], col: usize) -> usize {
    hints
        .iter()
        .filter(|h| h.col < col)
        .map(|h| h.text.chars().count())
        .sum()
}

// puts the hint texts into the displayed text and shifts the runs around them,
// `offsets` maps segment chars to bytes of `content`, `first` is the first char of the segment
pub(crate) fn insert_hints(
    content: &mut String,
    runs: &mut Vec<(Range<usize>, HighlightStyle)>,
    hints: &[LineHint],
    offsets: &[usize],
    first: usize,
    style: HighlightStyle,
) {
    for hint in hints.iter().rev() {
        let Some(index) = hint.col.checked_sub(first) else {
            continue;
        };
        let Some(&at) = offsets.get(index) else {
            continue;
        };
        let len = hint.text.len();
        content.insert_str(at, &hint.text);
        let mut shifted = Vec::with_capacity(runs.len() + 2);
        for (range, s) in runs.drain(..) {
            if range.start >= at {
                shifted.push((range.start + len..range.end + len, s));
            } else if range.end > at {
                shifted.push((range.start..at, s));
                shifted.push((at + len..range.end + len, s));
            } else {
                shifted.push((range, s));
            }
        }
        shifted.push((at..at + len, style));
        shifted.sort_by_key(|(r, _)| r.start);
        *runs = shifted;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(n: u32) -> HighlightStyle {
        HighlightStyle {
            color: Some(gpui::rgb(n).into()),
            ..Default::default()
        }
    }

    #[test]
    fn offsets_expand_tabs_and_multibyte() {
        let chars: Vec<char> = "\té".chars().collect();
        assert_eq!(byte_offsets(&chars), [0, 4, 6]);
    }

    #[test]
    fn hint_splits_the_run_around_it() {
        let chars: Vec<char> = "let x = 1".chars().collect();
        let offsets = byte_offsets(&chars);
        let mut content = "let x = 1".to_string();
        let mut runs = vec![(0..9, style(1))];
        let hints = [LineHint {
            col: 5,
            text: ": i32".into(),
        }];
        insert_hints(&mut content, &mut runs, &hints, &offsets, 0, style(2));
        assert_eq!(content, "let x: i32 = 1");
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].0, 0..5);
        assert_eq!(runs[1].0, 5..10);
        assert_eq!(runs[2].0, 10..14);
    }

    #[test]
    fn several_hints_and_a_segment_offset() {
        // segment starts at char 2 of the line
        let chars: Vec<char> = "bcd".chars().collect();
        let offsets = byte_offsets(&chars);
        let mut content = "bcd".to_string();
        let mut runs = Vec::new();
        let hints = [
            LineHint {
                col: 0,
                text: "x".into(),
            },
            LineHint {
                col: 3,
                text: "<".into(),
            },
            LineHint {
                col: 4,
                text: "end".into(),
            },
            LineHint {
                col: 9,
                text: "gone".into(),
            },
        ];
        insert_hints(&mut content, &mut runs, &hints, &offsets, 2, style(2));
        assert_eq!(content, "b<cendd");
    }

    #[test]
    fn width_counts_hints_before_the_column() {
        let hints = [
            LineHint {
                col: 2,
                text: "ab".into(),
            },
            LineHint {
                col: 5,
                text: "c".into(),
            },
        ];
        assert_eq!(hint_cols_before(&hints, 2), 0);
        assert_eq!(hint_cols_before(&hints, 3), 2);
        assert_eq!(hint_cols_before(&hints, 9), 3);
    }
}
