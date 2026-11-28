use std::{collections::HashSet, ops::Range};

use git2::{DiffOptions, Patch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
    // the previous line has no trailing newline
    NoNewline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub text: String,
}

// a block of changes without context, numbers follow the unified diff convention
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub lines: Vec<DiffLine>,
}

impl Hunk {
    // 0 based first line affected on the old side, an insertion sits after the line it follows
    pub fn old_pos(&self) -> usize {
        if self.old_lines == 0 {
            self.old_start as usize
        } else {
            self.old_start as usize - 1
        }
    }

    pub fn new_pos(&self) -> usize {
        if self.new_lines == 0 {
            self.new_start as usize
        } else {
            self.new_start as usize - 1
        }
    }

    pub fn added(&self) -> usize {
        self.new_lines as usize
    }

    pub fn removed(&self) -> usize {
        self.old_lines as usize
    }
}

// lines of a text the way git counts them: a final newline does not start another line
pub fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}

// hunks without context between two texts
pub fn diff_texts(old: &str, new: &str) -> Vec<Hunk> {
    let mut options = DiffOptions::new();
    options.context_lines(0);
    let Ok(patch) = Patch::from_buffers(
        old.as_bytes(),
        None,
        new.as_bytes(),
        None,
        Some(&mut options),
    ) else {
        return Vec::new();
    };
    let mut hunks = Vec::new();
    for ix in 0..patch.num_hunks() {
        let Ok((header, count)) = patch.hunk(ix) else {
            continue;
        };
        let mut lines = Vec::with_capacity(count);
        for line_ix in 0..count {
            let Ok(line) = patch.line_in_hunk(ix, line_ix) else {
                continue;
            };
            let kind = match line.origin() {
                '+' => LineKind::Added,
                '-' => LineKind::Removed,
                ' ' => LineKind::Context,
                '=' | '>' | '<' => LineKind::NoNewline,
                _ => continue,
            };
            let text = String::from_utf8_lossy(line.content());
            let text = text.strip_suffix('\n').unwrap_or(&text).to_string();
            lines.push(DiffLine { kind, text });
        }
        hunks.push(Hunk {
            old_start: header.old_start(),
            old_lines: header.old_lines(),
            new_start: header.new_start(),
            new_lines: header.new_lines(),
            lines,
        });
    }
    hunks
}

// a patch with one hunk, to feed `git apply --unidiff-zero`
pub fn hunk_patch(path: &str, hunk: &Hunk) -> String {
    let mut out = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n");
    out.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines
    ));
    for line in &hunk.lines {
        match line.kind {
            LineKind::Context => out.push(' '),
            LineKind::Added => out.push('+'),
            LineKind::Removed => out.push('-'),
            LineKind::NoNewline => {
                out.push_str("\\ No newline at end of file\n");
                continue;
            }
        }
        out.push_str(&line.text);
        out.push('\n');
    }
    out
}

// intra line diff

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Word,
    Space,
    Other,
}

fn class(c: char) -> Class {
    if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else if c.is_whitespace() {
        Class::Space
    } else {
        Class::Other
    }
}

// words, runs of spaces, and single punctuation characters as byte ranges
fn tokens(text: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut last: Option<Class> = None;
    for (at, c) in text.char_indices() {
        let kind = class(c);
        let joins = last == Some(kind) && kind != Class::Other;
        match out.last_mut() {
            Some(range) if joins => range.end = at + c.len_utf8(),
            _ => out.push(at..at + c.len_utf8()),
        }
        last = Some(kind);
    }
    out
}

const MAX_TOKENS: usize = 600;

// byte ranges of the old and new line that differ, empty when too long to compare
pub fn word_diff(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let a = tokens(old);
    let b = tokens(new);
    if a.len() > MAX_TOKENS || b.len() > MAX_TOKENS {
        return (Vec::new(), Vec::new());
    }
    let same = |i: usize, j: usize| old[a[i].clone()] == new[b[j].clone()];
    // longest common subsequence table
    let width = b.len() + 1;
    let mut table = vec![0u16; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i * width + j] = if same(i, j) {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let mut keep_a = vec![false; a.len()];
    let mut keep_b = vec![false; b.len()];
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if same(i, j) {
            keep_a[i] = true;
            keep_b[j] = true;
            i += 1;
            j += 1;
        } else if table[(i + 1) * width + j] >= table[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    (changed(&a, &keep_a), changed(&b, &keep_b))
}

// merges neighbouring tokens that are not kept into ranges
fn changed(tokens: &[Range<usize>], keep: &[bool]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (token, kept) in tokens.iter().zip(keep) {
        if *kept {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.end == token.start => last.end = token.end,
            _ => out.push(token.clone()),
        }
    }
    out
}

// side by side alignment

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Equal,
    Removed,
    Added,
    Changed,
}

// one display row, line indexes are 0 based on each side
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub kind: RowKind,
    // the hunk this row belongs to
    pub hunk: Option<usize>,
}

