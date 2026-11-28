use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use gpui::TestAppContext;
use theme::Theme;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

pub fn git(dir: &Path, args: &[&str]) -> String {
    git::run(dir, args, None).unwrap_or_else(|e| panic!("git {args:?}: {e}"))
}

// a repository with one commit and a few kinds of changes
pub fn fixture(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("neu-gitui-{name}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.name", "Test"]);
    git(&dir, &["config", "user.email", "t@t.t"]);
    git(&dir, &["config", "commit.gpgsign", "false"]);
    let lines: String = (1..=20).map(|i| format!("fn line_{i}() {{}}\n")).collect();
    fs::write(dir.join("main.rs"), &lines).unwrap();
    fs::write(dir.join("notes.txt"), "one\ntwo\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "initial"]);
    let edited = lines
        .replace("line_2()", "changed_2()")
        .replace("line_18()", "changed_18()");
    fs::write(dir.join("main.rs"), edited).unwrap();
    fs::write(dir.join("fresh.txt"), "fresh\n").unwrap();
    dir
}

pub fn init_theme(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(Theme::dark());
        editor::init(cx);
        crate::init(cx);
    });
}

// lets background work, timers and redraws finish
pub fn settle(cx: &mut TestAppContext) {
    for _ in 0..4 {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }
}
