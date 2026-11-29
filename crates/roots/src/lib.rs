mod workspace_file;

use std::path::{Path, PathBuf};

pub use workspace_file::{EXTENSION, WorkspaceFile, is_workspace_file, parse, serialize};

// symlinks and `..` resolved when the path exists
pub fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

// adds a folder unless its canonical path is already there, true when it was added
pub fn add(roots: &mut Vec<PathBuf>, path: &Path) -> bool {
    let path = canonical(path);
    if roots.contains(&path) {
        return false;
    }
    roots.push(path);
    true
}

// true when the folder was one of the roots
pub fn remove(roots: &mut Vec<PathBuf>, path: &Path) -> bool {
    let before = roots.len();
    roots.retain(|r| r != path);
    roots.len() != before
}

// the same list without duplicates, canonical and in the original order
pub fn dedup(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for path in paths {
        add(&mut roots, &path);
    }
    roots
}

// index of the deepest root holding the path
pub fn index_for(roots: &[PathBuf], path: &Path) -> Option<usize> {
    roots
        .iter()
        .enumerate()
        .filter(|(_, root)| path.starts_with(root))
        .max_by_key(|(_, root)| root.components().count())
        .map(|(ix, _)| ix)
}

// the deepest root holding the path, so nested roots win over their parents
pub fn root_for<'a>(roots: &'a [PathBuf], path: &Path) -> Option<&'a Path> {
    index_for(roots, path).map(|ix| roots[ix].as_path())
}

