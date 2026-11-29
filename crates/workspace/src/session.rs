use std::path::PathBuf;

use gpui::{Context, Window};
use serde::{Deserialize, Serialize};

use crate::{
    Workspace,
    item::ItemHandle,
    split_tree::{Axis, PaneId, Side, SplitTree},
};

// what is needed to bring one tab back
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedItem {
    // 1 based cursor and the first visible row
    Editor {
        path: PathBuf,
        line: usize,
        col: usize,
        top: usize,
    },
    Terminal {
        cwd: PathBuf,
    },
    // `mode` is `staged`, `unstaged` or `commit:<oid>`
    Diff {
        path: PathBuf,
        mode: String,
    },
    // path relative to the repository for a file history, `repo` is its workdir
    History {
        file: Option<String>,
        #[serde(default)]
        repo: Option<PathBuf>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPane {
    pub items: Vec<SavedItem>,
    pub active: usize,
    pub preview: Option<usize>,
}

// the split tree with panes referred to by index into `SavedLayout::panes`
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "node", rename_all = "snake_case")]
pub enum SavedNode {
    Leaf {
        pane: usize,
    },
    Split {
        axis: Axis,
        ratio: f32,
        a: Box<SavedNode>,
        b: Box<SavedNode>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedLayout {
    pub root: SavedNode,
    pub panes: Vec<SavedPane>,
    // index of the active pane
    pub active: usize,
}

impl SavedLayout {
    // true when no pane has a tab, nothing is worth saving then
    pub fn is_empty(&self) -> bool {
        self.panes.iter().all(|p| p.items.is_empty())
    }

    // the saved items of each pane, in the order `Workspace::restore` expects its handles
    pub fn items(&self) -> impl Iterator<Item = &[SavedItem]> {
        self.panes.iter().map(|p| p.items.as_slice())
    }
}

fn node_of(tree: &SplitTree, order: &[PaneId]) -> SavedNode {
    match tree {
        SplitTree::Leaf(id) => SavedNode::Leaf {
            pane: order.iter().position(|p| p == id).unwrap_or(0),
        },
        SplitTree::Split { axis, ratio, a, b } => SavedNode::Split {
            axis: *axis,
            ratio: *ratio,
            a: Box::new(node_of(a, order)),
            b: Box::new(node_of(b, order)),
        },
    }
}

impl Workspace {
    // the panes and the tabs that can be restored
    pub fn snapshot(&self, cx: &gpui::App) -> SavedLayout {
        let order = self.layout.pane_ids();
        let panes = order
            .iter()
            .map(|id| {
                let state = self.layout.pane(*id);
                let mut items = Vec::new();
                let (mut active, mut preview) = (0, None);
                for (ix, item) in state.iter().flat_map(|s| s.items.iter().enumerate()) {
                    let Some(saved) = item.handle.saved(cx) else {
                        continue;
                    };
                    if state.is_some_and(|s| s.active == ix) {
                        active = items.len();
                    }
                    if state.is_some_and(|s| s.preview == Some(ix)) {
                        preview = Some(items.len());
                    }
                    items.push(saved);
                }
                SavedPane {
                    items,
                    active,
                    preview,
                }
            })
            .collect();
        SavedLayout {
            root: node_of(&self.layout.tree, &order),
            panes,
            active: order
                .iter()
                .position(|p| *p == self.layout.active())
                .unwrap_or(0),
        }
    }

    // true when there is nothing open, so a session can be put in place
    pub fn is_blank(&self) -> bool {
        self.layout.items().next().is_none() && self.layout.pane_ids().len() == 1
    }

    // rebuilds the saved layout of a blank workspace; `items[pane][ix]` is the handle made for
    // `saved.panes[pane].items[ix]`, none when that item could not be restored
    pub fn restore(
        &mut self,
        saved: &SavedLayout,
        items: Vec<Vec<Option<Box<dyn ItemHandle>>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_blank() || items.len() != saved.panes.len() {
            return false;
        }
        let first = self.layout.active();
        let mut made: Vec<(usize, PaneId)> = Vec::new();
        self.restore_node(&saved.root, first, &mut Vec::new(), &mut made);

        let mut items = items;
        for (ix, id) in &made {
            let (Some(pane), Some(handles)) = (saved.panes.get(*ix), items.get_mut(*ix)) else {
                continue;
            };
            let mut landed: Vec<Option<usize>> = Vec::new();
            for handle in handles.drain(..) {
                let Some(handle) = handle else {
                    landed.push(None);
                    continue;
                };
                let item = self.make_item(handle, window, cx);
                if let Some(state) = self.layout.pane_mut(*id) {
                    let at = state.items.len();
                    landed.push(Some(state.insert(at, item)));
                }
            }
            if let Some(state) = self.layout.pane_mut(*id) {
                // the nearest restored tab at or after the saved one
                let near = |from: usize| landed.iter().skip(from).find_map(|l| *l);
                state.active = near(pane.active)
                    .or_else(|| landed.iter().rev().find_map(|l| *l))
                    .unwrap_or(0);
                state.preview = pane.preview.and_then(|p| landed.get(p).copied().flatten());
            }
        }
        // a pane whose tabs all failed to open is not worth showing
        for (_, id) in &made {
            let empty = self.layout.pane(*id).is_some_and(|p| p.items.is_empty());
            if empty && self.layout.pane_ids().len() > 1 {
                self.layout.remove_pane(*id);
            }
        }
        let active = made
            .iter()
            .find(|(ix, _)| *ix == saved.active)
            .map(|(_, id)| *id)
            .filter(|id| self.layout.pane(*id).is_some())
            .unwrap_or_else(|| self.layout.pane_ids()[0]);
        self.layout.set_active(active);
        let ix = self.layout.pane(active).map_or(0, |p| p.active);
        self.show_tab(active, ix, true, window, cx);
        true
    }

    fn restore_node(
        &mut self,
        node: &SavedNode,
        pane: PaneId,
        path: &mut Vec<bool>,
        made: &mut Vec<(usize, PaneId)>,
    ) {
        match node {
            SavedNode::Leaf { pane: ix } => made.push((*ix, pane)),
            SavedNode::Split { axis, ratio, a, b } => {
                let Some(new) = self.layout.split(pane, *axis, Side::After) else {
                    return;
                };
                self.layout.tree.set_ratio(path, *ratio);
                path.push(false);
                self.restore_node(a, pane, path, made);
                path.pop();
                path.push(true);
                self.restore_node(b, new, path, made);
                path.pop();
            }
        }
    }
}
