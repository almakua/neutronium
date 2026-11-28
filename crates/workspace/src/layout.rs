use std::collections::HashMap;

use crate::split_tree::{Axis, Direction, PaneId, Side, SplitTree};

// where a drop lands on a pane body
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropZone {
    Center,
    Left,
    Right,
    Top,
    Bottom,
}

// share of each edge that splits instead of moving into the pane
const EDGE: f32 = 0.25;

impl DropZone {
    // zone for a point relative to the pane, both coordinates in 0..=1
    pub fn at(x: f32, y: f32) -> Self {
        let edges = [
            (x, Self::Left),
            (1. - x, Self::Right),
            (y, Self::Top),
            (1. - y, Self::Bottom),
        ];
        let (distance, zone) = edges
            .into_iter()
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap_or((1., Self::Center));
        if distance >= EDGE { Self::Center } else { zone }
    }

    // the split a zone asks for, none for the center
    pub fn split(self) -> Option<(Axis, Side)> {
        match self {
            Self::Center => None,
            Self::Left => Some((Axis::Horizontal, Side::Before)),
            Self::Right => Some((Axis::Horizontal, Side::After)),
            Self::Top => Some((Axis::Vertical, Side::Before)),
            Self::Bottom => Some((Axis::Vertical, Side::After)),
        }
    }
}

// the tabs of one pane, with the active one and the preview one
pub struct PaneState<T> {
    pub items: Vec<T>,
    pub active: usize,
    // index of the tab a single click opened, replaced by the next one
    pub preview: Option<usize>,
}

impl<T> Default for PaneState<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            active: 0,
            preview: None,
        }
    }
}

impl<T> PaneState<T> {
    pub fn active_item(&self) -> Option<&T> {
        self.items.get(self.active)
    }

    // inserts at `ix` (clamped) and makes it active
    pub fn insert(&mut self, ix: usize, item: T) -> usize {
        let ix = ix.min(self.items.len());
        self.items.insert(ix, item);
        if let Some(preview) = &mut self.preview
            && *preview >= ix
        {
            *preview += 1;
        }
        self.active = ix;
        ix
    }

    // opens next to the active tab, a preview open takes over the preview tab if there is one
    // returns the index it landed at and the item it replaced
    pub fn open(&mut self, item: T, preview: bool) -> (usize, Option<T>) {
        if preview && let Some(ix) = self.preview {
            let old = std::mem::replace(&mut self.items[ix], item);
            self.active = ix;
            return (ix, Some(old));
        }
        let at = if self.items.is_empty() {
            0
        } else {
            self.active + 1
        };
        let ix = self.insert(at, item);
        if preview {
            self.preview = Some(ix);
        }
        (ix, None)
    }

    pub fn remove(&mut self, ix: usize) -> T {
        let item = self.items.remove(ix);
        self.preview = match self.preview {
            Some(p) if p == ix => None,
            Some(p) if p > ix => Some(p - 1),
            other => other,
        };
        if ix < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.items.len().saturating_sub(1));
        item
    }

    // moves a tab so it ends up before the tab that was at `to` (`len` means the end)
    // returns the final index
    pub fn reorder(&mut self, from: usize, to: usize) -> usize {
        let to = if from < to { to - 1 } else { to };
        if from == to {
            return to;
        }
        let item = self.items.remove(from);
        let preview = self.preview;
        let active = self.active;
        self.items.insert(to, item);
        // follow the tab and shift the ones it passed
        let map = |ix: usize| {
            if ix == from {
                to
            } else if from < to && ix > from && ix <= to {
                ix - 1
            } else if from > to && ix >= to && ix < from {
                ix + 1
            } else {
                ix
            }
        };
        self.preview = preview.map(map);
        self.active = map(active);
        to
    }

    // a tab that was edited stops being a preview
    pub fn keep_open(&mut self, ix: usize) {
        if self.preview == Some(ix) {
            self.preview = None;
        }
    }
}

