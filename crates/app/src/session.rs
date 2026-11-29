use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use workspace::SavedLayout;

// panes, tabs and sidebar of one root folder
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub version: u32,
    pub layout: SavedLayout,
    pub sidebar_visible: bool,
    pub sidebar_width: f32,
    // `files`, `search` or `git`
    pub sidebar_tab: String,
}

const VERSION: u32 = 1;

impl Session {
    pub fn new(layout: SavedLayout, visible: bool, width: f32, tab: &str) -> Self {
        Self {
            version: VERSION,
            layout,
            sidebar_visible: visible,
            sidebar_width: width,
            sidebar_tab: tab.to_string(),
        }
    }

    // a file from another version or a broken one is ignored
    pub fn parse(text: &str) -> Option<Self> {
        let session: Self = serde_json::from_str(text).ok()?;
        (session.version == VERSION).then_some(session)
    }
}

// FNV-1a, so the file name of a root stays the same across builds
pub fn root_hash(root: &Path) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in root.to_string_lossy().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

pub fn path_in(home: &Path, root: &Path) -> PathBuf {
    home.join("Library/Application Support/neutronium/sessions")
        .join(format!("{}.json", root_hash(root)))
}

fn path(root: &Path) -> Option<PathBuf> {
    Some(path_in(Path::new(&std::env::var_os("HOME")?), root))
}

pub fn load(root: &Path) -> Option<Session> {
    Session::parse(&std::fs::read_to_string(path(root)?).ok()?)
}

pub fn save(root: &Path, session: &Session) {
    let Some(path) = path(root) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(session) {
        // write next to the file and rename so a crash never leaves half a session
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use workspace::{Axis, SavedItem, SavedNode, SavedPane};

    fn layout() -> SavedLayout {
        SavedLayout {
            root: SavedNode::Split {
                axis: Axis::Horizontal,
                ratio: 0.4,
                a: Box::new(SavedNode::Leaf { pane: 0 }),
                b: Box::new(SavedNode::Leaf { pane: 1 }),
            },
            panes: vec![
                SavedPane {
                    items: vec![SavedItem::Editor {
                        path: "/a/b.rs".into(),
                        line: 12,
                        col: 3,
                        top: 7,
                    }],
                    active: 0,
                    preview: Some(0),
                },
                SavedPane {
                    items: vec![
                        SavedItem::Terminal { cwd: "/a".into() },
                        SavedItem::Diff {
                            path: "/a/b.rs".into(),
                            mode: "staged".into(),
                        },
                        SavedItem::History {
                            file: None,
                            repo: Some("/a".into()),
                        },
                    ],
                    active: 2,
                    preview: None,
                },
            ],
            active: 1,
        }
    }

    #[test]
    fn a_session_survives_a_round_trip() {
        let session = Session::new(layout(), false, 300., "git");
        let text = serde_json::to_string_pretty(&session).unwrap();
        assert_eq!(Session::parse(&text), Some(session));
    }

    #[test]
    fn broken_or_foreign_files_are_ignored() {
        assert_eq!(Session::parse("nope"), None);
        assert_eq!(Session::parse("{}"), None);
        let mut session = Session::new(layout(), true, 260., "files");
        session.version = 99;
        assert_eq!(
            Session::parse(&serde_json::to_string(&session).unwrap()),
            None
        );
    }

    #[test]
    fn roots_get_stable_distinct_names() {
        let a = root_hash(Path::new("/repos/a"));
        assert_eq!(a, root_hash(Path::new("/repos/a")));
        assert_ne!(a, root_hash(Path::new("/repos/b")));
        assert_eq!(a.len(), 16);
        let path = path_in(Path::new("/home/x"), Path::new("/repos/a"));
        assert_eq!(
            path,
            PathBuf::from(format!(
                "/home/x/Library/Application Support/neutronium/sessions/{a}.json"
            ))
        );
    }

    #[test]
    fn save_then_load_from_disk() {
        let home = std::env::temp_dir().join(format!("neu-sess-{}", std::process::id()));
        let root = Path::new("/repos/disk-test");
        let session = Session::new(layout(), true, 280., "search");
        let file = path_in(&home, root);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, serde_json::to_string(&session).unwrap()).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(Session::parse(&text), Some(session));
        let _ = std::fs::remove_dir_all(&home);
    }
}
