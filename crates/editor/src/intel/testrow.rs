use std::path::PathBuf;

use crate::change::LineEdit;

// the diagnostic source of failed tests
pub const TEST_SOURCE: &str = "test";

// a failed test pinned to the line of its panic, 1 based line and column
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestFailure {
    pub path: PathBuf,
    // name of the test, like `tests::bad`
    pub test: String,
    pub line: usize,
    pub col: usize,
    pub message: String,
    pub left: Option<String>,
    pub right: Option<String>,
}

// the diagnostic message of a failure: the message, then `left: ..` and `right: ..` lines
pub fn encode(failure: &TestFailure) -> String {
    let mut out = failure.message.clone();
    for (label, value) in [("left", &failure.left), ("right", &failure.right)] {
        if let Some(value) = value {
            out.push_str(&format!("\n{label}: {value}"));
        }
    }
    out
}

// one piece of the second line of the row, `value` ones are drawn green
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub text: String,
    pub value: bool,
}

fn seg(text: &str, value: bool) -> Segment {
    Segment {
        text: text.to_string(),
        value,
    }
}

// what the second line of the row shows for an encoded message
pub fn segments(message: &str) -> Vec<Segment> {
    let mut head = Vec::new();
    let (mut left, mut right) = (None, None);
    for line in message.lines() {
        if let Some(value) = line.strip_prefix("left: ") {
            left = Some(value);
        } else if let Some(value) = line.strip_prefix("right: ") {
            right = Some(value);
        } else {
            head.push(line);
        }
    }
    let mut out = Vec::new();
    let head = head.join(" ");
    if !head.trim().is_empty() {
        out.push(seg(head.trim(), false));
    }
    if let Some(value) = left {
        if !out.is_empty() {
            out.push(seg("  ", false));
        }
        out.push(seg("left ", false));
        out.push(seg(value, true));
    }
    if let Some(value) = right {
        if !out.is_empty() {
            out.push(seg("  ", false));
        }
        out.push(seg("right ", false));
        out.push(seg(value, true));
    }
    out
}

// follows line edits of one file: failures on an edited line go away, later ones move.
// Returns true when something changed
pub fn follow_edits(
    failures: &mut Vec<TestFailure>,
    path: &std::path::Path,
    edits: &[LineEdit],
) -> bool {
    let before = failures.clone();
    for edit in edits {
        // positions are 0 based in the edit and 1 based here
        let (first, removed) = (edit.line + 1, edit.removed);
        failures.retain(|f| {
            f.path != path || removed == 0 || f.line < first || f.line >= first + removed
        });
        let delta = edit.added as isize - edit.removed as isize;
        for f in failures.iter_mut() {
            if f.path == path && f.line >= first + removed {
                f.line = (f.line as isize + delta) as usize;
            }
        }
    }
    *failures != before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(line: usize) -> TestFailure {
        TestFailure {
            path: "/a.rs".into(),
            test: "t".into(),
            line,
            col: 1,
            message: "boom".into(),
            left: None,
            right: None,
        }
    }

    #[test]
    fn encodes_and_splits_for_the_row() {
        let mut f = failure(3);
        f.message = "greeting differs".into();
        f.left = Some("\"a\"".into());
        f.right = Some("\"b\"".into());
        let text = encode(&f);
        assert_eq!(text, "greeting differs\nleft: \"a\"\nright: \"b\"");
        let parts = segments(&text);
        let values: Vec<&str> = parts
            .iter()
            .filter(|s| s.value)
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(values, ["\"a\"", "\"b\""]);
        assert_eq!(parts[0], seg("greeting differs", false));
        assert_eq!(segments("explicit panic"), [seg("explicit panic", false)]);
        assert_eq!(segments("left: 1\nright: 2")[0], seg("left ", false));
    }

    #[test]
    fn edits_clear_the_line_and_shift_the_rest() {
        let path = std::path::Path::new("/a.rs");
        let mut list = vec![failure(3), failure(8)];
        // line 4 (1 based 3) typed in: gone, later one stays
        let edit = LineEdit {
            line: 2,
            removed: 1,
            added: 1,
        };
        assert!(follow_edits(&mut list, path, &[edit]));
        assert_eq!(list.iter().map(|f| f.line).collect::<Vec<_>>(), [8]);
        // two lines inserted above move it down
        let edit = LineEdit {
            line: 0,
            removed: 1,
            added: 3,
        };
        assert!(follow_edits(&mut list, path, &[edit]));
        assert_eq!(list[0].line, 10);
        // other files and edits below are ignored
        let edit = LineEdit {
            line: 50,
            removed: 1,
            added: 1,
        };
        assert!(!follow_edits(&mut list, path, &[edit]));
        assert!(!follow_edits(
            &mut list,
            std::path::Path::new("/b.rs"),
            &[edit]
        ));
    }
}
