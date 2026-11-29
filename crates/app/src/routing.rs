// which window an `neu` request belongs to, decided on plain data so it can be tested
use std::path::{Path, PathBuf};

use crate::windows::{WindowTarget, workspace_arg};

// what the router knows about an open window
#[derive(Clone, Debug, Default)]
pub struct WindowInfo {
    pub roots: Vec<PathBuf>,
    pub workspace_file: Option<PathBuf>,
    // the window holds the terminal the request came from
    pub has_origin: bool,
    pub active: bool,
}

#[derive(Debug, PartialEq)]
pub enum Decision {
    // index into the windows given
    Window(usize),
    // nothing fits, open a window like this one
    New(WindowTarget),
    Error(String),
}

pub fn decide(windows: &[WindowInfo], paths: &[PathBuf], add: bool) -> Decision {
    let origin = windows.iter().position(|w| w.has_origin);
    let active = windows.iter().position(|w| w.active);
    let recent = active.or(if windows.is_empty() { None } else { Some(0) });

    if let Some(file) = workspace_arg(paths.iter().map(PathBuf::as_path)) {
        let file = roots::canonical(file);
        return match windows
            .iter()
            .position(|w| w.workspace_file.as_deref() == Some(file.as_path()))
        {
            Some(ix) => Decision::Window(ix),
            None => match WindowTarget::from_workspace_file(&file) {
                Ok(target) => Decision::New(target),
                Err(err) => Decision::Error(err),
            },
        };
    }

    let dirs: Vec<PathBuf> = paths
        .iter()
        .filter(|p| p.is_dir())
        .map(|p| roots::canonical(p))
        .collect();
    if add {
        if dirs.is_empty() {
            return Decision::Error("--add needs a folder".into());
        }
        return match origin.or(recent) {
            Some(ix) => Decision::Window(ix),
            None => Decision::New(WindowTarget::folders(dirs)),
        };
    }
    if !dirs.is_empty() {
        // the window showing these folders, else a window of their own
        let shows = windows
            .iter()
            .position(|w| dirs.iter().all(|d| w.roots.contains(d)));
        return match shows {
            Some(ix) => Decision::Window(ix),
            None => Decision::New(WindowTarget::folders(dirs)),
        };
    }

    let first = paths.first();
    let by_path = first.and_then(|path| {
        windows
            .iter()
            .position(|w| roots::root_for(&w.roots, Path::new(path)).is_some())
    });
    match origin.or(by_path).or(recent) {
        Some(ix) => Decision::Window(ix),
        None => Decision::New(WindowTarget::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(roots: &[&str]) -> WindowInfo {
        WindowInfo {
            roots: roots.iter().map(PathBuf::from).collect(),
            ..WindowInfo::default()
        }
    }

    fn path(p: &str) -> PathBuf {
        PathBuf::from(p)
    }

    #[test]
    fn files_go_to_the_window_whose_roots_hold_them() {
        let mut windows = vec![window(&["/a"]), window(&["/b", "/c"])];
        windows[0].active = true;
        // the multi root window owns /c
        assert_eq!(
            decide(&windows, &[path("/c/src/x.rs")], false),
            Decision::Window(1)
        );
        assert_eq!(
            decide(&windows, &[path("/a/x.rs")], false),
            Decision::Window(0)
        );
        // outside every root: the active window
        windows[1].active = true;
        windows[0].active = false;
        assert_eq!(
            decide(&windows, &[path("/elsewhere/x.rs")], false),
            Decision::Window(1)
        );
    }

    #[test]
    fn the_origin_window_wins_for_files() {
        let mut windows = vec![window(&["/a"]), window(&["/b"])];
        windows[1].has_origin = true;
        assert_eq!(
            decide(&windows, &[path("/a/x.rs")], false),
            Decision::Window(1)
        );
    }

    #[test]
    fn no_window_means_a_new_one() {
        assert_eq!(
            decide(&[], &[path("/a/x.rs")], false),
            Decision::New(WindowTarget::default())
        );
    }

    #[test]
    fn folders_focus_their_window_or_open_one() {
        let dir = std::env::temp_dir().join(format!("neu-route-{}", std::process::id()));
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let (a, b) = (roots::canonical(&a), roots::canonical(&b));
        let windows = vec![
            WindowInfo {
                roots: vec![a.clone(), b.clone()],
                active: true,
                ..WindowInfo::default()
            },
            WindowInfo {
                roots: vec![PathBuf::from("/other")],
                ..WindowInfo::default()
            },
        ];
        // a root of the multi root window is that window
        assert_eq!(
            decide(&windows, std::slice::from_ref(&b), false),
            Decision::Window(0)
        );
        assert_eq!(
            decide(&windows, &[a.clone(), b.clone()], false),
            Decision::Window(0)
        );
        // a folder nobody shows gets a window, even from a terminal
        let mut with_origin = windows.clone();
        with_origin[1].has_origin = true;
        let c = dir.join("c");
        std::fs::create_dir_all(&c).unwrap();
        let c = roots::canonical(&c);
        assert_eq!(
            decide(&with_origin, std::slice::from_ref(&c), false),
            Decision::New(WindowTarget::folder(c))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_goes_to_the_origin_then_the_active_window() {
        let dir = std::env::temp_dir().join(format!("neu-route-add-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut windows = vec![window(&["/a"]), window(&["/b"])];
        windows[0].active = true;
        assert_eq!(
            decide(&windows, std::slice::from_ref(&dir), true),
            Decision::Window(0)
        );
        windows[1].has_origin = true;
        assert_eq!(
            decide(&windows, std::slice::from_ref(&dir), true),
            Decision::Window(1)
        );
        assert!(matches!(
            decide(&windows, &[path("/a/file.rs")], true),
            Decision::Error(_)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_files_match_by_file() {
        let dir = std::env::temp_dir().join(format!("neu-route-ws-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("app")).unwrap();
        let file = dir.join("x.neutronium-workspace");
        std::fs::write(&file, "folders = [{ path = \"app\" }]\n").unwrap();
        let file = roots::canonical(&file);
        let open = WindowInfo {
            workspace_file: Some(file.clone()),
            ..WindowInfo::default()
        };
        assert_eq!(
            decide(&[window(&["/a"]), open], std::slice::from_ref(&file), false),
            Decision::Window(1)
        );
        match decide(&[window(&["/a"])], std::slice::from_ref(&file), false) {
            Decision::New(target) => {
                assert_eq!(target.workspace_file, Some(file));
                assert_eq!(target.roots, [roots::canonical(&dir.join("app"))]);
            }
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
