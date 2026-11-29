use std::sync::LazyLock;

use regex::Regex;

use crate::results::strip_ansi;

// where and why a cargo test failed, read from its output
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    // path from the crate root, like `tests::bad`
    pub test: String,
    // the file as the panic message printed it
    pub file: String,
    pub line: usize,
    pub col: usize,
    // what the panic said, without the `left` and `right` lines
    pub message: String,
    pub left: Option<String>,
    pub right: Option<String>,
}

// the outcome of the tests in an output, failures with their location
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub failures: Vec<Failure>,
    // tests that passed, so older failures of the same name can go away
    pub passed: Vec<String>,
}

static HEAD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^---- (?P<id>.+?) stdout ----$").unwrap());
static PASS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^test (?P<id>.+?) \.\.\. ok\b").unwrap());
// `panicked at src/lib.rs:12:9:` and the old `panicked at 'msg', src/lib.rs:12:9`
static PANIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"panicked at (?:(?P<path>[^\s:'][^:]*):(?P<line>\d+):(?P<col>\d+):?\s*$|'(?P<old>.*)', (?P<opath>[^\s:][^:]*):(?P<oline>\d+):(?P<ocol>\d+)\s*$)").unwrap()
});

fn is_note(line: &str) -> bool {
    line.starts_with("note: run with `RUST_BACKTRACE")
        || line.starts_with("note: run with RUST_BACKTRACE")
        || line.starts_with("stack backtrace:")
}

// turns the lines after a panic location into message, left and right
fn read_body(lines: &[&str]) -> (String, Option<String>, Option<String>) {
    let mut message = Vec::new();
    let (mut left, mut right) = (None, None);
    for line in lines {
        let trimmed = line.trim_start();
        if let Some(value) = trimmed.strip_prefix("left: ") {
            left = Some(value.trim_end().to_string());
        } else if let Some(value) = trimmed.strip_prefix("right: ") {
            right = Some(value.trim_end().to_string());
        } else if !trimmed.is_empty() {
            message.push(trimmed.trim_end());
        }
    }
    (message.join(" "), left, right)
}

// failures and passes of a `cargo test` output
pub fn parse_report(output: &str) -> Report {
    let text = strip_ansi(output);
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut report = Report::default();
    let mut ix = 0;
    while ix < lines.len() {
        let line = lines[ix];
        if let Some(caps) = PASS.captures(line) {
            report.passed.push(caps["id"].to_string());
        } else if let Some(head) = HEAD.captures(line) {
            // the section of one failed test runs until the next head or the list of names
            let mut end = ix + 1;
            while end < lines.len()
                && !HEAD.is_match(lines[end])
                && lines[end] != "failures:"
                && !is_note(lines[end])
            {
                end += 1;
            }
            let section = &lines[ix + 1..end];
            if let Some(failure) = read_section(&head["id"], section) {
                report.failures.push(failure);
            }
            ix = end;
            continue;
        }
        ix += 1;
    }
    // a test that failed earlier in the same output is not also passed
    let failed: Vec<&str> = report.failures.iter().map(|f| f.test.as_str()).collect();
    report.passed.retain(|id| !failed.contains(&id.as_str()));
    report
}

fn read_section(test: &str, section: &[&str]) -> Option<Failure> {
    let at = section.iter().position(|l| PANIC.is_match(l))?;
    let caps = PANIC.captures(section[at])?;
    let (file, line, col, inline) = match caps.name("path") {
        Some(path) => (path.as_str(), &caps["line"], &caps["col"], None),
        None => (
            &caps["opath"],
            &caps["oline"],
            &caps["ocol"],
            Some(caps["old"].to_string()),
        ),
    };
    let (mut message, left, right) = read_body(&section[at + 1..]);
    if let Some(inline) = inline {
        message = inline;
    }
    // the generic assertion line says nothing the left and right values do not
    let generic = message.starts_with("assertion `left ");
    if generic && left.is_some() {
        message = message
            .split_once(" failed")
            .map(|(_, rest)| rest.trim_start_matches(':').trim().to_string())
            .unwrap_or_default();
    }
    Some(Failure {
        test: test.to_string(),
        file: file.to_string(),
        line: line.parse().ok()?,
        col: col.parse().ok()?,
        message,
        left,
        right,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: &str = "running 3 tests\ntest tests::fine ... ok\ntest tests::bad ... FAILED\ntest tests::boom ... FAILED\n\nfailures:\n\n---- tests::bad stdout ----\n\nthread 'tests::bad' panicked at src/lib.rs:12:9:\nassertion `left == right` failed: greeting differs\n  left: \"Hello\"\n right: \"World\"\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\n---- tests::boom stdout ----\n\nthread 'tests::boom' panicked at src/other.rs:3:5:\nexplicit panic\n\n\nfailures:\n    tests::bad\n    tests::boom\n\ntest result: FAILED. 1 passed; 2 failed\n";

    #[test]
    fn reads_failures_and_passes() {
        let report = parse_report(OUTPUT);
        assert_eq!(report.passed, ["tests::fine"]);
        assert_eq!(report.failures.len(), 2);
        let bad = &report.failures[0];
        assert_eq!(bad.test, "tests::bad");
        assert_eq!(
            (bad.file.as_str(), bad.line, bad.col),
            ("src/lib.rs", 12, 9)
        );
        assert_eq!(bad.message, "greeting differs");
        assert_eq!(bad.left.as_deref(), Some("\"Hello\""));
        assert_eq!(bad.right.as_deref(), Some("\"World\""));
        let boom = &report.failures[1];
        assert_eq!(boom.message, "explicit panic");
        assert_eq!((boom.left.as_ref(), boom.right.as_ref()), (None, None));
        assert_eq!(boom.file, "src/other.rs");
    }

    #[test]
    fn plain_assert_keeps_its_message() {
        let out = "---- t stdout ----\nthread 't' panicked at src/a.rs:1:1:\nassertion failed: x > 1\n\nfailures:\n";
        let report = parse_report(out);
        assert_eq!(report.failures[0].message, "assertion failed: x > 1");
    }

    #[test]
    fn old_panic_format() {
        let out = "---- t stdout ----\nthread 't' panicked at 'boom happened', src/a.rs:7:3\nnote: run with `RUST_BACKTRACE=1`\n";
        let failure = &parse_report(out).failures[0];
        assert_eq!(failure.message, "boom happened");
        assert_eq!((failure.line, failure.col), (7, 3));
    }

    #[test]
    fn ansi_and_no_panic_location() {
        let out = "\x1b[1m---- t stdout ----\x1b[0m\nthread 't' panicked at src/a.rs:2:2:\nbad\n\nfailures:\n---- u stdout ----\nno location here\n\nfailures:\n";
        let report = parse_report(out);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].test, "t");
        assert!(parse_report("nothing").failures.is_empty());
    }

    #[test]
    fn a_failed_test_is_not_passed() {
        let out = "test a ... ok\ntest a ... FAILED\n---- a stdout ----\nthread 'a' panicked at src/a.rs:1:1:\nx\n";
        let report = parse_report(out);
        assert!(report.passed.is_empty());
    }
}
