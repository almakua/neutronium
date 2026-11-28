use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::*;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn temp(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("neu-git-{name}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::canonicalize(dir).unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    run(dir, args, None).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
}

fn fixture(name: &str) -> PathBuf {
    let dir = temp(name);
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.name", "Test"]);
    git(&dir, &["config", "user.email", "t@t.t"]);
    git(&dir, &["config", "commit.gpgsign", "false"]);
    dir
}

fn commit_file(dir: &Path, name: &str, text: &str, message: &str) {
    fs::write(dir.join(name), text).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
}

const TEN: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";

#[test]
fn stage_unstage_and_commit() {
    let dir = fixture("stage");
    commit_file(&dir, "a.txt", "one\n", "first");
    fs::write(dir.join("a.txt"), "two\n").unwrap();
    fs::write(dir.join("b.txt"), "new\n").unwrap();
    let repo = Repo::discover(&dir).unwrap();
    let status = repo.status().unwrap();
    assert_eq!(status.entries.len(), 2);

    stage(&dir, &["a.txt".into(), "b.txt".into()]).unwrap();
    let status = repo.status().unwrap();
    assert!(status.entries.iter().all(|e| e.staged.is_some()));
    unstage(&dir, &["a.txt".into()]).unwrap();
    let status = repo.status().unwrap();
    let a = status
        .entries
        .iter()
        .find(|e| e.path == Path::new("a.txt"))
        .unwrap();
    assert!(a.staged.is_none() && a.unstaged.is_some());

    stage_all(&dir).unwrap();
    commit(&dir, "second\n\nbody", false).unwrap();
    assert!(repo.status().unwrap().entries.is_empty());
    assert_eq!(last_message(&dir).unwrap(), "second\n\nbody");
    commit(&dir, "renamed", true).unwrap();
    assert_eq!(last_message(&dir).unwrap(), "renamed");
    // nothing staged: the error is git's own text
    assert!(commit(&dir, "again", false).is_err());
    unstage_all(&dir).unwrap();
}

#[test]
fn discard_restores_or_deletes() {
    let dir = fixture("discard");
    commit_file(&dir, "a.txt", "one\n", "first");
    fs::write(dir.join("a.txt"), "changed\n").unwrap();
    fs::write(dir.join("u.txt"), "x\n").unwrap();
    discard(&dir, "a.txt", false).unwrap();
    discard(&dir, "u.txt", true).unwrap();
    assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "one\n");
    assert!(!dir.join("u.txt").exists());
}

#[test]
fn hunks_stage_unstage_and_discard() {
    let dir = fixture("hunks");
    commit_file(&dir, "f.txt", TEN, "first");
    let edited = "1\ntwo\n3\n4\n5\n6\n7\n8\nnine\n10\n";
    fs::write(dir.join("f.txt"), edited).unwrap();
    let repo = Repo::discover(&dir).unwrap();

    let diff = repo
        .diff_file(Path::new("f.txt"), DiffMode::Unstaged)
        .unwrap();
    assert_eq!(diff.hunks.len(), 2);
    // stage only the first hunk
    let patch = hunk_patch("f.txt", &diff.hunks[0]);
    apply_patch(&dir, &patch, true, false).unwrap();
    let staged = repo
        .diff_file(Path::new("f.txt"), DiffMode::Staged)
        .unwrap();
    assert_eq!(staged.hunks.len(), 1);
    assert_eq!(staged.hunks[0].lines[1].text, "two");
    let unstaged = repo
        .diff_file(Path::new("f.txt"), DiffMode::Unstaged)
        .unwrap();
    assert_eq!(unstaged.hunks.len(), 1);
    assert_eq!(unstaged.hunks[0].lines[1].text, "nine");

    // unstage it again
    let patch = hunk_patch("f.txt", &staged.hunks[0]);
    apply_patch(&dir, &patch, true, true).unwrap();
    assert!(
        repo.diff_file(Path::new("f.txt"), DiffMode::Staged)
            .unwrap()
            .hunks
            .is_empty()
    );

    // discard the second hunk from the working tree
    let diff = repo
        .diff_file(Path::new("f.txt"), DiffMode::Unstaged)
        .unwrap();
    let patch = hunk_patch("f.txt", &diff.hunks[1]);
    apply_patch(&dir, &patch, false, true).unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("f.txt")).unwrap(),
        "1\ntwo\n3\n4\n5\n6\n7\n8\n9\n10\n"
    );
}

#[test]
fn hunks_at_the_end_without_newline() {
    let dir = fixture("eofnl");
    commit_file(&dir, "f.txt", "a\nb", "first");
    fs::write(dir.join("f.txt"), "a\nb\nc").unwrap();
    let repo = Repo::discover(&dir).unwrap();
    let diff = repo
        .diff_file(Path::new("f.txt"), DiffMode::Unstaged)
        .unwrap();
    for hunk in &diff.hunks {
        let patch = hunk_patch("f.txt", hunk);
        apply_patch(&dir, &patch, true, false).unwrap();
    }
    assert!(
        repo.diff_file(Path::new("f.txt"), DiffMode::Unstaged)
            .unwrap()
            .hunks
            .is_empty()
    );
}

