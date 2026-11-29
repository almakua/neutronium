use std::path::{Path, PathBuf};

use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use theme::SidebarPosition;

// small bits of UI state kept between launches
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub last_root: Option<PathBuf>,
    pub hide_ignored: bool,
    pub sidebar_width: f32,
    pub sidebar_visible: bool,
    // set once the user toggles it, then it overrides config.toml
    pub sidebar_position: Option<SidebarPosition>,
    // most recent first, for the file finder and the command palette
    pub recent_files: Vec<PathBuf>,
    pub recent_commands: Vec<String>,
    // labels of the tasks run last, most recent first
    pub recent_tasks: Vec<String>,
}

pub const MAX_RECENT: usize = 30;

// moves `item` to the front, dropping duplicates and anything past the cap
pub fn push_recent<T: PartialEq>(list: &mut Vec<T>, item: T) {
    list.retain(|x| *x != item);
    list.insert(0, item);
    list.truncate(MAX_RECENT);
}

impl Default for State {
    fn default() -> Self {
        Self {
            last_root: None,
            hide_ignored: false,
            sidebar_width: 260.,
            sidebar_visible: true,
            sidebar_position: None,
            recent_files: Vec::new(),
            recent_commands: Vec::new(),
            recent_tasks: Vec::new(),
        }
    }
}

impl Global for State {}

pub const MIN_SIDEBAR: f32 = 160.;
pub const MAX_SIDEBAR: f32 = 640.;

impl State {
    pub fn path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join("Library/Application Support/neutronium/state.json"))
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    // a broken file falls back to defaults, the width is kept in a sane range
    pub fn parse(text: &str) -> Self {
        let mut state: Self = serde_json::from_str(text).unwrap_or_default();
        state.sidebar_width = state.sidebar_width.clamp(MIN_SIDEBAR, MAX_SIDEBAR);
        state
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, text);
        }
    }
}

// changes the shared state and writes it out
pub fn update(cx: &mut App, change: impl FnOnce(&mut State)) {
    if !cx.has_global::<State>() {
        cx.set_global(State::default());
    }
    let state = cx.global_mut::<State>();
    change(state);
    state.save();
}

// the saved choice wins over the config file
pub fn sidebar_position(state: &State, config: SidebarPosition) -> SidebarPosition {
    state.sidebar_position.unwrap_or(config)
}

pub fn current(cx: &App) -> State {
    cx.try_global::<State>().cloned().unwrap_or_default()
}

// the repository around a file, else the folder holding it
pub fn root_for_file(file: &Path) -> Option<PathBuf> {
    let dir = file.parent()?;
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    Some(git::find_repo_root(&dir).unwrap_or(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_partial_files() {
        let state = State::parse("{\"hide_ignored\": true}");
        assert!(state.hide_ignored && state.sidebar_visible);
        assert_eq!(state.sidebar_width, 260.);
        assert_eq!(State::parse("nope"), State::default());
    }

    #[test]
    fn width_is_clamped() {
        assert_eq!(
            State::parse("{\"sidebar_width\": 5}").sidebar_width,
            MIN_SIDEBAR
        );
        assert_eq!(
            State::parse("{\"sidebar_width\": 9999}").sidebar_width,
            MAX_SIDEBAR
        );
    }

    #[test]
    fn position_overrides_config_once_set() {
        let unset = State::parse("{}");
        assert_eq!(unset.sidebar_position, None);
        assert_eq!(
            sidebar_position(&unset, SidebarPosition::Right),
            SidebarPosition::Right
        );
        let saved = State::parse("{\"sidebar_position\": \"left\"}");
        assert_eq!(
            sidebar_position(&saved, SidebarPosition::Right),
            SidebarPosition::Left
        );
    }

    #[test]
    fn recent_lists_keep_order_and_cap() {
        let mut list = vec!["a".to_string(), "b".to_string()];
        push_recent(&mut list, "b".to_string());
        assert_eq!(list, ["b", "a"]);
        for n in 0..50 {
            push_recent(&mut list, n.to_string());
        }
        assert_eq!(list.len(), MAX_RECENT);
        assert_eq!(list[0], "49");
    }

    #[test]
    fn roundtrip() {
        let state = State {
            last_root: Some("/a/b".into()),
            hide_ignored: true,
            sidebar_width: 300.,
            sidebar_visible: false,
            sidebar_position: Some(SidebarPosition::Right),
            recent_files: vec!["/a/x.rs".into()],
            recent_commands: vec!["app::Quit".into()],
            recent_tasks: vec!["cargo test".into()],
        };
        let text = serde_json::to_string(&state).unwrap();
        assert_eq!(State::parse(&text), state);
    }

    #[test]
    fn file_root_is_its_folder_outside_a_repo() {
        let dir = std::env::temp_dir().join(format!("neu-state-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        let root = root_for_file(&file).unwrap();
        // inside a repository the root is the repository, else the folder
        assert!(std::fs::canonicalize(&dir).unwrap().starts_with(&root));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
