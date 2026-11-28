use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use git::{RepoStatus, Status};

// status of every changed file plus its parent directories up to `root`
pub type StatusMap = HashMap<PathBuf, Status>;

// parents inherit the strongest status of their children
pub fn propagate(repo: &RepoStatus, root: &Path) -> StatusMap {
    let mut map = StatusMap::new();
    for entry in &repo.entries {
        let Some(status) = entry.summary() else {
            continue;
        };
        let path = repo.absolute(entry);
        if !path.starts_with(root) {
            continue;
        }
        for ancestor in path.ancestors().skip(1) {
            if !ancestor.starts_with(root) {
                break;
            }
            let slot = map.entry(ancestor.to_path_buf()).or_insert(status);
            *slot = slot.strongest(status);
        }
        let slot = map.entry(path).or_insert(status);
        *slot = slot.strongest(status);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use git::{Change, StatusEntry};

    fn entry(path: &str, change: Change) -> StatusEntry {
        StatusEntry {
            path: path.into(),
            staged: None,
            unstaged: Some(change),
        }
    }

    fn repo(entries: Vec<StatusEntry>) -> RepoStatus {
        RepoStatus {
            workdir: "/w".into(),
            entries,
        }
    }

    #[test]
    fn parents_get_the_strongest_child() {
        let map = propagate(
            &repo(vec![
                entry("a/b/new.rs", Change::Untracked),
                entry("a/b/mod.rs", Change::Modified),
                entry("a/gone.rs", Change::Deleted),
                entry("c/x.rs", Change::Added),
            ]),
            Path::new("/w"),
        );
        assert_eq!(map[Path::new("/w/a/b")], Status::Modified);
        assert_eq!(map[Path::new("/w/a")], Status::Deleted);
        assert_eq!(map[Path::new("/w/c")], Status::Added);
        assert_eq!(map[Path::new("/w")], Status::Deleted);
        assert_eq!(map[Path::new("/w/a/b/new.rs")], Status::Untracked);
    }

    #[test]
    fn stops_at_the_root() {
        let map = propagate(
            &repo(vec![entry("a/b/x.rs", Change::Modified)]),
            Path::new("/w/a"),
        );
        assert!(map.contains_key(Path::new("/w/a")));
        assert!(!map.contains_key(Path::new("/w")));
    }

    #[test]
    fn conflicts_win() {
        let map = propagate(
            &repo(vec![
                entry("d/a", Change::Conflicted),
                entry("d/b", Change::Modified),
            ]),
            Path::new("/w"),
        );
        assert_eq!(map[Path::new("/w/d")], Status::Conflicted);
    }
}