fn equal_rows(rows: &mut Vec<Row>, old: &mut usize, new: &mut usize, old_to: usize) {
    while *old < old_to {
        rows.push(Row {
            left: Some(*old),
            right: Some(*new),
            kind: RowKind::Equal,
            hunk: None,
        });
        *old += 1;
        *new += 1;
    }
}

// old and new lines paired up, filler where a block has more lines on one side
pub fn side_by_side(old_count: usize, new_count: usize, hunks: &[Hunk]) -> Vec<Row> {
    build_rows(old_count, new_count, hunks, true)
}

// removed lines followed by added lines, equal lines carry both numbers
pub fn unified(old_count: usize, new_count: usize, hunks: &[Hunk]) -> Vec<Row> {
    build_rows(old_count, new_count, hunks, false)
}

fn build_rows(old_count: usize, new_count: usize, hunks: &[Hunk], paired: bool) -> Vec<Row> {
    let mut rows = Vec::with_capacity(old_count.max(new_count) + hunks.len());
    let (mut old, mut new) = (0usize, 0usize);
    for (ix, hunk) in hunks.iter().enumerate() {
        equal_rows(&mut rows, &mut old, &mut new, hunk.old_pos());
        let (removed, added) = (hunk.removed(), hunk.added());
        let hunk = Some(ix);
        if paired {
            for k in 0..removed.max(added) {
                let left = (k < removed).then_some(old + k);
                let right = (k < added).then_some(new + k);
                let kind = match (left, right) {
                    (Some(_), Some(_)) => RowKind::Changed,
                    (Some(_), None) => RowKind::Removed,
                    _ => RowKind::Added,
                };
                rows.push(Row {
                    left,
                    right,
                    kind,
                    hunk,
                });
            }
        } else {
            for k in 0..removed {
                rows.push(Row {
                    left: Some(old + k),
                    right: None,
                    kind: RowKind::Removed,
                    hunk,
                });
            }
            for k in 0..added {
                rows.push(Row {
                    left: None,
                    right: Some(new + k),
                    kind: RowKind::Added,
                    hunk,
                });
            }
        }
        old += removed;
        new += added;
    }
    equal_rows(&mut rows, &mut old, &mut new, old_count);
    rows
}

// what the diff list shows: a row, or a folded run of unchanged rows
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Row(usize),
    Fold { start: usize, end: usize },
}

// hides unchanged rows farther than `context` from a change, except runs in `expanded`
pub fn layout(rows: &[Row], context: usize, expanded: &HashSet<usize>) -> Vec<Item> {
    if rows.iter().all(|r| r.kind == RowKind::Equal) {
        return (0..rows.len()).map(Item::Row).collect();
    }
    let mut visible = vec![false; rows.len()];
    for (ix, row) in rows.iter().enumerate() {
        if row.kind != RowKind::Equal {
            let from = ix.saturating_sub(context);
            let to = (ix + context + 1).min(rows.len());
            visible[from..to].fill(true);
        }
    }
    let mut items = Vec::new();
    let mut ix = 0;
    while ix < rows.len() {
        if visible[ix] {
            items.push(Item::Row(ix));
            ix += 1;
            continue;
        }
        let start = ix;
        while ix < rows.len() && !visible[ix] {
            ix += 1;
        }
        if ix - start < 2 || expanded.contains(&start) {
            items.extend((start..ix).map(Item::Row));
        } else {
            items.push(Item::Fold { start, end: ix });
        }
    }
    items
}

