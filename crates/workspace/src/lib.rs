mod header;
mod item;
mod layout;
mod session;
mod split_tree;
mod strip;
mod tiles;
mod workspace;

#[cfg(test)]
mod tests;

pub use item::{DiskState, Item, ItemHandle, ItemStatus, PtyInfo};
pub use layout::{DropZone, Layout, PaneState};
pub use session::{SavedItem, SavedLayout, SavedNode, SavedPane};
pub use split_tree::{Axis, Direction, PaneId, Side, SplitPath, SplitTree};
pub use strip::{TileStrip, tile_accent};
pub use tiles::Accent;
pub use workspace::{
    ActivateTab, CloseTab, FocusPaneDown, FocusPaneLeft, FocusPaneRight, FocusPaneUp, ItemFactory,
    NewFile, NextTab, Open, PrevTab, SplitDown, SplitRight, StripTile, TileState, Workspace,
    WorkspaceEvent,
};

// colors for paths with problems, set by the app from language server diagnostics and read
// by tabs and the file tree; folders carry the color of the worst file inside
#[derive(Default)]
pub struct PathTints(pub std::collections::HashMap<std::path::PathBuf, gpui::Hsla>);

impl gpui::Global for PathTints {}

pub fn path_tint(path: &std::path::Path, cx: &gpui::App) -> Option<gpui::Hsla> {
    cx.try_global::<PathTints>()?.0.get(path).copied()
}

// payload of a drag that carries file system paths, like a row of the file tree
#[derive(Clone, Debug)]
pub struct DraggedPaths {
    pub paths: Vec<std::path::PathBuf>,
}
