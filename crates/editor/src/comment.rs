use crate::{Text, edit::Plan, history::EditKind, language::CommentStyle, selection::SelectionSet};

// toggles comments on every line touched by a selection
pub fn toggle_comment(text: &Text, sels: &SelectionSet, style: CommentStyle) -> Option<Plan> {
    let mut lines: Vec<usize> = Vec::new();
    for s in sels.items() {
        let first = text.point(s.start()).0;
        let mut last = text.point(s.end()).0;
        // a selection ending at a line start does not touch that line
        if last > first && s.end() == text.line_start(last) {
            last -= 1;
        }
        lines.extend(first..=last);
    }
    lines.sort_unstable();
    lines.dedup();

    let indent = |line: usize| {
        text.line_chars(line)
            .take_while(|c| *c == ' ' || *c == '\t')
            .count()
    };
    let blank = |line: usize| text.line_chars(line).all(|c| c.is_whitespace());
    let content: Vec<usize> = lines.iter().copied().filter(|&l| !blank(l)).collect();
    if content.is_empty() {
        return None;
    }

    let (open, close) = match style {
        CommentStyle::Line(token) => (token, None),
        CommentStyle::Block(open, close) => (open, Some(close)),
    };
    let commented = |line: usize| {
        let body: String = text.line_chars(line).skip(indent(line)).collect();
        body.starts_with(open)
    };
    let uncomment = content.iter().all(|&l| commented(l));

    let mut edits = Vec::new();
    if uncomment {
        for &line in &content {
            let start = text.line_start(line) + indent(line);
            let body: String = text.line_chars(line).skip(indent(line)).collect();
            let mut strip = open.chars().count();
            if body[open.len()..].starts_with(' ') {
                strip += 1;
            }
            edits.push((start..start + strip, String::new()));
            if let Some(close) = close {
                let trimmed = body.trim_end();
                if trimmed.ends_with(close) {
                    let end = text.line_start(line) + indent(line) + trimmed.chars().count();
                    let mut from = end - close.chars().count();
                    if from > start + strip && text.char_at(from - 1) == Some(' ') {
                        from -= 1;
                    }
                    edits.push((from..end, String::new()));
                }
            }
        }
    } else {
        let column = content.iter().map(|&l| indent(l)).min().unwrap_or(0);
        for &line in &content {
            let start = text.line_start(line) + column;
            edits.push((start..start, format!("{open} ")));
            if let Some(close) = close {
                let end = text.line_start(line) + text.line_len(line);
                let trimmed = text.line(line);
                let trailing = trimmed.chars().count() - trimmed.trim_end().chars().count();
                let at = end - trailing;
                edits.push((at..at, format!(" {close}")));
            }
        }
    }
    Some(Plan::transformed(
        edits,
        sels,
        crate::change::Bias::After,
        EditKind::Other,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::Selection;

    fn run(src: &str, sel: Selection, style: CommentStyle) -> String {
        let mut text = Text::with_text(src);
        let plan = toggle_comment(&text, &SelectionSet::single(sel), style).unwrap();
        for (range, new) in plan.edits.iter().rev() {
            text.replace(range.clone(), new);
        }
        text.text_for_range(0..text.len())
    }

    const LINE: CommentStyle = CommentStyle::Line("//");

    #[test]
    fn comments_with_min_indent_and_skips_blanks() {
        let out = run("  a\n\n    b", Selection::new(0, 10), LINE);
        assert_eq!(out, "  // a\n\n  //   b");
    }

    #[test]
    fn uncomments_when_all_commented() {
        let out = run("// a\n//b\n", Selection::new(0, 7), LINE);
        assert_eq!(out, "a\nb\n");
    }

    #[test]
    fn mixed_lines_get_commented() {
        let out = run("// a\nb", Selection::new(0, 6), LINE);
        assert_eq!(out, "// // a\n// b");
    }

    #[test]
    fn selection_ending_at_line_start_skips_that_line() {
        let out = run("a\nb\n", Selection::new(0, 2), LINE);
        assert_eq!(out, "// a\nb\n");
    }

    #[test]
    fn block_style_wraps_each_line() {
        let style = CommentStyle::Block("<!--", "-->");
        let out = run("a  \nb", Selection::new(0, 5), style);
        assert_eq!(out, "<!-- a -->  \n<!-- b -->");
        let back = run(&out, Selection::new(0, out.chars().count()), style);
        assert_eq!(back, "a  \nb");
    }
}
