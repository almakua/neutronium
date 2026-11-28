use std::ops::Range;

use crate::change::{Bias, ChangeSpan, transform_offset};

#[derive(Clone, Copy, Debug)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
    // column kept while moving vertically, in display columns
    pub goal: Option<usize>,
}

// equality ignores the goal column
impl PartialEq for Selection {
    fn eq(&self, other: &Self) -> bool {
        self.anchor == other.anchor && self.head == other.head
    }
}

impl Eq for Selection {}

impl Selection {
    pub fn new(anchor: usize, head: usize) -> Self {
        Self {
            anchor,
            head,
            goal: None,
        }
    }

    pub fn cursor(offset: usize) -> Self {
        Self::new(offset, offset)
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn range(&self) -> Range<usize> {
        self.start()..self.end()
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn reversed(&self) -> bool {
        self.head < self.anchor
    }
}

// sorted, non overlapping selections plus the index of the primary one
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionSet {
    items: Vec<Selection>,
    primary: usize,
}

impl Default for SelectionSet {
    fn default() -> Self {
        Self::single(Selection::cursor(0))
    }
}

impl SelectionSet {
    pub fn single(selection: Selection) -> Self {
        Self {
            items: vec![selection],
            primary: 0,
        }
    }

    pub fn from_vec(items: Vec<Selection>, primary: usize) -> Self {
        let mut set = Self { items, primary };
        set.normalize();
        set
    }

    pub fn items(&self) -> &[Selection] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn primary(&self) -> Selection {
        self.items[self.primary]
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    // same ranges, goal columns ignored
    pub fn same_ranges(&self, other: &Self) -> bool {
        self.items == other.items
    }

    // adds a selection and makes it the primary one
    pub fn add(&mut self, selection: Selection) {
        self.items.push(selection);
        self.primary = self.items.len() - 1;
        self.normalize();
    }

    pub fn collapse_to_primary(&mut self) {
        self.items = vec![self.primary()];
        self.primary = 0;
    }

    pub fn map(&self, mut f: impl FnMut(&Selection) -> Selection) -> Self {
        Self::from_vec(self.items.iter().map(&mut f).collect(), self.primary)
    }

    pub fn transform(&self, spans: &[ChangeSpan], bias: Bias) -> Self {
        self.map(|s| Selection {
            anchor: transform_offset(s.anchor, spans, bias),
            head: transform_offset(s.head, spans, bias),
            goal: s.goal,
        })
    }

    pub fn clamp(&self, len: usize) -> Self {
        self.map(|s| Selection {
            anchor: s.anchor.min(len),
            head: s.head.min(len),
            goal: s.goal,
        })
    }

    fn normalize(&mut self) {
        let mut order: Vec<usize> = (0..self.items.len()).collect();
        order.sort_by_key(|&i| (self.items[i].start(), self.items[i].end()));
        let mut merged: Vec<Selection> = Vec::with_capacity(order.len());
        let mut primary = 0;
        // the dominant selection of a merged group decides its direction
        let mut group_has_primary = false;
        for i in order {
            let item = self.items[i];
            let is_primary = i == self.primary;
            if let Some(last) = merged.last_mut() {
                let touching = item.start() == last.end() && (item.is_empty() || last.is_empty());
                if item.start() < last.end() || touching {
                    let (start, end) = (last.start(), last.end().max(item.end()));
                    let source = if is_primary || !group_has_primary {
                        item
                    } else {
                        *last
                    };
                    let source = if source.reversed() {
                        Selection {
                            anchor: end,
                            head: start,
                            goal: source.goal,
                        }
                    } else {
                        Selection {
                            anchor: start,
                            head: end,
                            goal: source.goal,
                        }
                    };
                    *last = source;
                    if is_primary {
                        group_has_primary = true;
                        primary = merged.len() - 1;
                    }
                    continue;
                }
            }
            merged.push(item);
            group_has_primary = is_primary;
            if is_primary {
                primary = merged.len() - 1;
            }
        }
        self.items = merged;
        self.primary = primary;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(ranges: &[(usize, usize)], primary: usize) -> SelectionSet {
        SelectionSet::from_vec(
            ranges.iter().map(|&(a, h)| Selection::new(a, h)).collect(),
            primary,
        )
    }

    #[test]
    fn sorts_selections() {
        let s = set(&[(10, 12), (0, 2)], 0);
        assert_eq!(s.items()[0].start(), 0);
        // primary follows its selection through the sort
        assert_eq!(s.primary().start(), 10);
    }

    #[test]
    fn merges_overlapping() {
        let s = set(&[(0, 5), (3, 8), (20, 22)], 2);
        assert_eq!(s.len(), 2);
        assert_eq!(s.items()[0].range(), 0..8);
        assert_eq!(s.primary().range(), 20..22);
    }

    #[test]
    fn merges_equal_cursors_and_touching_cursor() {
        assert_eq!(set(&[(4, 4), (4, 4)], 0).len(), 1);
        assert_eq!(set(&[(0, 4), (4, 4)], 0).len(), 1);
        // touching non empty ranges stay apart
        assert_eq!(set(&[(0, 4), (4, 6)], 0).len(), 2);
    }

    #[test]
    fn merge_keeps_primary_direction() {
        let s = set(&[(0, 5), (8, 3)], 1);
        assert_eq!(s.len(), 1);
        assert_eq!(s.primary().anchor, 8);
        assert_eq!(s.primary().head, 0);
    }

    #[test]
    fn add_makes_primary() {
        let mut s = set(&[(5, 5)], 0);
        s.add(Selection::cursor(1));
        assert_eq!(s.primary().head, 1);
        s.collapse_to_primary();
        assert_eq!(s.len(), 1);
        assert_eq!(s.primary().head, 1);
    }

    #[test]
    fn transform_moves_all() {
        let s = set(&[(2, 2), (6, 8)], 0);
        let spans = [ChangeSpan {
            start: 2,
            old_len: 0,
            new_len: 3,
        }];
        let t = s.transform(&spans, Bias::After);
        assert_eq!(t.items()[0].head, 5);
        assert_eq!(t.items()[1].range(), 9..11);
    }
}
