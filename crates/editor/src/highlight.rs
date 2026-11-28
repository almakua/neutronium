use std::{ops::Range, path::Path};

use gpui::Hsla;
use theme::Syntax as SyntaxColors;

use crate::{Text, language::language_for_path, render::slot_color, syntax::Syntax};

// per line highlight runs (byte ranges inside the line) for text outside any buffer
pub fn highlight_lines(
    path: &Path,
    text: &str,
    colors: &SyntaxColors,
) -> Vec<Vec<(Range<usize>, Hsla)>> {
    let lines: Vec<&str> = git::split_lines(text);
    let mut out: Vec<Vec<(Range<usize>, Hsla)>> = vec![Vec::new(); lines.len()];
    let Some(language) = language_for_path(path) else {
        return out;
    };
    let text = Text::with_text(text);
    let mut syntax = Syntax::default();
    syntax.set_language(Some(language));
    let Some(job) = syntax.start_parse(&text) else {
        return out;
    };
    syntax.finish_parse(job.run());
    let spans = syntax.highlights(&text, 0..text.len_bytes());

    let mut starts = Vec::with_capacity(lines.len());
    let mut at = 0;
    for line in &lines {
        starts.push(at);
        at += line.len() + 1;
    }
    for (range, slot) in spans {
        let color = slot_color(colors, slot);
        let mut line = starts
            .partition_point(|s| *s <= range.start)
            .saturating_sub(1);
        while line < lines.len() && starts[line] < range.end {
            let begin = range.start.max(starts[line]) - starts[line];
            let end = range.end.min(starts[line] + lines[line].len()) - starts[line];
            if begin < end {
                out[line].push((begin..end, color));
            }
            line += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use theme::Theme;

    #[test]
    fn highlights_split_per_line() {
        let theme = Theme::dark();
        let text = "fn main() {\n    let s = \"a\nb\";\n}\n";
        let lines = highlight_lines(Path::new("x.rs"), text, &theme.syntax);
        assert_eq!(lines.len(), 4);
        // `fn` is a keyword at the start of the first line
        assert_eq!(lines[0][0].0, 0..2);
        assert_eq!(lines[0][0].1, theme.syntax.keyword);
        // the string spans two lines and is clipped to each
        assert!(lines[1].iter().any(|(_, c)| *c == theme.syntax.string));
        assert!(
            lines[2]
                .iter()
                .any(|(r, c)| *c == theme.syntax.string && r.start == 0)
        );
    }

    #[test]
    fn unknown_languages_stay_plain() {
        let lines = highlight_lines(Path::new("x.unknown"), "a\nb\n", &Theme::dark().syntax);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(Vec::is_empty));
    }
}
