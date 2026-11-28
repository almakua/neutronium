#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PaneId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    // children side by side
    Horizontal,
    // children stacked
    Vertical,
}

// path from the root to a split: false goes to `a`, true goes to `b`
pub type SplitPath = Vec<bool>;

pub const MIN_RATIO: f32 = 0.1;

// which side of the target a new pane goes
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Before,
    After,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

// a pane's area in a layout normalized to the unit square
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SplitTree {
    Leaf(PaneId),
    Split {
        axis: Axis,
        ratio: f32,
        a: Box<SplitTree>,
        b: Box<SplitTree>,
    },
}

impl SplitTree {
    // leaves in visual order
    pub fn panes(&self) -> Vec<PaneId> {
        match self {
            Self::Leaf(id) => vec![*id],
            Self::Split { a, b, .. } => {
                let mut panes = a.panes();
                panes.extend(b.panes());
                panes
            }
        }
    }

    pub fn contains(&self, id: PaneId) -> bool {
        self.panes().contains(&id)
    }

    // replaces `target` with a split holding `target` and `new`
    pub fn split(&mut self, target: PaneId, new: PaneId, axis: Axis) -> bool {
        self.split_side(target, new, axis, Side::After)
    }

    pub fn split_side(&mut self, target: PaneId, new: PaneId, axis: Axis, side: Side) -> bool {
        match self {
            Self::Leaf(id) if *id == target => {
                let (old, new) = (Box::new(Self::Leaf(target)), Box::new(Self::Leaf(new)));
                let (a, b) = match side {
                    Side::After => (old, new),
                    Side::Before => (new, old),
                };
                *self = Self::Split {
                    axis,
                    ratio: 0.5,
                    a,
                    b,
                };
                true
            }
            Self::Leaf(_) => false,
            Self::Split { a, b, .. } => {
                a.split_side(target, new, axis, side) || b.split_side(target, new, axis, side)
            }
        }
    }

    // every pane's area, following the split ratios
    pub fn rects(&self) -> Vec<(PaneId, Rect)> {
        let mut out = Vec::new();
        self.collect_rects(
            Rect {
                x0: 0.,
                y0: 0.,
                x1: 1.,
                y1: 1.,
            },
            &mut out,
        );
        out
    }

    fn collect_rects(&self, area: Rect, out: &mut Vec<(PaneId, Rect)>) {
        match self {
            Self::Leaf(id) => out.push((*id, area)),
            Self::Split { axis, ratio, a, b } => {
                let (first, second) = match axis {
                    Axis::Horizontal => {
                        let mid = area.x0 + (area.x1 - area.x0) * ratio;
                        (Rect { x1: mid, ..area }, Rect { x0: mid, ..area })
                    }
                    Axis::Vertical => {
                        let mid = area.y0 + (area.y1 - area.y0) * ratio;
                        (Rect { y1: mid, ..area }, Rect { y0: mid, ..area })
                    }
                };
                a.collect_rects(first, out);
                b.collect_rects(second, out);
            }
        }
    }