// positions in `items` where each hunk begins
pub fn hunk_positions(items: &[Item], rows: &[Row]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut last = None;
    for (pos, item) in items.iter().enumerate() {
        if let Item::Row(ix) = item {
            let hunk = rows[*ix].hunk;
            if hunk.is_some() && hunk != last {
                out.push(pos);
            }
            last = hunk;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_lines_like_git() {
        assert_eq!(split_lines(""), Vec::<&str>::new());
        assert_eq!(split_lines("a\nb"), ["a", "b"]);
        assert_eq!(split_lines("a\nb\n"), ["a", "b"]);
        assert_eq!(split_lines("\n"), [""]);
    }

    #[test]
    fn parses_hunks_without_context() {
        let hunks = diff_texts("a\nb\nc\nd\n", "a\nB\nc\nd\ne\n");
        assert_eq!(hunks.len(), 2);
        assert_eq!(
            (hunks[0].old_start, hunks[0].old_lines, hunks[0].new_start),
            (2, 1, 2)
        );
        assert_eq!(hunks[0].lines[0].kind, LineKind::Removed);
        assert_eq!(hunks[0].lines[1].text, "B");
        // a pure insertion has no old lines and follows line 4
        assert_eq!((hunks[1].old_start, hunks[1].old_lines), (4, 0));
        assert_eq!((hunks[1].new_start, hunks[1].new_lines), (5, 1));
        assert_eq!(hunks[1].old_pos(), 4);
        assert_eq!(hunks[1].new_pos(), 4);
    }

    #[test]
    fn identical_texts_have_no_hunks() {
        assert!(diff_texts("x\n", "x\n").is_empty());
    }

    #[test]
    fn builds_a_patch() {
        let hunks = diff_texts("a\nb\n", "a\nc\n");
        let patch = hunk_patch("f.txt", &hunks[0]);
        assert_eq!(
            patch,
            "diff --git a/f.txt b/f.txt\n--- a/f.txt\n+++ b/f.txt\n@@ -2,1 +2,1 @@\n-b\n+c\n"
        );
    }

    #[test]
    fn patch_keeps_the_missing_newline_marker() {
        let hunks = diff_texts("a\nb", "a\nb\n");
        let patch = hunk_patch("f", &hunks[0]);
        assert!(patch.contains("\\ No newline at end of file\n"));
    }

    #[test]
    fn word_diff_marks_changed_tokens() {
        let (old, new) = word_diff("let foo = 1;", "let bar = 1;");
        assert_eq!(old, vec![4..7]);
        assert_eq!(new, vec![4..7]);
        let (old, new) = word_diff("same", "same");
        assert!(old.is_empty() && new.is_empty());
        let (old, new) = word_diff("a b", "a x b");
        assert!(old.is_empty());
        assert_eq!(new, vec![2..4]);
    }

    #[test]
    fn word_diff_handles_unicode() {
        let (old, new) = word_diff("caffè latte", "caffè mocha");
        assert_eq!(&"caffè latte"[old[0].clone()], "latte");
        assert_eq!(&"caffè mocha"[new[0].clone()], "mocha");
    }

    #[test]
    fn aligns_side_by_side_rows() {
        // line 2 changes into two lines, line 4 is deleted
        let old = "a\nb\nc\nd\ne\n";
        let new = "a\nx\ny\nc\ne\n";
        let hunks = diff_texts(old, new);
        let rows = side_by_side(5, 5, &hunks);
        let kinds: Vec<RowKind> = rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            [
                RowKind::Equal,
                RowKind::Changed,
                RowKind::Added,
                RowKind::Equal,
                RowKind::Removed,
                RowKind::Equal
            ]
        );
        assert_eq!((rows[1].left, rows[1].right), (Some(1), Some(1)));
        assert_eq!((rows[2].left, rows[2].right), (None, Some(2)));
        assert_eq!((rows[3].left, rows[3].right), (Some(2), Some(3)));
        assert_eq!((rows[4].left, rows[4].right), (Some(3), None));
        assert_eq!((rows[5].left, rows[5].right), (Some(4), Some(4)));
    }

    #[test]
    fn aligns_insertions_at_the_top_and_bottom() {
        let hunks = diff_texts("b\n", "a\nb\nc\n");
        let rows = side_by_side(1, 3, &hunks);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].kind, RowKind::Added);
        assert_eq!(rows[1].kind, RowKind::Equal);
        assert_eq!((rows[1].left, rows[1].right), (Some(0), Some(1)));
        assert_eq!(rows[2].kind, RowKind::Added);
    }

    #[test]
    fn unified_rows_list_removed_then_added() {
        let hunks = diff_texts("a\nb\nc\n", "a\nx\ny\nc\n");
        let rows = unified(3, 4, &hunks);
        let kinds: Vec<RowKind> = rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            [
                RowKind::Equal,
                RowKind::Removed,
                RowKind::Added,
                RowKind::Added,
                RowKind::Equal
            ]
        );
        assert_eq!(rows[4].left, Some(2));
        assert_eq!(rows[4].right, Some(3));
    }

    #[test]
    fn folds_unchanged_runs() {
        let old: String = (0..30).map(|i| format!("{i}\n")).collect();
        let new = old.replace("15\n", "changed\n");
        let hunks = diff_texts(&old, &new);
        let rows = side_by_side(30, 30, &hunks);
        let items = layout(&rows, 3, &HashSet::new());
        // 12 context rows hidden before, change + 3 after, then a fold up to the end
        assert_eq!(items[0], Item::Fold { start: 0, end: 12 });
        assert_eq!(items[1], Item::Row(12));
        assert_eq!(items.len(), 1 + 7 + 1);
        assert_eq!(items[8], Item::Fold { start: 19, end: 30 });
        let open = layout(&rows, 3, &HashSet::from([0]));
        assert_eq!(open.len(), 12 + 7 + 1);
        assert_eq!(hunk_positions(&items, &rows), vec![4]);
    }

    #[test]
    fn short_runs_are_not_folded() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\n";
        let hunks = diff_texts(old, &old.replace('a', "A").replace('i', "I"));
        let rows = side_by_side(9, 9, &hunks);
        // 3 rows of context after the first and before the last: one hidden row stays visible
        let items = layout(&rows, 3, &HashSet::new());
        assert!(items.iter().all(|i| matches!(i, Item::Row(_))));
    }
}
