use std::path::{Path, PathBuf};

use git2::{Repository, StatusOptions};

// one kind of change of a file, in the index or in the working tree
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Added,
    Modified,
    Deleted,
    Renamed,
    Typechange,
    Untracked,
    Conflicted,
}

// summary used to color entries, ordered by severity
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    Untracked,
    Added,
    Modified,
    Deleted,
    Conflicted,
}

impl Status {
    // the stronger of the two, used when a directory inherits from its children
    pub fn strongest(self, other: Status) -> Status {
        self.max(other)
    }
}

impl From<Change> for Status {
    fn from(change: Change) -> Self {
        match change {
            Change::Untracked => Status::Untracked,
            Change::Added => Status::Added,
            Change::Modified | Change::Renamed | Change::Typechange => Status::Modified,
            Change::Deleted => Status::Deleted,
            Change::Conflicted => Status::Conflicted,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusEntry {
    // relative to the repository working directory
    pub path: PathBuf,
    pub staged: Option<Change>,
    pub unstaged: Option<Change>,
}

impl StatusEntry {
    pub fn from_bits(path: PathBuf, bits: git2::Status) -> Self {
        let staged = if bits.contains(git2::Status::INDEX_NEW) {
            Some(Change::Added)
        } else if bits.contains(git2::Status::INDEX_MODIFIED) {
            Some(Change::Modified)
        } else if bits.contains(git2::Status::INDEX_DELETED) {
            Some(Change::Deleted)
        } else if bits.contains(git2::Status::INDEX_RENAMED) {
            Some(Change::Renamed)
        } else if bits.contains(git2::Status::INDEX_TYPECHANGE) {
            Some(Change::Typechange)
        } else {
            None
        };
        let unstaged = if bits.contains(git2::Status::CONFLICTED) {
            Some(Change::Conflicted)
        } else if bits.contains(git2::Status::WT_NEW) {
            Some(Change::Untracked)
        } else if bits.contains(git2::Status::WT_MODIFIED) {
            Some(Change::Modified)
        } else if bits.contains(git2::Status::WT_DELETED) {
            Some(Change::Deleted)
        } else if bits.contains(git2::Status::WT_RENAMED) {
            Some(Change::Renamed)
        } else if bits.contains(git2::Status::WT_TYPECHANGE) {
            Some(Change::Typechange)
        } else {
            None
        };
        Self {
            path,
            staged,
            unstaged,
        }
    }

    // the most severe change, whichever side it is on
    pub fn summary(&self) -> Option<Status> {
        let staged = self.staged.map(Status::from);
        let unstaged = self.unstaged.map(Status::from);
        match (staged, unstaged) {
            (Some(a), Some(b)) => Some(a.strongest(b)),
            (a, b) => a.or(b),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoStatus {
    // absolute working directory of the repository
    pub workdir: PathBuf,
    pub entries: Vec<StatusEntry>,
}

impl RepoStatus {
    pub fn absolute(&self, entry: &StatusEntry) -> PathBuf {
        self.workdir.join(&entry.path)
    }
}

// the directory holding `.git` at or above `path`
pub fn find_repo_root(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

// status of the repository containing `dir`, ignored files left out, None outside a repository
pub fn read_status(dir: &Path) -> Option<RepoStatus> {
    let repo = Repository::discover(dir).ok()?;
    let workdir = std::fs::canonicalize(repo.workdir()?).ok()?;
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false)
        .renames_head_to_index(true);
    let statuses = repo.statuses(Some(&mut options)).ok()?;
    let entries = statuses
        .iter()
        .filter_map(|entry| {
            let path = PathBuf::from(entry.path()?);
            Some(StatusEntry::from_bits(path, entry.status()))
        })
        .filter(|entry| entry.summary().is_some())
        .collect();
    Some(RepoStatus { workdir, entries })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("neu-git-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::canonicalize(dir).unwrap()
    }

    #[test]
    fn maps_status_bits() {
        let entry = StatusEntry::from_bits("a".into(), git2::Status::INDEX_NEW);
        assert_eq!(entry.staged, Some(Change::Added));
        assert_eq!(entry.summary(), Some(Status::Added));
        let entry = StatusEntry::from_bits("a".into(), git2::Status::WT_NEW);
        assert_eq!(entry.summary(), Some(Status::Untracked));
        let both = git2::Status::INDEX_MODIFIED | git2::Status::WT_DELETED;
        assert_eq!(
            StatusEntry::from_bits("a".into(), both).summary(),
            Some(Status::Deleted)
        );
        let entry = StatusEntry::from_bits("a".into(), git2::Status::CONFLICTED);
        assert_eq!(entry.summary(), Some(Status::Conflicted));
        assert_eq!(
            StatusEntry::from_bits("a".into(), git2::Status::CURRENT).summary(),
            None
        );
    }

    #[test]
    fn severity_order() {
        assert!(Status::Conflicted > Status::Deleted);
        assert!(Status::Deleted > Status::Modified);
        assert!(Status::Modified > Status::Added);
        assert!(Status::Added > Status::Untracked);
    }

    #[test]
    fn reads_a_real_repository() {
        let dir = temp("status");
        let repo = Repository::init(&dir).unwrap();
        fs::write(dir.join("tracked.txt"), "one").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("tracked.txt")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("t", "t@t").unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
            .unwrap();
        fs::write(dir.join("tracked.txt"), "two").unwrap();
        fs::write(dir.join("new.txt"), "x").unwrap();
        fs::write(dir.join(".gitignore"), "skip.txt\n").unwrap();
        fs::write(dir.join("skip.txt"), "x").unwrap();

        let status = read_status(&dir).unwrap();
        assert_eq!(status.workdir, dir);
        let find = |name: &str| {
            status
                .entries
                .iter()
                .find(|e| e.path == Path::new(name))
                .and_then(StatusEntry::summary)
        };
        assert_eq!(find("tracked.txt"), Some(Status::Modified));
        assert_eq!(find("new.txt"), Some(Status::Untracked));
        assert_eq!(find("skip.txt"), None);
        assert_eq!(find_repo_root(&dir.join("sub/deeper")), Some(dir.clone()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_repository_means_no_status() {
        let dir = temp("none");
        // a bare temp dir may still sit inside a repository, only check the error path
        if find_repo_root(&dir).is_none() {
            assert!(read_status(&dir).is_none());
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
