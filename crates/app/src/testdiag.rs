// failed tests of `cargo test` output as editor diagnostics
use std::path::{Path, PathBuf};

use editor::TestFailure;

// the failures of a report with their files found on disk: the panic paths are taken
// against the directory of the run, then each root. Returns them with the names that passed
pub fn failures_of(
    report: &tasks::Report,
    cwd: &Path,
    roots: &[PathBuf],
) -> (Vec<TestFailure>, Vec<String>) {
    let failed = report
        .failures
        .iter()
        .filter_map(|f| {
            let path = roots
                .iter()
                .find_map(|root| tasks::resolve(&f.file, cwd, root))
                .or_else(|| tasks::resolve(&f.file, cwd, cwd))?;
            Some(TestFailure {
                path,
                test: f.test.clone(),
                line: f.line,
                col: f.col,
                message: f.message.clone(),
                left: f.left.clone(),
                right: f.right.clone(),
            })
        })
        .collect();
    (failed, report.passed.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_resolved_and_missing_files_dropped() {
        let dir = std::env::temp_dir().join(format!("neu-testdiag-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "fn a() {}\n").unwrap();
        let output = "test t::ok ... ok\n---- t::bad stdout ----\nthread 't::bad' panicked at src/lib.rs:1:4:\nboom\n\n---- t::gone stdout ----\nthread 't::gone' panicked at src/none.rs:1:1:\nboom\n\nfailures:\n";
        let report = tasks::parse_report(output);
        let (failed, passed) = failures_of(&report, &dir, std::slice::from_ref(&dir));
        assert_eq!(passed, ["t::ok"]);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].test, "t::bad");
        assert!(failed[0].path.ends_with("src/lib.rs"));
        assert_eq!((failed[0].line, failed[0].col), (1, 4));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
