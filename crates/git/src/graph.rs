use git2::Oid;

// a line segment of the graph in one column, with the color index of its lane
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lane {
    pub col: usize,
    pub color: usize,
}

// what to draw in one row: lines coming into the commit dot from above, lanes passing
// straight through, and lines leaving the dot downwards
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphRow {
    pub node: usize,
    pub color: usize,
    pub up: Vec<Lane>,
    pub through: Vec<Lane>,
    pub down: Vec<Lane>,
    // number of columns the row needs
    pub width: usize,
}

struct Open {
    expects: Oid,
    color: usize,
}

// builds the rows of the graph one commit at a time, commits must come children first
#[derive(Default)]
pub struct GraphBuilder {
    lanes: Vec<Option<Open>>,
    next_color: usize,
}

impl GraphBuilder {
    fn free_slot(&mut self) -> usize {
        match self.lanes.iter().position(Option::is_none) {
            Some(ix) => ix,
            None => {
                self.lanes.push(None);
                self.lanes.len() - 1
            }
        }
    }

    fn new_color(&mut self) -> usize {
        self.next_color += 1;
        self.next_color - 1
    }

    pub fn push(&mut self, oid: Oid, parents: &[Oid]) -> GraphRow {
        let waiting: Vec<usize> = self
            .lanes
            .iter()
            .enumerate()
            .filter(|(_, lane)| lane.as_ref().is_some_and(|l| l.expects == oid))
            .map(|(ix, _)| ix)
            .collect();
        let (node, color) = match waiting.first() {
            Some(&ix) => (ix, self.lanes[ix].as_ref().map_or(0, |l| l.color)),
            None => {
                let ix = self.free_slot();
                (ix, self.new_color())
            }
        };

        let mut row = GraphRow {
            node,
            color,
            ..Default::default()
        };
        // every lane that waited for this commit ends in the dot
        for &ix in &waiting {
            let lane_color = self.lanes[ix].as_ref().map_or(0, |l| l.color);
            row.up.push(Lane {
                col: ix,
                color: lane_color,
            });
            self.lanes[ix] = None;
        }
        // the rest pass through
        for (ix, lane) in self.lanes.iter().enumerate() {
            if let Some(lane) = lane {
                row.through.push(Lane {
                    col: ix,
                    color: lane.color,
                });
            }
        }
        for (n, parent) in parents.iter().enumerate() {
            let existing = self
                .lanes
                .iter()
                .position(|l| l.as_ref().is_some_and(|l| l.expects == *parent));
            let (col, lane_color) = match existing {
                Some(ix) => (ix, self.lanes[ix].as_ref().map_or(0, |l| l.color)),
                None => {
                    let ix = if n == 0 { node } else { self.free_slot() };
                    let lane_color = if n == 0 { color } else { self.new_color() };
                    if ix >= self.lanes.len() {
                        self.lanes.resize_with(ix + 1, || None);
                    }
                    self.lanes[ix] = Some(Open {
                        expects: *parent,
                        color: lane_color,
                    });
                    (ix, lane_color)
                }
            };
            row.down.push(Lane {
                col,
                color: lane_color,
            });
        }
        while self.lanes.last().is_some_and(Option::is_none) {
            self.lanes.pop();
        }
        row.width = row
            .up
            .iter()
            .chain(&row.through)
            .chain(&row.down)
            .map(|l| l.col + 1)
            .max()
            .unwrap_or(0)
            .max(node + 1);
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oid(n: u8) -> Oid {
        Oid::from_bytes(&[n; 20]).unwrap()
    }

    #[test]
    fn linear_history_stays_in_one_column() {
        let mut graph = GraphBuilder::default();
        let a = graph.push(oid(3), &[oid(2)]);
        let b = graph.push(oid(2), &[oid(1)]);
        let c = graph.push(oid(1), &[]);
        assert_eq!((a.node, b.node, c.node), (0, 0, 0));
        assert!(a.up.is_empty() && a.down.len() == 1);
        assert!(b.up.len() == 1 && b.down.len() == 1);
        assert!(c.up.len() == 1 && c.down.is_empty());
        assert!(a.through.is_empty() && b.through.is_empty());
        assert_eq!(b.color, a.color);
    }

    #[test]
    fn a_merge_opens_a_second_lane_and_closes_it() {
        // 5 merges 4 (first parent) and 3 (second), both based on 1
        let mut graph = GraphBuilder::default();
        let merge = graph.push(oid(5), &[oid(4), oid(3)]);
        assert_eq!(merge.node, 0);
        assert_eq!(merge.down.len(), 2);
        assert_eq!(merge.down[0].col, 0);
        assert_eq!(merge.down[1].col, 1);
        assert_ne!(merge.down[0].color, merge.down[1].color);

        let four = graph.push(oid(4), &[oid(1)]);
        assert_eq!(four.node, 0);
        // the second lane passes beside it
        assert_eq!(four.through.len(), 1);
        assert_eq!(four.through[0].col, 1);

        let three = graph.push(oid(3), &[oid(1)]);
        assert_eq!(three.node, 1);
        assert_eq!(three.through.len(), 1);
        // its parent is already awaited in column 0, the line bends over to it
        assert_eq!(
            three.down,
            vec![Lane {
                col: 0,
                color: four.color
            }]
        );

        let base = graph.push(oid(1), &[]);
        assert_eq!(base.node, 0);
        assert_eq!(base.up.len(), 1);
        assert_eq!(base.width, 1);
    }

    #[test]
    fn converging_lanes_all_end_in_the_dot() {
        // two tips share a parent
        let mut graph = GraphBuilder::default();
        let a = graph.push(oid(10), &[oid(1)]);
        let b = graph.push(oid(11), &[oid(1)]);
        assert_eq!(a.node, 0);
        assert_eq!(b.node, 1);
        assert_eq!(b.down[0].col, 0);
        let base = graph.push(oid(1), &[]);
        assert_eq!(base.node, 0);
        assert_eq!(base.up.len(), 1);
        let tail = graph.push(oid(0), &[]);
        assert_eq!(tail.node, 0);
    }

    #[test]
    fn a_new_tip_takes_a_free_column() {
        let mut graph = GraphBuilder::default();
        graph.push(oid(9), &[oid(1)]);
        let other = graph.push(oid(8), &[oid(2)]);
        assert_eq!(other.node, 1);
        assert_eq!(other.through.len(), 1);
        assert_ne!(other.color, 0);
        let end = graph.push(oid(1), &[]);
        assert_eq!(end.node, 0);
        // column 0 is free again for the next tip
        let tip = graph.push(oid(7), &[oid(2)]);
        assert_eq!(tip.node, 0);
    }

    #[test]
    fn octopus_merges_get_a_lane_per_parent() {
        let mut graph = GraphBuilder::default();
        let row = graph.push(oid(9), &[oid(1), oid(2), oid(3)]);
        let cols: Vec<usize> = row.down.iter().map(|l| l.col).collect();
        assert_eq!(cols, vec![0, 1, 2]);
        assert_eq!(row.width, 3);
    }
}