// the split tree, its panes and which one has the focus
pub struct Layout<T> {
    pub tree: SplitTree,
    panes: HashMap<PaneId, PaneState<T>>,
    active: PaneId,
    // most recently focused first, always holds every pane
    history: Vec<PaneId>,
    next_id: u64,
}

impl<T> Default for Layout<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Layout<T> {
    // one empty pane
    pub fn new() -> Self {
        let first = PaneId(1);
        Self {
            tree: SplitTree::Leaf(first),
            panes: HashMap::from([(first, PaneState::default())]),
            active: first,
            history: vec![first],
            next_id: 1,
        }
    }

    pub fn active(&self) -> PaneId {
        self.active
    }

    pub fn pane(&self, id: PaneId) -> Option<&PaneState<T>> {
        self.panes.get(&id)
    }

    pub fn pane_mut(&mut self, id: PaneId) -> Option<&mut PaneState<T>> {
        self.panes.get_mut(&id)
    }

    pub fn pane_ids(&self) -> Vec<PaneId> {
        self.tree.panes()
    }

    pub fn active_item(&self) -> Option<&T> {
        self.panes[&self.active].active_item()
    }

    pub fn items(&self) -> impl Iterator<Item = (PaneId, &T)> {
        self.panes
            .iter()
            .flat_map(|(id, pane)| pane.items.iter().map(move |item| (*id, item)))
    }

    pub fn find(&self, mut matches: impl FnMut(&T) -> bool) -> Option<(PaneId, usize)> {
        // visual order, so the answer does not depend on hash order
        self.tree.panes().into_iter().find_map(|id| {
            let ix = self.panes[&id].items.iter().position(&mut matches)?;
            Some((id, ix))
        })
    }

    pub fn set_active(&mut self, id: PaneId) {
        if !self.panes.contains_key(&id) {
            return;
        }
        self.active = id;
        self.history.retain(|p| *p != id);
        self.history.insert(0, id);
    }

    // splits `target` and returns the new empty pane, which becomes active
    pub fn split(&mut self, target: PaneId, axis: Axis, side: Side) -> Option<PaneId> {
        if !self.panes.contains_key(&target) {
            return None;
        }
        self.next_id += 1;
        let id = PaneId(self.next_id);
        self.tree.split_side(target, id, axis, side);
        self.panes.insert(id, PaneState::default());
        self.history.push(id);
        self.set_active(id);
        Some(id)
    }

    // drops a pane and returns its items, false (and nothing happens) for the only pane
    pub fn remove_pane(&mut self, id: PaneId) -> Option<Vec<T>> {
        if !self.tree.close(id) {
            return None;
        }
        let pane = self.panes.remove(&id)?;
        self.history.retain(|p| *p != id);
        if self.active == id {
            self.active = self.history[0];
        }
        Some(pane.items)
    }

    // where a file goes: the active pane unless it shows a terminal, else the most recently
    // focused pane that does not, else none and the caller splits
    pub fn target_pane(&self, is_terminal: impl Fn(&T) -> bool) -> Option<PaneId> {
        let fine = |id: &PaneId| self.panes[id].active_item().is_none_or(|i| !is_terminal(i));
        std::iter::once(&self.active)
            .chain(self.history.iter())
            .find(|id| fine(id))
            .copied()
    }

    pub fn neighbor(&self, dir: Direction) -> Option<PaneId> {
        self.tree.neighbor(self.active, dir)
    }

    // removes a tab and drops its pane when it was the last one and another pane exists
    // returns the item and whether the pane went away
    pub fn take_item(&mut self, pane: PaneId, ix: usize) -> Option<(T, bool)> {
        let state = self.panes.get_mut(&pane)?;
        if ix >= state.items.len() {
            return None;
        }
        let item = state.remove(ix);
        let gone = state.items.is_empty() && self.remove_pane(pane).is_some();
        Some((item, gone))
    }