#[test]
fn diff_modes_and_untracked_files() {
    let dir = fixture("modes");
    commit_file(&dir, "a.txt", "x\n", "first");
    fs::write(dir.join("new.txt"), "n1\nn2\n").unwrap();
    fs::write(dir.join("bin.dat"), [0u8, 1, 2]).unwrap();
    let repo = Repo::discover(&dir).unwrap();
    let diff = repo
        .diff_file(Path::new("new.txt"), DiffMode::Unstaged)
        .unwrap();
    assert!(diff.old_missing && !diff.new_missing);
    assert_eq!(diff.hunks.len(), 1);
    assert_eq!(diff.hunks[0].new_lines, 2);
    assert!(
        repo.diff_file(Path::new("bin.dat"), DiffMode::Unstaged)
            .unwrap()
            .binary
    );
    assert_eq!(repo.index_text(Path::new("a.txt")).as_deref(), Some("x\n"));
    assert_eq!(repo.index_text(Path::new("new.txt")), None);
}

#[test]
fn commit_detail_and_commit_diff() {
    let dir = fixture("detail");
    commit_file(&dir, "a.txt", "1\n2\n", "first");
    fs::write(dir.join("a.txt"), "1\n2\n3\n").unwrap();
    fs::write(dir.join("b.txt"), "b\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "second\n\nlong text"]);
    let repo = Repo::discover(&dir).unwrap();
    let head = repo.head().oid.unwrap();
    let detail = repo.commit_detail(head).unwrap();
    assert_eq!(detail.message, "second\n\nlong text");
    assert_eq!(detail.author, "Test");
    assert_eq!(detail.parents.len(), 1);
    assert_eq!(detail.files.len(), 2);
    let a = detail.files.iter().find(|f| f.path == "a.txt").unwrap();
    assert_eq!((a.status, a.additions, a.deletions), ('M', 1, 0));
    let b = detail.files.iter().find(|f| f.path == "b.txt").unwrap();
    assert_eq!(b.status, 'A');
    let diff = repo
        .diff_file(Path::new("a.txt"), DiffMode::Commit(head))
        .unwrap();
    assert_eq!(diff.old, "1\n2\n");
    assert_eq!(diff.new, "1\n2\n3\n");
    // the root commit diffs against nothing
    let root = detail.parents[0];
    let diff = repo
        .diff_file(Path::new("a.txt"), DiffMode::Commit(root))
        .unwrap();
    assert!(diff.old_missing);
}

fn read_all(reader: &LogReader, all: usize) -> Vec<CommitInfo> {
    let mut out = Vec::new();
    loop {
        let page = reader.request(all).recv().unwrap();
        out.extend(page.commits);
        if page.done {
            return out;
        }
    }
}

#[test]
fn log_pages_branches_and_filters() {
    let dir = fixture("log");
    commit_file(&dir, "a.txt", "1\n", "base");
    git(&dir, &["checkout", "-q", "-b", "topic"]);
    commit_file(&dir, "b.txt", "b\n", "topic work");
    git(&dir, &["checkout", "-q", "main"]);
    commit_file(&dir, "a.txt", "2\n", "main work");
    git(
        &dir,
        &["merge", "-q", "--no-ff", "-m", "merge topic", "topic"],
    );
    git(&dir, &["checkout", "-q", "-b", "other", "HEAD~2"]);
    commit_file(&dir, "c.txt", "c\n", "other work");
    git(&dir, &["checkout", "-q", "main"]);

    // commits arrive in pages
    let reader = LogReader::spawn(dir.clone(), LogOptions::default());
    let first = reader.request(2).recv().unwrap();
    assert_eq!(first.commits.len(), 2);
    assert!(!first.done);
    assert_eq!(first.commits[0].summary, "merge topic");
    assert_eq!(first.commits[0].parents.len(), 2);
    let all = read_all(&reader, 2);
    assert_eq!(all.len(), 2);

    let reader = LogReader::spawn(
        dir.clone(),
        LogOptions {
            all: true,
            ..Default::default()
        },
    );
    assert_eq!(read_all(&reader, 100).len(), 5);

    let reader = LogReader::spawn(
        dir.clone(),
        LogOptions {
            query: "TOPIC".into(),
            ..Default::default()
        },
    );
    assert_eq!(read_all(&reader, 100).len(), 2);

    let reader = LogReader::spawn(
        dir.clone(),
        LogOptions {
            path: Some("b.txt".into()),
            ..Default::default()
        },
    );
    let commits = read_all(&reader, 100);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].summary, "topic work");

    // the graph of the whole history closes all its lanes
    let reader = LogReader::spawn(
        dir.clone(),
        LogOptions {
            all: true,
            ..Default::default()
        },
    );
    let mut graph = GraphBuilder::default();
    let rows: Vec<GraphRow> = read_all(&reader, 100)
        .iter()
        .map(|c| graph.push(c.oid, &c.parents))
        .collect();
    assert!(rows.iter().map(|r| r.width).max().unwrap() >= 2);
    let last = rows.last().unwrap();
    assert!(last.down.is_empty() && last.through.is_empty());

    let repo = Repo::discover(&dir).unwrap();
    let refs = repo.refs();
    let head = repo.head().oid.unwrap();
    assert!(
        refs[&head]
            .iter()
            .any(|r| r.kind == RefKind::Head && r.name == "HEAD")
    );
    assert!(refs[&head].iter().any(|r| r.name == "main"));
}

