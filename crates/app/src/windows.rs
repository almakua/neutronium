// window level pieces shared by the app: what a window opens, the menus and the registry helpers
use std::path::{Path, PathBuf};

use gpui::{App, Menu, MenuItem, WindowHandle};

use crate::{
    ActivateWindow, AddFolderToWorkspace, CloseWindow, NewWindow, NextWindow, OpenFolder,
    OpenRecent, OpenSettings, PreviousWindow, Quit, RemoveFolderFromWorkspace, SaveWorkspaceAs,
    root::Root,
};

// what a new window shows: folders, and the workspace file they came from
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowTarget {
    pub roots: Vec<PathBuf>,
    pub workspace_file: Option<PathBuf>,
    // the `[settings]` of the workspace file
    pub settings: Option<toml::Table>,
}

impl WindowTarget {
    pub fn folder(path: PathBuf) -> Self {
        Self::folders(vec![path])
    }

    pub fn folders(paths: Vec<PathBuf>) -> Self {
        Self {
            roots: roots::dedup(paths),
            ..Self::default()
        }
    }

    // reads a `.neutronium-workspace`, folders that are gone are left out
    pub fn from_workspace_file(file: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(file)
            .map_err(|err| format!("cannot read {}: {err}", file.display()))?;
        let base = file.parent().unwrap_or(Path::new("/"));
        let parsed =
            roots::parse(&text, base).map_err(|err| format!("{}: {err}", file.display()))?;
        Ok(Self {
            roots: roots::dedup(parsed.folders.into_iter().filter(|f| f.is_dir())),
            workspace_file: Some(roots::canonical(file)),
            settings: parsed.settings,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.roots.is_empty() && self.workspace_file.is_none()
    }
}

// the first workspace file among the arguments
pub fn workspace_arg<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Option<&'a Path> {
    paths
        .into_iter()
        .find(|p| roots::is_workspace_file(p) && p.is_file())
}

// the windows in a fixed order, so a menu entry and the window it stands for stay paired
pub fn root_windows(cx: &App) -> Vec<WindowHandle<Root>> {
    let mut windows: Vec<WindowHandle<Root>> = cx
        .windows()
        .into_iter()
        .filter_map(|w| w.downcast::<Root>())
        .collect();
    windows.sort_by_key(|w| w.window_id().as_u64());
    windows
}

// brings the window `step` places after the active one to the front
pub fn cycle(step: isize, cx: &mut App) {
    let windows = root_windows(cx);
    if windows.len() < 2 {
        return;
    }
    let active = cx.active_window().map(|w| w.window_id());
    let at = windows
        .iter()
        .position(|w| Some(w.window_id()) == active)
        .unwrap_or(0) as isize;
    let next = (at + step).rem_euclid(windows.len() as isize) as usize;
    activate(windows[next], cx);
}

pub fn activate(window: WindowHandle<Root>, cx: &mut App) {
    window
        .update(cx, |_, window, _| window.activate_window())
        .ok();
}

// windows opened, closed or retitled: the menu and the list kept for the next launch follow
pub fn changed(cx: &mut App) {
    refresh_menu(cx);
    save_windows(cx);
}

// writes the open windows to the state file, back to front so the front one reopens on top
pub fn save_windows(cx: &mut App) {
    // windows going away at quit are not the user closing them
    if crate::QUITTING.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let mut handles = root_windows(cx);
    if let Some(stack) = cx.window_stack() {
        let order: Vec<_> = stack.iter().rev().map(|w| w.window_id()).collect();
        handles.sort_by_key(|h| order.iter().position(|id| *id == h.window_id()));
    }
    let saved: Vec<crate::state::SavedWindow> = handles
        .into_iter()
        .filter_map(|w| {
            w.update(cx, |root, window, _| root.saved_window(window))
                .ok()
                .flatten()
        })
        .collect();
    // closing the last window keeps the list as it was
    if saved.is_empty() {
        return;
    }
    crate::state::update(cx, |state| state.windows = saved);
}

// the menu bar, with the open windows listed by title under Window
pub fn refresh_menu(cx: &mut App) {
    let titles: Vec<String> = root_windows(cx)
        .into_iter()
        .map(|w| {
            w.read(cx)
                .map(|root| root.title(cx))
                .unwrap_or_else(|_| "Neutronium".into())
        })
        .collect();
    let mut window_items = vec![
        MenuItem::action("Next Window", NextWindow),
        MenuItem::action("Previous Window", PreviousWindow),
    ];
    if !titles.is_empty() {
        window_items.push(MenuItem::separator());
    }
    for (ix, title) in titles.into_iter().enumerate() {
        window_items.push(MenuItem::action(title, ActivateWindow(ix)));
    }
    cx.set_menus(vec![
        Menu {
            name: "Neutronium".into(),
            items: vec![
                MenuItem::action("Settings...", OpenSettings),
                MenuItem::separator(),
                MenuItem::action("Quit Neutronium", Quit),
            ],
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Window", NewWindow),
                MenuItem::action("Open Folder or Workspace...", OpenFolder),
                MenuItem::action("Open Recent...", OpenRecent),
                MenuItem::separator(),
                MenuItem::action("Add Folder to Workspace...", AddFolderToWorkspace),
                MenuItem::action("Remove Folder from Workspace...", RemoveFolderFromWorkspace),
                MenuItem::action("Save Workspace As...", SaveWorkspaceAs),
                MenuItem::separator(),
                MenuItem::action("Close Window", CloseWindow),
            ],
        },
        Menu {
            name: "Window".into(),
            items: window_items,
        },
    ]);
}
