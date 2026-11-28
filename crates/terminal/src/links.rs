use std::{ops::Range, sync::LazyLock};

use regex::Regex;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkKind {
    Url(String),
    Path {
        path: String,
        line: Option<usize>,
        col: Option<usize>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    // char indices into the line, end exclusive
    pub range: Range<usize>,
    pub kind: LinkKind,
}

static URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\b(?:https?|ftp|file|ssh)://[^\s<>"'`\\^|]+"#).unwrap());

static PATH: LazyLock<Regex> = LazyLock::new(|| {
    let seg = r"[\w.@+%\-]";
    let pattern = format!(
        r"(?P<path>~?(?:/{seg}+)+|{seg}+(?:/{seg}+)*)(?::(?P<line>\d+)(?::(?P<col>\d+))?)?"
    );
    Regex::new(&pattern).unwrap()
});

// drops punctuation that usually belongs to the sentence around a url
fn trim_url(url: &str) -> &str {
    let mut end = url.len();
    loop {
        let trimmed = &url[..end];
        let Some(last) = trimmed.chars().last() else {
            break;
        };
        let strip = match last {
            '.' | ',' | ';' | ':' | '!' | '?' => true,
            ')' => trimmed.matches(')').count() > trimmed.matches('(').count(),
            ']' => trimmed.matches(']').count() > trimmed.matches('[').count(),
            '}' => trimmed.matches('}').count() > trimmed.matches('{').count(),
            _ => false,
        };
        if !strip {
            break;
        }
        end -= last.len_utf8();
    }
    &url[..end]
}

// a path candidate needs a slash or a file extension, and some letter
fn plausible_path(path: &str) -> bool {
    if !path.chars().any(|c| c.is_alphabetic()) {
        return false;
    }
    if path.contains('/') {
        return path.trim_matches('/').chars().any(|c| c != '.');
    }
    match path.rsplit_once('.') {
        Some((name, ext)) => {
            !name.is_empty()
                && !ext.is_empty()
                && ext.len() <= 10
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
        }
        None => false,
    }
}

// converts byte offsets of a line into char indices
struct CharIndex(Vec<usize>);

impl CharIndex {
    fn new(line: &str) -> Self {
        let mut map = vec![0; line.len() + 1];
        let mut chars = 0;
        for (byte, c) in line.char_indices() {
            for slot in &mut map[byte..byte + c.len_utf8()] {
                *slot = chars;
            }
            chars += 1;
        }
        map[line.len()] = chars;
        Self(map)
    }

    fn at(&self, byte: usize) -> usize {
        self.0[byte]
    }
}

pub fn find_links(line: &str) -> Vec<Link> {
    let index = CharIndex::new(line);
    let mut links = Vec::new();
    let mut taken: Vec<Range<usize>> = Vec::new();

    for m in URL.find_iter(line) {
        let url = trim_url(m.as_str());
        if url.len() <= m.as_str().find("://").unwrap_or(0) + 3 {
            continue;
        }
        let bytes = m.start()..m.start() + url.len();
        taken.push(bytes.clone());
        links.push(Link {
            range: index.at(bytes.start)..index.at(bytes.end),
            kind: LinkKind::Url(url.to_string()),
        });
    }

    for caps in PATH.captures_iter(line) {
        let whole = caps.get(0).unwrap();
        let path = caps.name("path").unwrap().as_str();
        if taken
            .iter()
            .any(|t| t.start < whole.end() && whole.start() < t.end)
            || !plausible_path(path)
        {
            continue;
        }
        let number = |name| caps.name(name).and_then(|n| n.as_str().parse().ok());
        links.push(Link {
            range: index.at(whole.start())..index.at(whole.end()),
            kind: LinkKind::Path {
                path: path.to_string(),
                line: number("line"),
                col: number("col"),
            },
        });
    }
    links.sort_by_key(|l| l.range.start);
    links
}

// the link covering a char index of the line
pub fn link_at(line: &str, at: usize) -> Option<Link> {
    find_links(line)
        .into_iter()
        .find(|link| link.range.contains(&at))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(p: &str, line: Option<usize>, col: Option<usize>) -> LinkKind {
        LinkKind::Path {
            path: p.into(),
            line,
            col,
        }
    }

    #[test]
    fn finds_urls_and_trims_punctuation() {
        let links = find_links("see https://example.com/a?b=1, or (http://x.org/p).");
        assert_eq!(links.len(), 2);
        assert_eq!(
            links[0].kind,
            LinkKind::Url("https://example.com/a?b=1".into())
        );
        assert_eq!(links[1].kind, LinkKind::Url("http://x.org/p".into()));
        assert_eq!(links[0].range, 4..29);
    }

    #[test]
    fn keeps_balanced_parens_in_urls() {
        let links = find_links("https://en.wikipedia.org/wiki/Rust_(language)");
        assert_eq!(
            links[0].kind,
            LinkKind::Url("https://en.wikipedia.org/wiki/Rust_(language)".into())
        );
    }

    #[test]
    fn paths_with_line_and_column() {
        let links = find_links("  --> src/main.rs:10:5");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, path("src/main.rs", Some(10), Some(5)));
        assert_eq!(links[0].range, 6..22);
        let links = find_links("error in ./a/b.py:7: boom");
        assert_eq!(links[0].kind, path("./a/b.py", Some(7), None));
    }

    #[test]
    fn absolute_home_and_bare_files() {
        let links = find_links("/usr/local/bin/x ~/notes/todo.md Cargo.toml");
        let kinds: Vec<_> = links.into_iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            [
                path("/usr/local/bin/x", None, None),
                path("~/notes/todo.md", None, None),
                path("Cargo.toml", None, None),
            ]
        );
    }

    #[test]
    fn plain_words_and_numbers_are_not_paths() {
        assert!(find_links("hello world 1.5 v2 --release -rw-r--r-- 12:30").is_empty());
        assert!(find_links("... ./ ../").is_empty());
    }

    #[test]
    fn paths_inside_urls_are_not_duplicated() {
        let links = find_links("https://example.com/dir/file.txt");
        assert_eq!(links.len(), 1);
    }

    #[test]
    fn lookup_by_char_index_handles_unicode() {
        let line = "\u{e8}\u{e8} src/lib.rs:3";
        let link = link_at(line, 5).unwrap();
        assert_eq!(link.kind, path("src/lib.rs", Some(3), None));
        assert_eq!(link.range, 3..15);
        assert!(link_at(line, 1).is_none());
        assert!(link_at(line, 15).is_none());
    }

    #[test]
    fn quoted_and_bracketed_paths() {
        let links = find_links("open \"src/a.rs\" and (lib/b.rs:2)");
        let kinds: Vec<_> = links.into_iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            [
                path("src/a.rs", None, None),
                path("lib/b.rs", Some(2), None)
            ]
        );
    }
}
