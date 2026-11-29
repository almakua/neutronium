use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use futures::{StreamExt, channel::mpsc::unbounded};
use git::{Change, HeadInfo, RepoStatus};
use gpui::{App, AppContext, Context, EventEmitter, SharedString, Task};
use theme::Config;

const AUTO_FETCH: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    // relative to the repository
    pub path: PathBuf,
    pub name: String,
    pub dir: String,
    pub change: Change,
}

impl Entry {
    fn new(path: &Path, change: Change) -> Self {
        Self {
            path: path.to_path_buf(),
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            dir: path
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            change,
        }
    }
}

// the status of a repository split into the sections of the panel
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sections {
    pub conflicts: Vec<Entry>,
    pub staged: Vec<Entry>,
    pub changes: Vec<Entry>,
}

impl Sections {
    // files that differ from HEAD, as (modified or deleted, added or untracked)
    pub fn counts(&self) -> (usize, usize) {
        let (mut modified, mut added) = (Vec::new(), Vec::new());
        for entry in self
            .conflicts
            .iter()
            .chain(&self.staged)
            .chain(&self.changes)
        {
            match entry.change {
                Change::Added | Change::Untracked => added.push(&entry.path),
                _ => modified.push(&entry.path),
            }
        }
        for list in [&mut modified, &mut added] {
            list.sort();
            list.dedup();
        }
        (modified.len(), added.len())
    }
}

pub fn sections(status: &RepoStatus) -> Sections {
    let mut out = Sections::default();
    for entry in &status.entries {
        if entry.unstaged == Some(Change::Conflicted) {
            out.conflicts
                .push(Entry::new(&entry.path, Change::Conflicted));
            continue;
        }
        if let Some(change) = entry.staged {
            out.staged.push(Entry::new(&entry.path, change));
        }
        if let Some(change) = entry.unstaged {
            out.changes.push(Entry::new(&entry.path, change));
        }
    }
    for list in [&mut out.conflicts, &mut out.staged, &mut out.changes] {
        list.sort_by(|a, b| a.path.cmp(&b.path));
    }
    out
}

#[derive(Clone, Debug)]
pub struct Notice {
    pub text: SharedString,
    pub error: bool,
}

pub enum GitEvent {
    // status, HEAD or refs were read again
    Changed,
}

impl EventEmitter<GitEvent> for GitModel {}

// the repository of a window: status, HEAD, running operations and messages
pub struct GitModel {
    root: PathBuf,
    workdir: Option<PathBuf>,
    pub sections: Arc<Sections>,
    pub head: HeadInfo,
    pub has_remote: bool,
    // bumped on every refresh, views reload when it moves
    pub revision: u64,
    // what the running operation is called and the last line it reported
    pub busy: Option<SharedString>,
    pub progress: Option<SharedString>,
    pub notice: Option<Notice>,
    // the last commit failure, shown in the commit box
    pub commit_error: Option<SharedString>,
    pub window_active: bool,
    refreshing: bool,
    refresh_again: bool,
    _auto_fetch: Option<Task<()>>,
}

