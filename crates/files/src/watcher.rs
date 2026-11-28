use std::path::{Path, PathBuf};

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

// recursive FSEvents watch on the root, changed paths arrive on the receiver
pub struct Watcher {
    _inner: RecommendedWatcher,
}

pub fn watch(root: &Path) -> notify::Result<(Watcher, UnboundedReceiver<Vec<PathBuf>>)> {
    let (tx, rx) = unbounded();
    let mut inner = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        if matches!(event.kind, EventKind::Access(_)) || event.paths.is_empty() {
            return;
        }
        let _ = tx.unbounded_send(event.paths);
    })?;
    inner.watch(root, RecursiveMode::Recursive)?;
    Ok((Watcher { _inner: inner }, rx))
}

// paths inside `.git` matter only when they move the index, HEAD or refs
pub fn is_relevant_git_path(path: &Path) -> bool {
    let Some(rel) = path
        .components()
        .position(|c| c.as_os_str() == ".git")
        .map(|ix| path.components().skip(ix + 1).collect::<PathBuf>())
    else {
        return true;
    };
    let name = rel.to_string_lossy();
    if name.ends_with(".lock") {
        return false;
    }
    matches!(name.as_ref(), "index" | "HEAD" | "packed-refs") || name.starts_with("refs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_internals_are_filtered() {
        assert!(is_relevant_git_path(Path::new("/r/src/a.rs")));
        assert!(is_relevant_git_path(Path::new("/r/.git/index")));
        assert!(is_relevant_git_path(Path::new("/r/.git/HEAD")));
        assert!(is_relevant_git_path(Path::new("/r/.git/refs/heads/main")));
        assert!(!is_relevant_git_path(Path::new("/r/.git/index.lock")));
        assert!(!is_relevant_git_path(Path::new("/r/.git/objects/ab/cdef")));
        assert!(!is_relevant_git_path(Path::new("/r/.git/FETCH_HEAD")));
    }
}
