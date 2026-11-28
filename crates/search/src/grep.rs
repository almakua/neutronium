use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use grep_matcher::Matcher as _;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{BinaryDetection, SearcherBuilder, sinks::Lossy};
use ignore::{WalkBuilder, WalkState, overrides::OverrideBuilder};
use regex::{Regex, RegexBuilder};

// a search stops reporting after this many matches
pub const MAX_MATCHES: usize = 10_000;
// lines longer than this are cut for display, matches past the cut are dropped
const MAX_LINE_BYTES: usize = 2_000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub pattern: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
    // comma separated globs, empty means everything
    pub include: String,
    pub exclude: String,
}

// the regex both the search and the replacement use, an error is shown to the user
pub fn build_regex(query: &Query) -> Result<Regex, String> {
    if query.pattern.is_empty() {
        return Err("empty query".into());
    }
    let mut pattern = if query.regex {
        query.pattern.clone()
    } else {
        regex::escape(&query.pattern)
    };
    if query.whole_word {
        pattern = format!(r"\b(?:{pattern})\b");
    }
    RegexBuilder::new(&pattern)
        .case_insensitive(!query.case_sensitive)
        .multi_line(true)
        .build()
        .map_err(|e| e.to_string())
}

// one match with the text of its line
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineMatch {
    // 1 based
    pub line: usize,
    // 1 based, in chars
    pub col: usize,
    pub text: String,
    // byte range of the match inside `text`
    pub range: Range<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMatches {
    pub path: PathBuf,
    pub matches: Vec<LineMatch>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub matches: usize,
    pub files: usize,
    // stopped at MAX_MATCHES
    pub truncated: bool,
    pub cancelled: bool,
}

fn globs(text: &str) -> Vec<String> {
    text.split(',')
        .map(|g| g.trim().trim_start_matches("./"))
        .filter(|g| !g.is_empty())
        .map(str::to_string)
        .collect()
}

// a bare name or folder covers what is inside it too
fn glob_forms(glob: &str) -> Vec<String> {
    let glob = glob.trim_end_matches('/');
    if glob.ends_with("**") {
        vec![glob.to_string()]
    } else {
        vec![glob.to_string(), format!("{glob}/**")]
    }
}

fn overrides(root: &Path, query: &Query) -> Result<ignore::overrides::Override, String> {
    let mut builder = OverrideBuilder::new(root);
    for glob in globs(&query.include) {
        for form in glob_forms(&glob) {
            builder.add(&form).map_err(|e| format!("{glob}: {e}"))?;
        }
    }
    for glob in globs(&query.exclude) {
        for form in glob_forms(&glob) {
            builder
                .add(&format!("!{form}"))
                .map_err(|e| format!("{glob}: {e}"))?;
        }
    }
    builder.build().map_err(|e| e.to_string())
}

fn char_col(text: &str, byte: usize) -> usize {
    text[..byte].chars().count() + 1
}

// cuts at a char boundary
fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

// walks the root in parallel and reports matches file by file as they are found
// `cancel` stops the walk early, the callback may run on several threads at once
pub fn search(
    root: &Path,
    query: &Query,
    cancel: &AtomicBool,
    on_file: &(dyn Fn(FileMatches) + Sync),
) -> Result<Summary, String> {
    let regex = build_regex(query)?;
    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(!query.case_sensitive)
        .multi_line(true)
        .build(regex.as_str())
        .map_err(|e| e.to_string())?;
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .follow_links(false)
        .require_git(false)
        .overrides(overrides(root, query)?)
        .filter_entry(|entry| entry.file_name() != ".git");

    let total = AtomicUsize::new(0);
    let files = AtomicUsize::new(0);
    let truncated = AtomicBool::new(false);
    let failed: Mutex<Option<String>> = Mutex::new(None);
    builder.build_parallel().run(|| {
        let mut searcher = SearcherBuilder::new()
            .line_number(true)
            .binary_detection(BinaryDetection::quit(0))
            .build();
        let (matcher, total, files, truncated) = (&matcher, &total, &files, &truncated);
        let failed = &failed;
        Box::new(move |entry| {
            if cancel.load(Ordering::Relaxed) || truncated.load(Ordering::Relaxed) {
                return WalkState::Quit;
            }
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                return WalkState::Continue;
            }
            let mut found: Vec<LineMatch> = Vec::new();
            let result = searcher.search_path(
                matcher,
                entry.path(),
                Lossy(|number, line| {
                    let line = line.trim_end_matches(['\n', '\r']);
                    let line = cut(line, MAX_LINE_BYTES);
                    let _ = matcher.find_iter(line.as_bytes(), |m| {
                        if m.start() < m.end() {
                            found.push(LineMatch {
                                line: number as usize,
                                col: char_col(line, m.start()),
                                text: line.to_string(),
                                range: m.start()..m.end(),
                            });
                        }
                        true
                    });
                    Ok(!cancel.load(Ordering::Relaxed))
                }),
            );
            if let Err(err) = result {
                // unreadable files are skipped, only a bad pattern is worth reporting
                if let Ok(mut slot) = failed.lock() {
                    slot.get_or_insert_with(|| err.to_string());
                }
                return WalkState::Continue;
            }
            if found.is_empty() {
                return WalkState::Continue;
            }
            let before = total.fetch_add(found.len(), Ordering::Relaxed);
            if before + found.len() > MAX_MATCHES {
                found.truncate(MAX_MATCHES.saturating_sub(before));
                truncated.store(true, Ordering::Relaxed);
            }
            if !found.is_empty() {
                files.fetch_add(1, Ordering::Relaxed);
                on_file(FileMatches {
                    path: entry.path().to_path_buf(),
                    matches: found,
                });
            }
            WalkState::Continue
        })
    });
    let total = total.load(Ordering::Relaxed);
    Ok(Summary {
        matches: total.min(MAX_MATCHES),
        files: files.load(Ordering::Relaxed),
        truncated: truncated.load(Ordering::Relaxed),
        cancelled: cancel.load(Ordering::Relaxed),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("neu-grep-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/deep")).unwrap();
        fs::create_dir_all(dir.join("docs")).unwrap();
        fs::create_dir_all(dir.join("target")).unwrap();
        fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        fs::write(
            dir.join("src/a.rs"),
            "fn Needle() {}\nlet needle = 1;\nneedles\n",
        )
        .unwrap();
        fs::write(dir.join("src/deep/b.rs"), "// needle needle\n").unwrap();
        fs::write(dir.join("docs/c.md"), "a needle in docs\n").unwrap();
        fs::write(dir.join("target/d.rs"), "needle\n").unwrap();
        fs::write(dir.join("bin.dat"), b"needle\0binary").unwrap();
        dir
    }

    fn run(dir: &Path, query: &Query) -> (Vec<FileMatches>, Summary) {
        let out = Mutex::new(Vec::new());
        let summary = search(dir, query, &AtomicBool::new(false), &|f| {
            out.lock().unwrap().push(f)
        })
        .unwrap();
        let mut files = out.into_inner().unwrap();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        (files, summary)
    }

    fn rel(dir: &Path, f: &FileMatches) -> String {
        f.path
            .strip_prefix(dir)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    fn q(pattern: &str) -> Query {
        Query {
            pattern: pattern.into(),
            ..Default::default()
        }
    }

    #[test]
    fn finds_matches_skipping_ignored_and_binary() {
        let dir = fixture("basic");
        let (files, summary) = run(&dir, &q("needle"));
        let names: Vec<String> = files.iter().map(|f| rel(&dir, f)).collect();
        assert_eq!(names, vec!["docs/c.md", "src/a.rs", "src/deep/b.rs"]);
        // a.rs: Needle, needle, needles; b.rs: two on one line; c.md: one
        assert_eq!(summary.matches, 3 + 2 + 1);
        assert_eq!(summary.files, 3);
        assert!(!summary.truncated);
        let b = files
            .iter()
            .find(|f| rel(&dir, f) == "src/deep/b.rs")
            .unwrap();
        assert_eq!(b.matches[1].col, 11);
        assert_eq!(b.matches[1].range, 10..16);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn case_word_and_regex_toggles() {
        let dir = fixture("toggles");
        let case = Query {
            case_sensitive: true,
            ..q("needle")
        };
        assert_eq!(run(&dir, &case).1.matches, 5);
        let word = Query {
            whole_word: true,
            case_sensitive: true,
            ..q("needle")
        };
        // needles does not count
        assert_eq!(run(&dir, &word).1.matches, 4);
        // `needles` in a.rs and the last `needle` of b.rs
        let re = Query {
            regex: true,
            ..q(r"needles?$")
        };
        assert_eq!(run(&dir, &re).1.matches, 2);
        // literal mode does not interpret the pattern
        assert_eq!(run(&dir, &q(r"needles?$")).1.matches, 0);
        assert!(
            search(
                &dir,
                &Query {
                    regex: true,
                    ..q("(")
                },
                &AtomicBool::new(false),
                &|_| {}
            )
            .is_err()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn include_and_exclude_globs() {
        let dir = fixture("globs");
        let only_rs = Query {
            include: "*.rs".into(),
            ..q("needle")
        };
        let (files, _) = run(&dir, &only_rs);
        assert_eq!(files.len(), 2);
        let folder = Query {
            include: "src".into(),
            ..q("needle")
        };
        assert_eq!(run(&dir, &folder).0.len(), 2);
        let deep = Query {
            include: "src/deep/**".into(),
            ..q("needle")
        };
        assert_eq!(run(&dir, &deep).0.len(), 1);
        let skip = Query {
            exclude: "docs, deep".into(),
            ..q("needle")
        };
        let (files, _) = run(&dir, &skip);
        assert_eq!(
            files.iter().map(|f| rel(&dir, f)).collect::<Vec<_>>(),
            vec!["src/a.rs"]
        );
        let both = Query {
            include: "*.rs".into(),
            exclude: "src/deep".into(),
            ..q("needle")
        };
        assert_eq!(run(&dir, &both).0.len(), 1);
        assert!(
            overrides(
                &dir,
                &Query {
                    include: "[".into(),
                    ..q("x")
                }
            )
            .is_err()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn results_are_capped() {
        let dir = std::env::temp_dir().join(format!("neu-grep-cap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for n in 0..30 {
            fs::write(dir.join(format!("f{n}.txt")), "x\n".repeat(500)).unwrap();
        }
        let (files, summary) = run(&dir, &q("x"));
        assert!(summary.truncated);
        assert_eq!(summary.matches, MAX_MATCHES);
        assert_eq!(
            files.iter().map(|f| f.matches.len()).sum::<usize>(),
            MAX_MATCHES
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_stops_the_walk() {
        let dir = std::env::temp_dir().join(format!("neu-grep-cancel-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for n in 0..400 {
            fs::write(dir.join(format!("f{n}.txt")), "hit\n").unwrap();
        }
        let cancel = AtomicBool::new(false);
        let seen = AtomicUsize::new(0);
        let summary = search(&dir, &q("hit"), &cancel, &|_| {
            if seen.fetch_add(1, Ordering::Relaxed) == 0 {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .unwrap();
        assert!(summary.cancelled);
        assert!(seen.load(Ordering::Relaxed) < 400);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unicode_columns_count_chars() {
        let dir = std::env::temp_dir().join(format!("neu-grep-uni-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("u.txt"), "héllo wörld\n").unwrap();
        let (files, _) = run(&dir, &q("wörld"));
        assert_eq!(files[0].matches[0].col, 7);
        let _ = fs::remove_dir_all(&dir);
    }
}