impl GitModel {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            root,
            workdir: None,
            sections: Arc::default(),
            head: HeadInfo::default(),
            has_remote: false,
            revision: 0,
            busy: None,
            progress: None,
            notice: None,
            commit_error: None,
            window_active: true,
            refreshing: false,
            refresh_again: false,
            _auto_fetch: None,
        };
        this.refresh(cx);
        this._auto_fetch = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AUTO_FETCH).await;
                let alive = this.update(cx, |this, cx| this.auto_fetch(cx));
                if alive.is_err() {
                    return;
                }
            }
        }));
        this
    }

    pub fn workdir(&self) -> Option<&Path> {
        self.workdir.as_deref()
    }

    pub fn is_repo(&self) -> bool {
        self.workdir.is_some()
    }

    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    pub fn staged_count(&self) -> usize {
        self.sections.staged.len()
    }

    // reads the status, HEAD and ahead/behind on a background thread
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            self.refresh_again = true;
            return;
        }
        self.refreshing = true;
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let dir = root.clone();
                let read = cx
                    .background_spawn(async move {
                        let repo = git::Repo::discover(&dir)?;
                        let status = repo.status()?;
                        let remote = git::run(repo.workdir(), &["remote"], None)
                            .map(|out| !out.trim().is_empty())
                            .unwrap_or(false);
                        Some((repo.workdir().to_path_buf(), status, repo.head(), remote))
                    })
                    .await;
                // keep runs apart when files change in bursts
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let again = this.update(cx, |this, cx| {
                    let (workdir, sections_new, head, remote) = match read {
                        Some((workdir, status, head, remote)) => {
                            (Some(workdir), sections(&status), head, remote)
                        }
                        None => (None, Sections::default(), HeadInfo::default(), false),
                    };
                    this.workdir = workdir;
                    this.sections = Arc::new(sections_new);
                    this.head = head;
                    this.has_remote = remote;
                    this.revision += 1;
                    cx.emit(GitEvent::Changed);
                    cx.notify();
                    std::mem::take(&mut this.refresh_again)
                });
                if !matches!(again, Ok(true)) {
                    this.update(cx, |this, _| this.refreshing = false).ok();
                    return;
                }
            }
        })
        .detach();
    }

    // commits the staged changes, `done` runs after a successful commit
    pub fn commit(
        &mut self,
        message: String,
        amend: bool,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(workdir) = self.workdir.clone() else {
            return;
        };
        self.commit_error = None;
        self.busy = Some("Committing".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { git::commit(&workdir, &message, amend) })
                .await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(_) => done(this, cx),
                    Err(err) => this.commit_error = Some(err.into()),
                }
                this.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn dismiss_notice(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        cx.notify();
    }

    pub fn show_error(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.notice = Some(Notice {
            text: text.into(),
            error: true,
        });
        cx.notify();
    }

    // runs a quick write operation on a background thread, then refreshes
    pub fn run(
        &mut self,
        label: &str,
        op: impl FnOnce(PathBuf) -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.run_then(label, op, |_, _| {}, cx);
    }

    pub fn run_then(
        &mut self,
        label: &str,
        op: impl FnOnce(PathBuf) -> Result<(), String> + Send + 'static,
        then: impl FnOnce(bool, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(workdir) = self.workdir.clone() else {
            return;
        };
        self.notice = None;
        self.busy = Some(label.to_string().into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { op(workdir) }).await;
            let ok = result.is_ok();
            this.update(cx, |this, cx| {
                this.busy = None;
                this.progress = None;
                if let Err(err) = result {
                    this.show_error(err, cx);
                }
                this.refresh(cx);
                cx.notify();
            })
            .ok();
            cx.update(|cx| then(ok, cx)).ok();
        })
        .detach();
    }

    // a network operation that reports progress lines while it runs
    pub fn run_network(
        &mut self,
        label: &str,
        op: impl FnOnce(PathBuf, &mut dyn FnMut(&str)) -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(workdir) = self.workdir.clone() else {
            return;
        };
        if self.busy.is_some() {
            return;
        }
        self.notice = None;
        self.busy = Some(label.to_string().into());
        cx.notify();
        let (tx, mut rx) = unbounded::<String>();
        cx.spawn(async move |this, cx| {
            let work = cx.background_spawn(async move {
                op(workdir, &mut |line| {
                    let _ = tx.unbounded_send(line.to_string());
                })
            });
            let reader = this.clone();
            let mut forward = cx.spawn(async move |cx| {
                while let Some(line) = rx.next().await {
                    let sent = reader.update(cx, |this, cx| {
                        this.progress = Some(line.into());
                        cx.notify();
                    });
                    if sent.is_err() {
                        break;
                    }
                }
            });
            let result = work.await;
            // the sender is gone with the work, let the reader drain what is left
            (&mut forward).await;
            this.update(cx, |this, cx| {
                this.busy = None;
                this.progress = None;
                match result {
                    Ok(()) => {}
                    Err(err) => this.show_error(err, cx),
                }
                this.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn fetch(&mut self, cx: &mut Context<Self>) {
        self.run_network("Fetching", |dir, progress| git::fetch(&dir, progress), cx);
    }

    pub fn pull(&mut self, cx: &mut Context<Self>) {
        self.run_network("Pulling", |dir, progress| git::pull(&dir, progress), cx);
    }

    pub fn push(&mut self, cx: &mut Context<Self>) {
        let branch = self.head.branch.clone().unwrap_or_default();
        let has_upstream = self.head.upstream.is_some();
        if branch.is_empty() {
            self.show_error("Cannot push a detached HEAD", cx);
            return;
        }
        self.run_network(
            "Pushing",
            move |dir, progress| git::push(&dir, &branch, has_upstream, progress),
            cx,
        );
    }

    // fetch, then pull when behind, for the status bar sync button
    pub fn sync(&mut self, cx: &mut Context<Self>) {
        if self.head.behind > 0 {
            self.pull(cx);
        } else if self.head.ahead > 0 || self.head.upstream.is_none() {
            self.push(cx);
        } else {
            self.fetch(cx);
        }
    }

    fn auto_fetch(&mut self, cx: &mut Context<Self>) {
        let enabled = cx
            .try_global::<Config>()
            .is_none_or(|config| config.git_auto_fetch);
        if !enabled || !self.window_active || self.busy.is_some() || !self.has_remote {
            return;
        }
        let Some(workdir) = self.workdir.clone() else {
            return;
        };
        // quiet: no spinner and errors are dropped, it must never get in the way
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { git::fetch(&workdir, |_| {}) })
                .await;
            if result.is_ok() {
                this.update(cx, |this, cx| this.refresh(cx)).ok();
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use git::StatusEntry;

    fn entry(path: &str, staged: Option<Change>, unstaged: Option<Change>) -> StatusEntry {
        StatusEntry {
            path: path.into(),
            staged,
            unstaged,
        }
    }

    use crate::testing::{fixture, git, init_theme, settle};
    use gpui::TestAppContext;

    #[test]
    fn counts_files_once_per_kind() {
        let status = RepoStatus {
            workdir: "/w".into(),
            entries: vec![
                entry("a", None, Some(Change::Modified)),
                entry("a", Some(Change::Modified), None),
                entry("b", Some(Change::Added), None),
                entry("c", None, Some(Change::Untracked)),
                entry("d", None, Some(Change::Deleted)),
            ],
        };
        assert_eq!(sections(&status).counts(), (2, 2));
        assert_eq!(Sections::default().counts(), (0, 0));
    }

    #[gpui::test]
    async fn push_fetch_pull_and_errors_reach_the_model(cx: &mut TestAppContext) {
        let dir = fixture("net");
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "second"]);
        let remote = dir.parent().unwrap().join(format!(
            "{}-remote.git",
            dir.file_name().unwrap().to_string_lossy()
        ));
        git(
            &dir,
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                remote.to_str().unwrap(),
            ],
        );
        git(&dir, &["remote", "add", "origin", remote.to_str().unwrap()]);
        init_theme(cx);
        let root = dir.clone();
        let model = cx.new(|cx| GitModel::new(root, cx));
        settle(cx);
        assert!(model.read_with(cx, |m, _| m.has_remote && m.head.upstream.is_none()));

        // the first push publishes the branch and tracks it
        model.update(cx, |m, cx| m.push(cx));
        settle(cx);
        assert_eq!(
            model.read_with(cx, |m, _| m.head.upstream.clone()),
            Some("origin/main".into())
        );
        assert!(model.read_with(cx, |m, _| m.notice.is_none() && m.busy.is_none()));

        // a new local commit shows as ahead, sync pushes it
        std::fs::write(dir.join("later.txt"), "x").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "later"]);
        model.update(cx, |m, cx| m.refresh(cx));
        settle(cx);
        assert_eq!(model.read_with(cx, |m, _| m.head.ahead), 1);
        model.update(cx, |m, cx| m.sync(cx));
        settle(cx);
        assert_eq!(model.read_with(cx, |m, _| m.head.ahead), 0);

        // a broken remote surfaces git's message in a dismissable notice
        git(
            &dir,
            &["remote", "set-url", "origin", "/nonexistent/repo.git"],
        );
        model.update(cx, |m, cx| m.fetch(cx));
        settle(cx);
        let notice = model.read_with(cx, |m, _| m.notice.clone()).unwrap();
        assert!(notice.error && !notice.text.is_empty());
        model.update(cx, |m, cx| m.dismiss_notice(cx));
        assert!(model.read_with(cx, |m, _| m.notice.is_none()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn splits_status_into_sections() {
        let status = RepoStatus {
            workdir: "/r".into(),
            entries: vec![
                entry("z.rs", Some(Change::Added), None),
                entry("src/a.rs", Some(Change::Modified), Some(Change::Modified)),
                entry("b.txt", None, Some(Change::Untracked)),
                entry("c.txt", None, Some(Change::Conflicted)),
            ],
        };
        let parts = sections(&status);
        assert_eq!(parts.staged.len(), 2);
        assert_eq!(parts.staged[0].name, "a.rs");
        assert_eq!(parts.staged[0].dir, "src");
        assert_eq!(parts.changes.len(), 2);
        assert_eq!(parts.conflicts.len(), 1);
        assert_eq!(parts.conflicts[0].path, Path::new("c.txt"));
    }
}