pub fn folder_name(root: &Path) -> String {
    root.file_name().map_or_else(
        || root.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

// workspace file name, else the root name, else `first + n` for several roots
pub fn title(roots: &[PathBuf], workspace_file: Option<&Path>) -> Option<String> {
    if let Some(file) = workspace_file {
        let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned());
        if let Some(stem) = stem.filter(|s| !s.is_empty()) {
            return Some(stem);
        }
    }
    let first = roots.first()?;
    Some(match roots.len() {
        1 => folder_name(first),
        n => format!("{} + {}", folder_name(first), n - 1),
    })
}

// the path with the home folder written as `~`
pub fn abbreviate_home(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

// what the title bar shows: the workspace name, the root path, or `root path + n` for several
pub fn title_path(
    roots: &[PathBuf],
    workspace_file: Option<&Path>,
    home: Option<&Path>,
) -> Option<String> {
    if workspace_file.is_some() {
        return title(roots, workspace_file);
    }
    let first = abbreviate_home(roots.first()?, home);
    Some(match roots.len() {
        1 => first,
        n => format!("{first} + {}", n - 1),
    })
}

// the path parts of a file below its root, or the folder and file name when no root holds it
pub fn breadcrumb(path: &Path, roots: &[PathBuf]) -> Vec<String> {
    let parts = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect()
    };
    if let Some(rel) = root_for(roots, path).and_then(|root| path.strip_prefix(root).ok()) {
        return parts(rel);
    }
    let all = parts(path);
    let skip = all.len().saturating_sub(2);
    all[skip..].to_vec()
}

// what a window's session is stored under: the workspace file, else the set of roots.
// A single root keeps its own path, so sessions written before multi root still load
pub fn session_key(roots: &[PathBuf], workspace_file: Option<&Path>) -> Option<PathBuf> {
    if let Some(file) = workspace_file {
        return Some(PathBuf::from(format!("workspace:{}", file.display())));
    }
    match roots {
        [] => None,
        [one] => Some(one.clone()),
        many => {
            let mut sorted: Vec<String> = many.iter().map(|r| r.display().to_string()).collect();
            sorted.sort();
            Some(PathBuf::from(format!("roots:{}", sorted.join("\n"))))
        }
    }
}

// the same window again: equal workspace file, else equal set of roots
pub fn same_workspace(a: (&[PathBuf], Option<&Path>), b: (&[PathBuf], Option<&Path>)) -> bool {
    match (a.1, b.1) {
        (Some(x), Some(y)) => x == y,
        (None, None) => {
            let sorted = |roots: &[PathBuf]| {
                let mut v = roots.to_vec();
                v.sort();
                v
            };
            !a.0.is_empty() && sorted(a.0) == sorted(b.0)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_abbreviated_and_split() {
        let home = Path::new("/Users/me");
        assert_eq!(
            abbreviate_home(Path::new("/Users/me/dev/x"), Some(home)),
            "~/dev/x"
        );
        assert_eq!(abbreviate_home(Path::new("/Users/me"), Some(home)), "~");
        assert_eq!(
            abbreviate_home(Path::new("/Users/meow"), Some(home)),
            "/Users/meow"
        );
        assert_eq!(abbreviate_home(Path::new("/opt/x"), None), "/opt/x");
        let roots = vec![
            PathBuf::from("/Users/me/dev/x"),
            PathBuf::from("/Users/me/dev/y"),
        ];
        assert_eq!(
            title_path(&roots[..1], None, Some(home)).unwrap(),
            "~/dev/x"
        );
        assert_eq!(title_path(&roots, None, Some(home)).unwrap(), "~/dev/x + 1");
        let file = Path::new("/Users/me/work.neutronium");
        assert_eq!(title_path(&roots, Some(file), Some(home)).unwrap(), "work");
        assert_eq!(title_path(&[], None, Some(home)), None);
        assert_eq!(
            breadcrumb(Path::new("/Users/me/dev/x/src/term/osc.rs"), &roots),
            ["src", "term", "osc.rs"]
        );
        assert_eq!(
            breadcrumb(Path::new("/tmp/a/b/c.txt"), &roots),
            ["b", "c.txt"]
        );
        assert_eq!(breadcrumb(Path::new("c.txt"), &[]), ["c.txt"]);
    }

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn deepest_root_wins() {
        let roots = paths(&["/w", "/w/sub", "/other"]);
        assert_eq!(
            root_for(&roots, Path::new("/w/a.rs")),
            Some(Path::new("/w"))
        );
        assert_eq!(
            root_for(&roots, Path::new("/w/sub/a.rs")),
            Some(Path::new("/w/sub"))
        );
        assert_eq!(
            root_for(&roots, Path::new("/w/subx/a.rs")),
            Some(Path::new("/w"))
        );
        assert_eq!(root_for(&roots, Path::new("/elsewhere/a.rs")), None);
        assert_eq!(index_for(&roots, Path::new("/other/x")), Some(2));
    }

    #[test]
    fn add_dedups_by_canonical_path() {
        let dir = std::env::temp_dir().join(format!("neu-roots-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a")).unwrap();
        let dir = canonical(&dir);
        let mut roots = Vec::new();
        assert!(add(&mut roots, &dir.join("a")));
        assert!(!add(&mut roots, &dir.join("a/../a")));
        assert!(!add(&mut roots, &dir.join("./a")));
        assert_eq!(roots, [dir.join("a")]);
        assert!(remove(&mut roots, &dir.join("a")));
        assert!(!remove(&mut roots, &dir.join("a")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn titles() {
        assert_eq!(title(&[], None), None);
        assert_eq!(title(&paths(&["/a/app"]), None).as_deref(), Some("app"));
        assert_eq!(
            title(&paths(&["/a/app", "/b/lib", "/c/x"]), None).as_deref(),
            Some("app + 2")
        );
        assert_eq!(
            title(
                &paths(&["/a/app"]),
                Some(Path::new("/w/team.neutronium-workspace"))
            )
            .as_deref(),
            Some("team")
        );
    }

    #[test]
    fn session_keys() {
        assert_eq!(session_key(&[], None), None);
        // a single root keeps the key sessions had before multi root
        assert_eq!(
            session_key(&paths(&["/a"]), None),
            Some(PathBuf::from("/a"))
        );
        let ab = session_key(&paths(&["/a", "/b"]), None);
        assert_eq!(ab, session_key(&paths(&["/b", "/a"]), None));
        assert_ne!(ab, session_key(&paths(&["/a"]), None));
        let ws = session_key(
            &paths(&["/a"]),
            Some(Path::new("/w/x.neutronium-workspace")),
        );
        assert_ne!(ws, session_key(&paths(&["/a"]), None));
    }

    #[test]
    fn same_window_checks() {
        let a = paths(&["/a", "/b"]);
        let b = paths(&["/b", "/a"]);
        assert!(same_workspace((&a, None), (&b, None)));
        assert!(!same_workspace((&a, None), (&paths(&["/a"]), None)));
        assert!(!same_workspace((&[], None), (&[], None)));
        let f = Path::new("/w/x.neutronium-workspace");
        assert!(same_workspace((&a, Some(f)), (&paths(&["/z"]), Some(f))));
        assert!(!same_workspace((&a, Some(f)), (&a, None)));
    }
}