#[test]
fn branches_checkout_rename_delete() {
    let dir = fixture("branches");
    commit_file(&dir, "a.txt", "1\n", "base");
    let repo = Repo::discover(&dir).unwrap();
    create_branch(&dir, "feature").unwrap();
    assert_eq!(repo.head().branch.as_deref(), Some("feature"));
    checkout(&dir, "main", false).unwrap();
    rename_branch(&dir, "feature", "feat2").unwrap();
    let names: Vec<String> = repo.branches().into_iter().map(|b| b.name).collect();
    assert!(names.contains(&"feat2".to_string()) && names.contains(&"main".to_string()));

    // an unmerged branch needs force
    checkout(&dir, "feat2", false).unwrap();
    commit_file(&dir, "b.txt", "b\n", "on feat2");
    checkout(&dir, "main", false).unwrap();
    assert!(delete_branch(&dir, "feat2", false).is_err());
    delete_branch(&dir, "feat2", true).unwrap();
    assert_eq!(repo.branches().len(), 1);

    // a dirty tree that conflicts with the target is refused with git's message
    commit_file(&dir, "a.txt", "main\n", "main edit");
    create_branch(&dir, "side").unwrap();
    commit_file(&dir, "a.txt", "side\n", "side edit");
    checkout(&dir, "main", false).unwrap();
    fs::write(dir.join("a.txt"), "dirty\n").unwrap();
    let err = checkout(&dir, "side", false).unwrap_err();
    assert!(
        err.contains("overwritten") || err.contains("local changes"),
        "{err}"
    );
}

#[test]
fn push_fetch_pull_against_a_local_remote() {
    let remote = temp("remote");
    git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    let dir = fixture("push");
    commit_file(&dir, "a.txt", "1\n", "base");
    git(&dir, &["remote", "add", "origin", remote.to_str().unwrap()]);
    let repo = Repo::discover(&dir).unwrap();
    assert!(repo.head().upstream.is_none());

    let mut lines = Vec::new();
    push(&dir, "main", false, |l| lines.push(l.to_string())).unwrap();
    assert_eq!(repo.head().upstream.as_deref(), Some("origin/main"));
    assert_eq!((repo.head().ahead, repo.head().behind), (0, 0));

    commit_file(&dir, "a.txt", "2\n", "local");
    assert_eq!(repo.head().ahead, 1);
    push(&dir, "main", true, |_| {}).unwrap();

    // a second clone pushes a commit, we fetch and see it behind, then pull
    let other = temp("other");
    git(&other, &["clone", "-q", remote.to_str().unwrap(), "c"]);
    let clone = other.join("c");
    git(&clone, &["config", "user.name", "T"]);
    git(&clone, &["config", "user.email", "t@t.t"]);
    git(&clone, &["config", "commit.gpgsign", "false"]);
    commit_file(&clone, "z.txt", "z\n", "remote work");
    git(&clone, &["push", "-q"]);

    fetch(&dir, |_| {}).unwrap();
    assert_eq!(repo.head().behind, 1);
    pull(&dir, |_| {}).unwrap();
    assert_eq!((repo.head().ahead, repo.head().behind), (0, 0));
    assert!(dir.join("z.txt").exists());
    // failures carry git's own text
    git(&dir, &["remote", "set-url", "origin", "/nonexistent/path"]);
    assert!(fetch(&dir, |_| {}).is_err());
}

// run by hand with NEU_BIG_REPO pointing at a large repository
#[test]
#[ignore]
fn big_repo_log_is_fast() {
    let Some(dir) = std::env::var_os("NEU_BIG_REPO") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let started = std::time::Instant::now();
    let reader = LogReader::spawn(dir.clone(), LogOptions::default());
    let page = reader.request(400).recv().unwrap();
    println!(
        "first page of {} in {:?}",
        page.commits.len(),
        started.elapsed()
    );
    let mut graph = GraphBuilder::default();
    let mut total = 0;
    let mut width = 0;
    let walk = std::time::Instant::now();
    loop {
        let page = reader.request(400).recv().unwrap();
        for c in &page.commits {
            width = width.max(graph.push(c.oid, &c.parents).width);
        }
        total += page.commits.len();
        if page.done {
            break;
        }
    }
    println!(
        "rest ({total} commits, max {width} lanes) in {:?}",
        walk.elapsed()
    );
    let all = LogReader::spawn(
        dir,
        LogOptions {
            all: true,
            ..Default::default()
        },
    );
    let started = std::time::Instant::now();
    let page = all.request(400).recv().unwrap();
    println!(
        "all branches first page of {} in {:?}",
        page.commits.len(),
        started.elapsed()
    );
}
