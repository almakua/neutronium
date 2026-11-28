use std::ops::Range;

use crate::Text;

// one replacement in pre edit char coordinates
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub start: usize,
    pub old: String,
    pub new: String,
}

// replacements applied together, sorted and non overlapping
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Batch(pub Vec<Change>);

// position bookkeeping of a change, enough to move offsets
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangeSpan {
    pub start: usize,
    pub old_len: usize,
    pub new_len: usize,
}

// lines [line, line + removed) of the old text became `added` lines
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineEdit {
    pub line: usize,
    pub removed: usize,
    pub added: usize,
}

impl Batch {
    pub fn spans(&self) -> Vec<ChangeSpan> {
        self.0
            .iter()
            .map(|c| ChangeSpan {
                start: c.start,
                old_len: c.old.chars().count(),
                new_len: c.new.chars().count(),
            })
            .collect()
    }

    // the batch that undoes this one, in the coordinates after applying it
    pub fn inverse(&self) -> Batch {
        let mut delta = 0isize;
        let mut out = Vec::with_capacity(self.0.len());
        for c in &self.0 {
            let start = (c.start as isize + delta) as usize;
            delta += c.new.chars().count() as isize - c.old.chars().count() as isize;
            out.push(Change {
                start,
                old: c.new.clone(),
                new: c.old.clone(),
            });
        }
        Batch(out)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bias {
    // an offset sitting at an insertion stays before it
    Before,
    After,
}

pub fn transform_offset(offset: usize, spans: &[ChangeSpan], bias: Bias) -> usize {
    let mut delta = 0isize;
    for span in spans {
        let end = span.start + span.old_len;
        let shifted = |o: usize| (o as isize + delta) as usize;
        if offset < span.start {
            break;
        }
        if offset == span.start && span.old_len == 0 {
            return match bias {
                Bias::Before => shifted(offset),
                Bias::After => shifted(offset) + span.new_len,
            };
        }
        if offset >= end {
            delta += span.new_len as isize - span.old_len as isize;
            continue;
        }
        // inside a replaced range
        return if offset == span.start {
            shifted(offset)
        } else {
            shifted(span.start) + span.new_len
        };
    }
    (offset as isize + delta) as usize
}

// line level effect of sorted changes, computed against the text before they apply
pub fn line_edits(text: &Text, changes: &[(Range<usize>, &str)]) -> Vec<LineEdit> {
    let mut out: Vec<(usize, usize, isize)> = Vec::new();
    for (range, new) in changes {
        let first = text.point(range.start).0;
        let last = text.point(range.end).0;
        let delta = new.matches('\n').count() as isize - (last - first) as isize;
        match out.last_mut() {
            Some((_, end, total)) if first <= *end => {
                *end = (*end).max(last);
                *total += delta;
            }
            _ => out.push((first, last, delta)),
        }
    }
    out.into_iter()
        .map(|(first, last, delta)| {
            let removed = last - first + 1;
            LineEdit {
                line: first,
                removed,
                added: (removed as isize + delta) as usize,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: usize, old_len: usize, new_len: usize) -> ChangeSpan {
        ChangeSpan {
            start,
            old_len,
            new_len,
        }
    }

    #[test]
    fn offsets_shift_after_changes() {
        let spans = [span(2, 0, 3), span(10, 4, 1)];
        assert_eq!(transform_offset(1, &spans, Bias::Before), 1);
        assert_eq!(transform_offset(5, &spans, Bias::Before), 8);
        assert_eq!(transform_offset(20, &spans, Bias::Before), 20);
    }

    #[test]
    fn insertion_bias() {
        let spans = [span(4, 0, 2)];
        assert_eq!(transform_offset(4, &spans, Bias::Before), 4);
        assert_eq!(transform_offset(4, &spans, Bias::After), 6);
    }

    #[test]
    fn offsets_inside_replaced_range_collapse() {
        let spans = [span(4, 4, 2)];
        assert_eq!(transform_offset(4, &spans, Bias::Before), 4);
        assert_eq!(transform_offset(6, &spans, Bias::Before), 6);
        assert_eq!(transform_offset(8, &spans, Bias::Before), 6);
    }

    #[test]
    fn inverse_uses_post_edit_coordinates() {
        let batch = Batch(vec![
            Change {
                start: 1,
                old: "a".into(),
                new: "xyz".into(),
            },
            Change {
                start: 5,
                old: "".into(),
                new: "q".into(),
            },
        ]);
        let inv = batch.inverse();
        assert_eq!(inv.0[0].start, 1);
        assert_eq!(inv.0[1].start, 7);
        assert_eq!(inv.0[1].old, "q");
        assert_eq!(inv.inverse(), batch);
    }

    #[test]
    fn line_edits_merge_same_line() {
        let text = Text::with_text("abc\ndef\nghi");
        let edits = line_edits(&text, &[(1..1, "x"), (2..2, "\n\n"), (9..10, "")]);
        assert_eq!(
            edits,
            vec![
                LineEdit {
                    line: 0,
                    removed: 1,
                    added: 3
                },
                LineEdit {
                    line: 2,
                    removed: 1,
                    added: 1
                }
            ]
        );
    }
}
