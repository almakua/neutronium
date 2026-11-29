use std::time::{Duration, Instant};

use crate::{change::Batch, selection::SelectionSet};

const GROUP_WINDOW: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    // plain typing, may group with neighbours
    Insert,
    Other,
}

#[derive(Clone, Debug)]
struct Transaction {
    batches: Vec<Batch>,
    before: SelectionSet,
    after: SelectionSet,
    kind: EditKind,
    time: Instant,
}

// what the buffer must apply to undo or redo one transaction
pub struct Replay {
    pub batches: Vec<Batch>,
    pub selections: SelectionSet,
}

pub struct History {
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    // undo depth of the saved state, None once it can't be reached anymore
    saved: Option<usize>,
    // set after undo, redo and save so the next edit starts a new group
    barrier: bool,
    // inside a held group every edit joins one transaction, true once it has started
    held: Option<bool>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            saved: Some(0),
            barrier: false,
            held: None,
        }
    }
}

impl History {
    pub fn is_dirty(&self) -> bool {
        self.saved != Some(self.undo.len())
    }

    pub fn mark_saved(&mut self) {
        self.saved = Some(self.undo.len());
        self.barrier = true;
    }

    // edits until `end_group` are one undo step, whatever their kind and timing
    pub fn begin_group(&mut self) {
        self.held = Some(false);
    }

    pub fn end_group(&mut self) {
        self.held = None;
        self.barrier = true;
    }

    pub fn push(
        &mut self,
        batch: Batch,
        before: SelectionSet,
        after: SelectionSet,
        kind: EditKind,
        now: Instant,
    ) {
        if !self.redo.is_empty() {
            self.redo.clear();
            if self.saved.is_some_and(|s| s > self.undo.len()) {
                self.saved = None;
            }
        }
        let at_saved = self.saved == Some(self.undo.len());
        if self.held == Some(true)
            && let Some(top) = self.undo.last_mut()
        {
            top.batches.push(batch);
            top.after = after;
            top.time = now;
            return;
        }
        if let Some(top) = self.undo.last_mut() {
            let mergeable = !self.barrier
                && kind == EditKind::Insert
                && top.kind == EditKind::Insert
                && now.saturating_duration_since(top.time) <= GROUP_WINDOW
                && before.same_ranges(&top.after)
                && !at_saved;
            if mergeable {
                top.batches.push(batch);
                top.after = after;
                top.time = now;
                return;
            }
        }
        self.barrier = false;
        if self.held.is_some() {
            self.held = Some(true);
        }
        self.undo.push(Transaction {
            batches: vec![batch],
            before,
            after,
            kind,
            time: now,
        });
    }

    pub fn undo(&mut self) -> Option<Replay> {
        let tx = self.undo.pop()?;
        self.barrier = true;
        if self.held.is_some() {
            self.held = Some(false);
        }
        let replay = Replay {
            batches: tx.batches.iter().rev().map(Batch::inverse).collect(),
            selections: tx.before.clone(),
        };
        self.redo.push(tx);
        Some(replay)
    }

    pub fn redo(&mut self) -> Option<Replay> {
        let tx = self.redo.pop()?;
        self.barrier = true;
        let replay = Replay {
            batches: tx.batches.clone(),
            selections: tx.after.clone(),
        };
        self.undo.push(tx);
        Some(replay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{change::Change, selection::Selection};

    fn batch(start: usize, old: &str, new: &str) -> Batch {
        Batch(vec![Change {
            start,
            old: old.into(),
            new: new.into(),
        }])
    }

    fn at(offset: usize) -> SelectionSet {
        SelectionSet::single(Selection::cursor(offset))
    }

    fn push(h: &mut History, offset: usize, kind: EditKind, t: Instant) {
        h.push(batch(offset, "", "a"), at(offset), at(offset + 1), kind, t);
    }

    #[test]
    fn typing_groups_within_window() {
        let mut h = History::default();
        let t = Instant::now();
        push(&mut h, 0, EditKind::Insert, t);
        push(&mut h, 1, EditKind::Insert, t + Duration::from_millis(100));
        push(&mut h, 2, EditKind::Insert, t + Duration::from_millis(200));
        let replay = h.undo().unwrap();
        assert_eq!(replay.batches.len(), 3);
        assert_eq!(replay.selections, at(0));
        assert!(h.undo().is_none());
    }

    #[test]
    fn pause_cursor_jump_and_other_edits_split_groups() {
        let mut h = History::default();
        let t = Instant::now();
        push(&mut h, 0, EditKind::Insert, t);
        // pause longer than the window
        push(&mut h, 1, EditKind::Insert, t + Duration::from_millis(900));
        // cursor jumped away
        push(&mut h, 9, EditKind::Insert, t + Duration::from_millis(950));
        // non insert edit
        push(&mut h, 10, EditKind::Other, t + Duration::from_millis(960));
        let mut n = 0;
        while h.undo().is_some() {
            n += 1;
        }
        assert_eq!(n, 4);
    }

    #[test]
    fn redo_and_clear_on_new_edit() {
        let mut h = History::default();
        let t = Instant::now();
        push(&mut h, 0, EditKind::Other, t);
        h.undo().unwrap();
        assert_eq!(h.redo().unwrap().selections, at(1));
        h.undo().unwrap();
        push(&mut h, 0, EditKind::Other, t);
        assert!(h.redo().is_none());
    }

    #[test]
    fn undo_is_a_grouping_barrier() {
        let mut h = History::default();
        let t = Instant::now();
        push(&mut h, 0, EditKind::Insert, t);
        push(&mut h, 1, EditKind::Insert, t + Duration::from_millis(10));
        push(&mut h, 5, EditKind::Insert, t + Duration::from_millis(900));
        h.undo().unwrap();
        // top is the first group and its cursor matches, but undo set a barrier
        push(&mut h, 2, EditKind::Insert, t + Duration::from_millis(910));
        assert_eq!(h.undo.len(), 2);
    }

    #[test]
    fn a_held_group_is_one_step_whatever_the_edits() {
        let mut h = History::default();
        let t = Instant::now();
        h.begin_group();
        push(&mut h, 0, EditKind::Other, t);
        push(&mut h, 9, EditKind::Other, t + Duration::from_secs(5));
        push(&mut h, 3, EditKind::Insert, t + Duration::from_secs(9));
        h.end_group();
        push(&mut h, 4, EditKind::Other, t + Duration::from_secs(10));
        let replay = h.undo().unwrap();
        assert_eq!(replay.batches.len(), 1);
        let replay = h.undo().unwrap();
        assert_eq!(replay.batches.len(), 3);
        assert_eq!(replay.selections, at(0));
        assert!(h.undo().is_none());
    }

    #[test]
    fn dirty_tracking() {
        let mut h = History::default();
        let t = Instant::now();
        assert!(!h.is_dirty());
        push(&mut h, 0, EditKind::Insert, t);
        assert!(h.is_dirty());
        h.mark_saved();
        assert!(!h.is_dirty());
        // typing right after save must not merge into the saved group
        push(&mut h, 1, EditKind::Insert, t + Duration::from_millis(10));
        assert!(h.is_dirty());
        h.undo().unwrap();
        assert!(!h.is_dirty());
        h.redo().unwrap();
        assert!(h.is_dirty());
        h.undo().unwrap();
        h.undo().unwrap();
        push(&mut h, 0, EditKind::Other, t);
        h.undo().unwrap();
        // saved state is gone once its branch was discarded
        assert!(h.is_dirty());
    }
}