    // the pane next to `from` in a direction: the closest one that shares some edge length
    pub fn neighbor(&self, from: PaneId, dir: Direction) -> Option<PaneId> {
        const EPS: f32 = 1e-4;
        let rects = self.rects();
        let origin = rects.iter().find(|(id, _)| *id == from)?.1;
        let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| a1.min(b1) - a0.max(b0);
        rects
            .iter()
            .filter(|(id, _)| *id != from)
            .filter_map(|(id, r)| {
                // gap between the facing edges and shared length on the other axis
                let (gap, shared) = match dir {
                    Direction::Left => {
                        (origin.x0 - r.x1, overlap(origin.y0, origin.y1, r.y0, r.y1))
                    }
                    Direction::Right => {
                        (r.x0 - origin.x1, overlap(origin.y0, origin.y1, r.y0, r.y1))
                    }
                    Direction::Up => (origin.y0 - r.y1, overlap(origin.x0, origin.x1, r.x0, r.x1)),
                    Direction::Down => {
                        (r.y0 - origin.y1, overlap(origin.x0, origin.x1, r.x0, r.x1))
                    }
                };
                (gap >= -EPS && shared > EPS).then_some((*id, gap, shared))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)))
            .map(|(id, _, _)| id)
    }

    // removes `target` and collapses its parent, false if it is the only pane
    pub fn close(&mut self, target: PaneId) -> bool {
        let Self::Split { a, b, .. } = self else {
            return false;
        };
        if matches!(**a, Self::Leaf(id) if id == target) {
            *self = (**b).clone();
            return true;
        }
        if matches!(**b, Self::Leaf(id) if id == target) {
            *self = (**a).clone();
            return true;
        }
        a.close(target) || b.close(target)
    }

    pub fn next(&self, id: PaneId) -> PaneId {
        self.step(id, 1)
    }

    pub fn prev(&self, id: PaneId) -> PaneId {
        self.step(id, -1)
    }

    fn step(&self, id: PaneId, delta: isize) -> PaneId {
        let panes = self.panes();
        let ix = panes.iter().position(|p| *p == id).unwrap_or(0) as isize;
        panes[(ix + delta).rem_euclid(panes.len() as isize) as usize]
    }

    pub fn set_ratio(&mut self, path: &[bool], new_ratio: f32) {
        let Self::Split { ratio, a, b, .. } = self else {
            return;
        };
        match path.split_first() {
            None => *ratio = new_ratio.clamp(MIN_RATIO, 1.0 - MIN_RATIO),
            Some((false, rest)) => a.set_ratio(rest, new_ratio),
            Some((true, rest)) => b.set_ratio(rest, new_ratio),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: PaneId = PaneId(1);
    const B: PaneId = PaneId(2);
    const C: PaneId = PaneId(3);

    fn three() -> SplitTree {
        let mut tree = SplitTree::Leaf(A);
        tree.split(A, B, Axis::Horizontal);
        tree.split(B, C, Axis::Vertical);
        tree
    }

    #[test]
    fn split_adds_pane_after_target() {
        assert_eq!(three().panes(), vec![A, B, C]);
    }

    #[test]
    fn split_unknown_pane_fails() {
        let mut tree = SplitTree::Leaf(A);
        assert!(!tree.split(B, C, Axis::Horizontal));
    }

    #[test]
    fn close_collapses_parent() {
        let mut tree = three();
        assert!(tree.close(B));
        assert_eq!(tree.panes(), vec![A, C]);
        assert!(tree.close(A));
        assert_eq!(tree, SplitTree::Leaf(C));
    }

    #[test]
    fn close_last_pane_is_refused() {
        let mut tree = SplitTree::Leaf(A);
        assert!(!tree.close(A));
    }

    #[test]
    fn focus_cycles() {
        let tree = three();
        assert_eq!(tree.next(A), B);
        assert_eq!(tree.next(C), A);
        assert_eq!(tree.prev(A), C);
    }

    #[test]
    fn split_before_puts_the_new_pane_first() {
        let mut tree = SplitTree::Leaf(A);
        tree.split_side(A, B, Axis::Horizontal, Side::Before);
        assert_eq!(tree.panes(), vec![B, A]);
    }

    #[test]
    fn neighbors_follow_geometry() {
        // A | (B over C)
        let tree = three();
        assert_eq!(tree.neighbor(A, Direction::Right), Some(B));
        assert_eq!(tree.neighbor(B, Direction::Left), Some(A));
        assert_eq!(tree.neighbor(C, Direction::Left), Some(A));
        assert_eq!(tree.neighbor(B, Direction::Down), Some(C));
        assert_eq!(tree.neighbor(C, Direction::Up), Some(B));
        assert_eq!(tree.neighbor(A, Direction::Left), None);
        assert_eq!(tree.neighbor(A, Direction::Down), None);
        assert_eq!(tree.neighbor(C, Direction::Right), None);
    }

    #[test]
    fn neighbor_prefers_the_closest_and_largest_overlap() {
        // (A over B) | C, A is taller than B
        let mut tree = SplitTree::Leaf(A);
        tree.split(A, C, Axis::Horizontal);
        tree.split(A, B, Axis::Vertical);
        tree.set_ratio(&[false], 0.8);
        assert_eq!(tree.neighbor(C, Direction::Left), Some(A));
        assert_eq!(tree.neighbor(B, Direction::Right), Some(C));
    }

    #[test]
    fn set_ratio_follows_path_and_clamps() {
        let mut tree = three();
        tree.set_ratio(&[true], 0.3);
        tree.set_ratio(&[], 5.0);
        let SplitTree::Split { ratio, b, .. } = &tree else {
            panic!()
        };
        assert_eq!(*ratio, 1.0 - MIN_RATIO);
        assert!(matches!(**b, SplitTree::Split { ratio, .. } if ratio == 0.3));
    }
}
