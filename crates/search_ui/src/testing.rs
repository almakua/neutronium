use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use gpui::TestAppContext;
use theme::Theme;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

// a small tree: two rust files, a doc, a gitignored folder
pub fn fixture(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("neu-sui-{name}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("target")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    fs::write(dir.join(".gitignore"), "target/\n").unwrap();
    fs::write(
        dir.join("src/main.rs"),
        "fn main() {\n    let needle = 1;\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/lib.rs"),
        "pub fn needle() {}\npub fn other() {}\n",
    )
    .unwrap();
    fs::write(dir.join("README.md"), "a needle in a haystack\n").unwrap();
    fs::write(dir.join("target/out.rs"), "needle\n").unwrap();
    dir
}

pub fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(Theme::dark());
        editor::init(cx);
        crate::init(cx);
    });
}

// lets background work, timers and redraws finish
pub fn settle(cx: &mut gpui::VisualTestContext) {
    for _ in 0..6 {
        cx.executor().advance_clock(Duration::from_millis(300));
        cx.run_until_parked();
    }
}
