use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use git2::{BranchType, ObjectType, Oid, Patch, Repository, StatusOptions};

use crate::{
    diff::{Hunk, diff_texts},
    status::{RepoStatus, StatusEntry},
};

// which two versions of a file a diff compares
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffMode {
    // index against the working tree
    Unstaged,
    // HEAD against the index
    Staged,
    // the first parent against the commit
    Commit(Oid),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub old: String,
    pub new: String,
    pub hunks: Vec<Hunk>,
    pub binary: bool,
    pub old_missing: bool,
    pub new_missing: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeadInfo {
    // None when HEAD is detached or the repository has no commit yet
    pub branch: Option<String>,
    pub oid: Option<Oid>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchInfo {
    pub name: String,
    pub remote: bool,
    pub current: bool,
    pub upstream: Option<String>,
    // commit time of the tip, to sort recent first
    pub time: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKind {
    Head,
    Local,
    Remote,
    Tag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefLabel {
    pub name: String,
    pub kind: RefKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    // A, M, D, R or T
    pub status: char,
    pub additions: usize,
    pub deletions: usize,
    pub binary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitDetail {
    pub oid: Oid,
    pub message: String,
    pub author: String,
    pub email: String,
    pub time: i64,
    // minutes east of UTC where the author was
    pub offset: i32,
    pub parents: Vec<Oid>,
    pub files: Vec<FileChange>,
}

pub struct Repo {
    repo: Repository,
    workdir: PathBuf,
}

// old and new content of a file, None when absent on that side
type BlobPair = (Option<Vec<u8>>, Option<Vec<u8>>);

const BINARY_PROBE: usize = 8000;

fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(BINARY_PROBE)].contains(&0)
}

impl Repo {
    pub fn discover(dir: &Path) -> Option<Self> {
        let repo = Repository::discover(dir).ok()?;
        let workdir = std::fs::canonicalize(repo.workdir()?).ok()?;
        Some(Self { repo, workdir })
    }

    pub fn workdir(&self) -> &Path {
        &self.workdir
    }

    pub fn status(&self) -> Option<RepoStatus> {
        let mut options = StatusOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .include_ignored(false)
            .renames_head_to_index(true);
        let statuses = self.repo.statuses(Some(&mut options)).ok()?;
        let entries = statuses
            .iter()
            .filter_map(|entry| {
                let path = PathBuf::from(entry.path()?);
                Some(StatusEntry::from_bits(path, entry.status()))
            })
            .filter(|entry| entry.summary().is_some())
            .collect();
        Some(RepoStatus {
            workdir: self.workdir.clone(),
            entries,
        })
    }

    pub fn head(&self) -> HeadInfo {
        let Ok(head) = self.repo.head() else {
            // an unborn branch still has a name
            let branch = self
                .repo
                .find_reference("HEAD")
                .ok()
                .and_then(|r| r.symbolic_target().map(str::to_string))
                .and_then(|t| t.strip_prefix("refs/heads/").map(str::to_string));
            return HeadInfo {
                branch,
                ..Default::default()
            };
        };
        let oid = head.target();
        let branch = head
            .is_branch()
            .then(|| head.shorthand().map(str::to_string))
            .flatten();
        let mut info = HeadInfo {
            branch: branch.clone(),
            oid,
            ..Default::default()
        };
        if let (Some(name), Some(local)) = (branch, oid)
            && let Ok(branch) = self.repo.find_branch(&name, BranchType::Local)
            && let Ok(upstream) = branch.upstream()
        {
            info.upstream = upstream.name().ok().flatten().map(str::to_string);
            if let Some(remote) = upstream.get().target()
                && let Ok((ahead, behind)) = self.repo.graph_ahead_behind(local, remote)
            {
                info.ahead = ahead;
                info.behind = behind;
            }
        }
        info
    }

    pub fn branches(&self) -> Vec<BranchInfo> {
        let mut out = Vec::new();
        let Ok(iter) = self.repo.branches(None) else {
            return out;
        };
        for (branch, kind) in iter.flatten() {
            let Ok(Some(name)) = branch.name() else {
                continue;
            };
            // the symbolic origin/HEAD is not a branch to switch to
            if name.ends_with("/HEAD") {
                continue;
            }
            let time = branch
                .get()
                .peel_to_commit()
                .map(|c| c.time().seconds())
                .unwrap_or(0);
            let upstream = branch
                .upstream()
                .ok()
                .and_then(|u| u.name().ok().flatten().map(str::to_string));
            out.push(BranchInfo {
                name: name.to_string(),
                remote: kind == BranchType::Remote,
                current: branch.is_head(),
                upstream,
                time,
            });
        }
        out
    }

    // branches, remote branches and tags by the commit they point at
    pub fn refs(&self) -> HashMap<Oid, Vec<RefLabel>> {
        let mut map: HashMap<Oid, Vec<RefLabel>> = HashMap::new();
        let head = self.repo.head().ok();
        let head_name = head
            .as_ref()
            .filter(|h| h.is_branch())
            .and_then(|h| h.name().map(str::to_string));
        if let Some(oid) = head.as_ref().and_then(|h| h.target()) {
            map.entry(oid).or_default().push(RefLabel {
                name: "HEAD".into(),
                kind: RefKind::Head,
            });
        }
        let Ok(refs) = self.repo.references() else {
            return map;
        };
        for reference in refs.flatten() {
            let Some(name) = reference.name() else {
                continue;
            };
            let (short, kind) = if let Some(s) = name.strip_prefix("refs/heads/") {
                (s, RefKind::Local)
            } else if let Some(s) = name.strip_prefix("refs/remotes/") {
                if s.ends_with("/HEAD") {
                    continue;
                }
                (s, RefKind::Remote)
            } else if let Some(s) = name.strip_prefix("refs/tags/") {
                (s, RefKind::Tag)
            } else {
                continue;
            };
            let Ok(commit) = reference.peel_to_commit() else {
                continue;
            };
            let kind = if head_name.as_deref() == Some(name) {
                RefKind::Head
            } else {
                kind
            };
            map.entry(commit.id()).or_default().push(RefLabel {
                name: short.to_string(),
                kind,
            });
        }
        map
    }

    fn blob_at(&self, tree: &git2::Tree, path: &Path) -> Option<Vec<u8>> {
        let entry = tree.get_path(path).ok()?;
        if entry.kind() != Some(ObjectType::Blob) {
            return None;
        }
        Some(self.repo.find_blob(entry.id()).ok()?.content().to_vec())
    }

    fn head_blob(&self, path: &Path) -> Option<Vec<u8>> {
        let tree = self.repo.head().ok()?.peel_to_tree().ok()?;
        self.blob_at(&tree, path)
    }

    fn index_blob(&self, path: &Path) -> Option<Vec<u8>> {
        // git2 panics on a path that is not relative to the workdir
        if path.is_absolute() {
            return None;
        }
        let mut index = self.repo.index().ok()?;
        // the index may have been rewritten by the git command line since it was loaded
        index.read(false).ok()?;
        let entry = index.get_path(path, 0)?;
        Some(self.repo.find_blob(entry.id).ok()?.content().to_vec())
    }

    // the staged text of a file, None when it is not in the index or not text
    pub fn index_text(&self, path: &Path) -> Option<String> {
        let bytes = self.index_blob(path)?;
        (!is_binary(&bytes)).then(|| String::from_utf8_lossy(&bytes).into_owned())
    }

    fn commit_blobs(&self, oid: Oid, path: &Path) -> Result<BlobPair, String> {
        let commit = self
            .repo
            .find_commit(oid)
            .map_err(|e| e.message().to_string())?;
        let new = self.blob_at(&commit.tree().map_err(|e| e.message().to_string())?, path);
        let old = match commit.parent(0) {
            Ok(parent) => {
                let tree = parent.tree().map_err(|e| e.message().to_string())?;
                self.blob_at(&tree, path)
            }
            Err(_) => None,
        };
        Ok((old, new))
    }

    // both versions of a file and the hunks between them, `path` is relative to the workdir
    pub fn diff_file(&self, path: &Path, mode: DiffMode) -> Result<FileDiff, String> {
        let (old, new) = match mode {
            DiffMode::Unstaged => (
                self.index_blob(path),
                std::fs::read(self.workdir.join(path)).ok(),
            ),
            DiffMode::Staged => (self.head_blob(path), self.index_blob(path)),
            DiffMode::Commit(oid) => self.commit_blobs(oid, path)?,
        };
        let (old_missing, new_missing) = (old.is_none(), new.is_none());
        let old = old.unwrap_or_default();
        let new = new.unwrap_or_default();
        if is_binary(&old) || is_binary(&new) {
            return Ok(FileDiff {
                binary: true,
                old_missing,
                new_missing,
                ..Default::default()
            });
        }
        let old = String::from_utf8_lossy(&old).into_owned();
        let new = String::from_utf8_lossy(&new).into_owned();
        let hunks = diff_texts(&old, &new);
        Ok(FileDiff {
            old,
            new,
            hunks,
            binary: false,
            old_missing,
            new_missing,
        })
    }

    pub fn commit_detail(&self, oid: Oid) -> Result<CommitDetail, String> {
        let err = |e: git2::Error| e.message().to_string();
        let commit = self.repo.find_commit(oid).map_err(err)?;
        let tree = commit.tree().map_err(err)?;
        let parent_tree = commit.parent(0).ok().and_then(|p| p.tree().ok());
        let diff = self
            .repo
            .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)
            .map_err(err)?;
        let mut files = Vec::new();
        for (ix, delta) in diff.deltas().enumerate() {
            let path = delta
                .new_file()
                .path()
                .or_else(|| delta.old_file().path())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let status = match delta.status() {
                git2::Delta::Added => 'A',
                git2::Delta::Deleted => 'D',
                git2::Delta::Renamed => 'R',
                git2::Delta::Typechange => 'T',
                _ => 'M',
            };
            let binary = delta.flags().is_binary();
            // computing stats of a huge commit would take long for little value
            let (additions, deletions) = if ix < 400 && !binary {
                Patch::from_diff(&diff, ix)
                    .ok()
                    .flatten()
                    .and_then(|p| p.line_stats().ok())
                    .map_or((0, 0), |(_, a, d)| (a, d))
            } else {
                (0, 0)
            };
            files.push(FileChange {
                path,
                status,
                additions,
                deletions,
                binary,
            });
        }
        let author = commit.author();
        Ok(CommitDetail {
            oid,
            message: commit.message().unwrap_or_default().trim_end().to_string(),
            author: author.name().unwrap_or_default().to_string(),
            email: author.email().unwrap_or_default().to_string(),
            time: author.when().seconds(),
            offset: author.when().offset_minutes(),
            parents: commit.parent_ids().collect(),
            files,
        })
    }
}
