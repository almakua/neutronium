// a file query with an optional `:line` or `:line:col` suffix
#[derive(Debug, PartialEq, Eq)]
pub struct Location<'a> {
    pub text: &'a str,
    pub line: Option<usize>,
    pub col: Option<usize>,
}

fn number(part: &str) -> Option<usize> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

pub fn parse_location(input: &str) -> Location<'_> {
    let input = input.trim();
    // `a:12:3` first, then `a:12`, a lone trailing colon is dropped
    if let Some((rest, col)) = input.rsplit_once(':') {
        if col.is_empty() {
            return Location {
                text: rest,
                line: None,
                col: None,
            };
        }
        if let Some(col) = number(col) {
            if let Some((rest2, line)) = rest.rsplit_once(':')
                && let Some(line) = number(line)
            {
                return Location {
                    text: rest2,
                    line: Some(line),
                    col: Some(col),
                };
            }
            return Location {
                text: rest,
                line: Some(col),
                col: None,
            };
        }
    }
    Location {
        text: input,
        line: None,
        col: None,
    }
}

// `line` or `line:col`, with an optional leading colon
pub fn parse_goto(input: &str) -> Option<(usize, Option<usize>)> {
    let input = input.trim().trim_start_matches(':');
    let (line, col) = match input.split_once(':') {
        Some((line, col)) => (line, Some(number(col)?)),
        None => (input, None),
    };
    Some((number(line)?, col))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_line_and_column() {
        let loc = parse_location("src/main.rs:12:5");
        assert_eq!(loc.text, "src/main.rs");
        assert_eq!((loc.line, loc.col), (Some(12), Some(5)));
        let loc = parse_location("main.rs:7");
        assert_eq!((loc.text, loc.line, loc.col), ("main.rs", Some(7), None));
    }

    #[test]
    fn plain_and_odd_queries() {
        assert_eq!(parse_location("main").line, None);
        assert_eq!(parse_location("main:").text, "main");
        // not a number: it stays part of the text
        assert_eq!(parse_location("a:b").text, "a:b");
        assert_eq!(parse_location("a:1:x").text, "a:1:x");
        assert_eq!(parse_location(":12").text, "");
        assert_eq!(parse_location(":12").line, Some(12));
    }

    #[test]
    fn goto_forms() {
        assert_eq!(parse_goto("42"), Some((42, None)));
        assert_eq!(parse_goto(":42:7"), Some((42, Some(7))));
        assert_eq!(parse_goto(" 3 "), Some((3, None)));
        assert_eq!(parse_goto(""), None);
        assert_eq!(parse_goto("x"), None);
        assert_eq!(parse_goto("4:"), None);
    }
}
