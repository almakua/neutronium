// splits `path[:line[:col]]`, numbers are 1 based as typed by the user
pub fn parse_location(spec: &str) -> (String, Option<usize>, Option<usize>) {
    let trimmed = spec.trim_end_matches(':');
    let Some((rest, last)) = split_number(trimmed) else {
        return (trimmed.to_string(), None, None);
    };
    match split_number(rest) {
        Some((path, line)) => (path.to_string(), Some(line), Some(last)),
        None => (rest.to_string(), Some(last), None),
    }
}

// `a:12` into (`a`, 12), the prefix must not be empty
fn split_number(text: &str) -> Option<(&str, usize)> {
    let (head, tail) = text.rsplit_once(':')?;
    if head.is_empty() || tail.is_empty() || !tail.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((head, tail.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_path() {
        assert_eq!(
            parse_location("src/main.rs"),
            ("src/main.rs".into(), None, None)
        );
    }

    #[test]
    fn line_and_column() {
        assert_eq!(parse_location("a.rs:10"), ("a.rs".into(), Some(10), None));
        assert_eq!(
            parse_location("a.rs:10:5"),
            ("a.rs".into(), Some(10), Some(5))
        );
    }

    #[test]
    fn trailing_colon_and_non_numbers() {
        assert_eq!(parse_location("a.rs:10:"), ("a.rs".into(), Some(10), None));
        assert_eq!(parse_location("a.rs:x"), ("a.rs:x".into(), None, None));
        assert_eq!(parse_location(":5"), (":5".into(), None, None));
    }

    #[test]
    fn three_numbers_keep_the_prefix() {
        assert_eq!(parse_location("a:1:2:3"), ("a:1".into(), Some(2), Some(3)));
    }
}