    // moves a tab into another pane before the tab at `to`, or reorders it inside its pane
    pub fn move_to_tab(&mut self, from: PaneId, ix: usize, dest: PaneId, to: usize) -> bool {
        if !self.panes.contains_key(&dest)
            || self.panes.get(&from).is_none_or(|p| ix >= p.items.len())
        {
            return false;
        }
        if from == dest {
            self.panes.get_mut(&from).unwrap().reorder(ix, to);
            self.set_active(from);
            return true;
        }
        let Some((item, _)) = self.take_item(from, ix) else {
            return false;
        };
        self.panes.get_mut(&dest).unwrap().insert(to, item);
        self.set_active(dest);
        true
    }

    // moves a tab onto a pane body: the center joins the pane, the edges split it
    pub fn move_to_zone(&mut self, from: PaneId, ix: usize, dest: PaneId, zone: DropZone) -> bool {
        let Some(count) = self.panes.get(&from).map(|p| p.items.len()) else {
            return false;
        };
        if ix >= count || !self.panes.contains_key(&dest) {
            return false;
        }
        let Some((axis, side)) = zone.split() else {
            let end = self.panes[&dest].items.len();
            return self.move_to_tab(from, ix, dest, end);
        };
        // a lone tab dropped on its own pane would split it into nothing
        if from == dest && count == 1 {
            return false;
        }
        let Some(created) = self.split(dest, axis, side) else {
            return false;
        };
        let Some((item, _)) = self.take_item(from, ix) else {
            return false;
        };
        self.panes.get_mut(&created).unwrap().insert(0, item);
        self.set_active(created);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Clone, Copy)]
    struct I(u32, bool);

    fn term(i: &I) -> bool {
        i.1
    }

    fn file(n: u32) -> I {
        I(n, false)
    }

    fn open(layout: &mut Layout<I>, pane: PaneId, item: I, preview: bool) -> usize {
        layout.pane_mut(pane).unwrap().open(item, preview).0
    }

    fn ids(layout: &Layout<I>, pane: PaneId) -> Vec<u32> {
        layout
            .pane(pane)
            .unwrap()
            .items
            .iter()
            .map(|i| i.0)
            .collect()
    }

    #[test]
    fn zones_split_on_outer_quarter() {
        assert_eq!(DropZone::at(0.5, 0.5), DropZone::Center);
        assert_eq!(DropZone::at(0.1, 0.5), DropZone::Left);
        assert_eq!(DropZone::at(0.9, 0.5), DropZone::Right);
        assert_eq!(DropZone::at(0.5, 0.05), DropZone::Top);
        assert_eq!(DropZone::at(0.5, 0.95), DropZone::Bottom);
        assert_eq!(DropZone::at(0.25, 0.25), DropZone::Center);
        // corners go to the nearest edge
        assert_eq!(DropZone::at(0.05, 0.2), DropZone::Left);
        assert_eq!(DropZone::at(0.2, 0.05), DropZone::Top);
        assert_eq!(
            DropZone::Left.split(),
            Some((Axis::Horizontal, Side::Before))
        );
        assert_eq!(DropZone::Center.split(), None);
    }

    #[test]
    fn open_adds_after_the_active_tab() {
        let mut layout = Layout::new();
        let p = layout.active();
        open(&mut layout, p, file(1), false);
        open(&mut layout, p, file(2), false);
        layout.pane_mut(p).unwrap().active = 0;
        open(&mut layout, p, file(3), false);
        assert_eq!(ids(&layout, p), [1, 3, 2]);
        assert_eq!(layout.pane(p).unwrap().active, 1);
    }

    #[test]
    fn preview_is_replaced_by_the_next_preview() {
        let mut layout = Layout::new();
        let p = layout.active();
        open(&mut layout, p, file(1), false);
        open(&mut layout, p, file(2), true);
        let (ix, old) = layout.pane_mut(p).unwrap().open(file(3), true);
        assert_eq!((ix, old), (1, Some(file(2))));
        assert_eq!(ids(&layout, p), [1, 3]);
        assert_eq!(layout.pane(p).unwrap().preview, Some(1));
        // a normal open keeps the preview and shifts its index
        layout.pane_mut(p).unwrap().active = 0;
        open(&mut layout, p, file(4), false);
        assert_eq!(ids(&layout, p), [1, 4, 3]);
        assert_eq!(layout.pane(p).unwrap().preview, Some(2));
        // editing makes it permanent, so the next preview opens a new tab
        layout.pane_mut(p).unwrap().keep_open(2);
        open(&mut layout, p, file(5), true);
        assert_eq!(ids(&layout, p).len(), 4);
    }

    #[test]
    fn removing_tabs_keeps_active_and_preview_in_range() {
        let mut state = PaneState::default();
        for n in 0..4 {
            state.insert(n, file(n as u32));
        }
        state.preview = Some(3);
        state.active = 2;
        state.remove(0);
        assert_eq!((state.active, state.preview), (1, Some(2)));
        state.remove(2);
        assert_eq!((state.active, state.preview), (1, None));
        state.remove(1);
        assert_eq!(state.active, 0);
        state.remove(0);
        assert_eq!(state.active, 0);
        assert!(state.items.is_empty());
    }

    #[test]
    fn reorder_moves_the_tab_and_its_flags() {
        let mut state = PaneState::default();
        for n in 0..4 {
            state.insert(n, file(n as u32));
        }
        state.active = 0;
        state.preview = Some(2);
        // tab 0 to the end
        assert_eq!(state.reorder(0, 4), 3);
        let order: Vec<u32> = state.items.iter().map(|i| i.0).collect();
        assert_eq!(order, [1, 2, 3, 0]);
        assert_eq!((state.active, state.preview), (3, Some(1)));
        // tab 3 back to the front
        assert_eq!(state.reorder(3, 0), 0);
        assert_eq!((state.active, state.preview), (0, Some(2)));
        // dropping next to itself changes nothing
        assert_eq!(state.reorder(2, 3), 2);
        assert_eq!(state.reorder(2, 2), 2);
    }

    #[test]
    fn target_rule() {
        let mut layout = Layout::new();
        let editor = layout.active();
        open(&mut layout, editor, file(1), false);
        // active pane with a file
        assert_eq!(layout.target_pane(term), Some(editor));
        // a terminal pane to the right, active: the editor pane is the most recent other
        let right = layout.split(editor, Axis::Horizontal, Side::After).unwrap();
        open(&mut layout, right, I(9, true), false);
        assert_eq!(layout.active(), right);
        assert_eq!(layout.target_pane(term), Some(editor));
        // only terminals left: no target, the caller splits
        open(&mut layout, editor, I(8, true), false);
        assert_eq!(layout.target_pane(term), None);
    }

    #[test]
    fn target_prefers_the_most_recent_non_terminal() {
        let mut layout = Layout::new();
        let a = layout.active();
        open(&mut layout, a, file(1), false);
        let b = layout.split(a, Axis::Horizontal, Side::After).unwrap();
        open(&mut layout, b, file(2), false);
        let t = layout.split(b, Axis::Horizontal, Side::After).unwrap();
        open(&mut layout, t, I(3, true), false);
        layout.set_active(a);
        layout.set_active(t);
        assert_eq!(layout.target_pane(term), Some(a));
        layout.set_active(b);
        layout.set_active(t);
        assert_eq!(layout.target_pane(term), Some(b));
    }

    #[test]
    fn an_empty_pane_is_a_valid_target() {
        let layout: Layout<I> = Layout::new();
        assert_eq!(layout.target_pane(term), Some(layout.active()));
    }

    #[test]
    fn closing_the_last_tab_removes_the_pane_but_not_the_only_one() {
        let mut layout = Layout::new();
        let a = layout.active();
        open(&mut layout, a, file(1), false);
        let (_, gone) = layout.take_item(a, 0).unwrap();
        assert!(!gone);
        assert!(layout.pane(a).unwrap().items.is_empty());

        open(&mut layout, a, file(1), false);
        let b = layout.split(a, Axis::Horizontal, Side::After).unwrap();
        open(&mut layout, b, file(2), false);
        let (item, gone) = layout.take_item(b, 0).unwrap();
        assert_eq!((item, gone), (file(2), true));
        assert_eq!(layout.pane_ids(), vec![a]);
        assert_eq!(layout.active(), a);
        assert!(layout.pane(b).is_none());
    }

    #[test]
    fn removing_the_active_pane_focuses_the_previous_one() {
        let mut layout: Layout<I> = Layout::new();
        let a = layout.active();
        let b = layout.split(a, Axis::Horizontal, Side::After).unwrap();
        let c = layout.split(b, Axis::Horizontal, Side::After).unwrap();
        layout.set_active(a);
        layout.set_active(c);
        layout.remove_pane(c);
        assert_eq!(layout.active(), a);
        layout.remove_pane(a);
        assert_eq!(layout.active(), b);
        assert!(layout.remove_pane(b).is_none());
    }

    #[test]
    fn move_between_panes_and_reorder() {
        let mut layout = Layout::new();
        let a = layout.active();
        for n in 1..=3 {
            open(&mut layout, a, file(n), false);
        }
        let b = layout.split(a, Axis::Horizontal, Side::After).unwrap();
        open(&mut layout, b, file(4), false);
        assert!(layout.move_to_tab(a, 0, b, 0));
        assert_eq!(ids(&layout, a), [2, 3]);
        assert_eq!(ids(&layout, b), [1, 4]);
        assert_eq!(layout.active(), b);
        assert!(layout.move_to_tab(b, 0, b, 2));
        assert_eq!(ids(&layout, b), [4, 1]);
        // dragging out the last tab removes the pane
        assert!(layout.move_to_tab(b, 0, a, 2));
        assert!(layout.move_to_tab(b, 0, a, 0));
        assert_eq!(layout.pane_ids(), vec![a]);
        assert_eq!(ids(&layout, a), [1, 2, 3, 4]);
    }

    #[test]
    fn move_to_zone_splits_or_joins() {
        let mut layout = Layout::new();
        let a = layout.active();
        for n in 1..=2 {
            open(&mut layout, a, file(n), false);
        }
        // left edge of its own pane splits it, new pane first
        assert!(layout.move_to_zone(a, 1, a, DropZone::Left));
        let panes = layout.pane_ids();
        assert_eq!(panes.len(), 2);
        let new = panes[0];
        assert_eq!(ids(&layout, new), [2]);
        assert_eq!(ids(&layout, a), [1]);
        assert_eq!(layout.active(), new);
        // a lone tab on its own pane does nothing
        assert!(!layout.move_to_zone(a, 0, a, DropZone::Bottom));
        assert_eq!(layout.pane_ids().len(), 2);
        // dropping the lone tab of one pane on the other pane's center merges and removes it
        assert!(layout.move_to_zone(new, 0, a, DropZone::Center));
        assert_eq!(layout.pane_ids(), vec![a]);
        assert_eq!(ids(&layout, a), [1, 2]);
        // splitting another pane with the only tab of a third
        let b = layout.split(a, Axis::Vertical, Side::After).unwrap();
        open(&mut layout, b, file(3), false);
        assert!(layout.move_to_zone(b, 0, a, DropZone::Right));
        assert_eq!(layout.pane_ids().len(), 2);
        assert!(layout.pane(b).is_none());
        let moved = layout.active();
        assert_eq!(ids(&layout, moved), [3]);
    }

    #[test]
    fn find_walks_panes_in_visual_order() {
        let mut layout = Layout::new();
        let a = layout.active();
        open(&mut layout, a, file(1), false);
        let b = layout.split(a, Axis::Horizontal, Side::After).unwrap();
        open(&mut layout, b, file(1), false);
        assert_eq!(layout.find(|i| i.0 == 1), Some((a, 0)));
        assert_eq!(layout.find(|i| i.0 == 7), None);
    }
}
