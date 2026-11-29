use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use regex::Regex;

use crate::task::Matcher;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
    Info,
}

// a location found in task output, the path as printed
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub path: String,
    // 1 based
    pub line: usize,
    pub col: usize,
    pub level: Level,
    pub message: String,
}

// a clickable stretch of one output line
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineLink {
    // char indices into the line, end exclusive
    pub range: Range<usize>,
    pub path: String,
    pub line: usize,
    pub col: Option<usize>,
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}

static RUST_HEAD: LazyLock<Regex> = LazyLock::new(|| re(r"^(error|warning)(?:\[[^\]]+\])?: (.*)$"));
static RUST_ARROW: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\s*--> (?P<path>[^\s:][^:]*):(?P<line>\d+):(?P<col>\d+)"));
static RUST_PANIC: LazyLock<Regex> =
    LazyLock::new(|| re(r"panicked at (?P<path>[^\s:][^:]*):(?P<line>\d+):(?P<col>\d+)"));
static GO: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^\s*(?P<path>(?:\./)?[\w./\-]+\.go):(?P<line>\d+)(?::(?P<col>\d+))?:\s*(?P<msg>.*)$")
});
static TSC_PAREN: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(?P<path>[^\s(][^(]*)\((?P<line>\d+),(?P<col>\d+)\): (?P<sev>error|warning) (?P<msg>.*)$")
});
static TSC_PRETTY: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(?P<path>[^\s:][^:]*):(?P<line>\d+):(?P<col>\d+) - (?P<sev>error|warning) (?P<msg>.*)$")
});
static ESLINT_HEAD: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(?P<path>(?:/|\./|\w)[^\s]*\.[A-Za-z]+)$"));
static ESLINT_ROW: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\s+(?P<line>\d+):(?P<col>\d+)\s+(?P<sev>error|warning)\s+(?P<msg>.*)$"));
static PY_FRAME: LazyLock<Regex> = LazyLock::new(|| {
    re(r#"^\s*File "(?P<path>[^"]+)", line (?P<line>\d+)(?:, in (?P<func>.*))?$"#)
});
static PY_EXCEPTION: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(?P<msg>[A-Za-z_][\w.]*(?:Error|Exception|Exit|Interrupt|Warning)(?::.*)?)$")
});
static PYTEST: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(?P<path>[\w./\-]+\.py):(?P<line>\d+): (?P<msg>\S.*)$"));
static GENERIC: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^\s*(?P<path>[^\s:()]+):(?P<line>\d+)(?::(?P<col>\d+))?:\s*(?:(?P<sev>error|warning|info|note|fatal error)\s*:\s*)?(?P<msg>\S.*)$",
    )
});

fn num(caps: &regex::Captures, name: &str) -> Option<usize> {
    caps.name(name)?.as_str().parse().ok()
}

fn level_of(text: Option<&str>) -> Level {
    match text {
        Some("warning") => Level::Warning,
        Some("info") | Some("note") => Level::Info,
        _ => Level::Error,
    }
}

// char index of a byte offset
fn chars_before(line: &str, byte: usize) -> usize {
    line[..byte].chars().count()
}

fn link_of(line: &str, caps: &regex::Captures, last: &str) -> Option<LineLink> {
    let path = caps.name("path")?;
    let end = caps.name(last)?.end();
    Some(LineLink {
        range: chars_before(line, path.start())..chars_before(line, end),
        path: path.as_str().to_string(),
        line: num(caps, "line")?,
        col: num(caps, "col"),
    })
}

// the clickable locations of one output line for a matcher
pub fn line_links(matcher: Matcher, line: &str) -> Vec<LineLink> {
    let mut out = Vec::new();
    let mut push = |link: Option<LineLink>| out.extend(link);
    match matcher {
        Matcher::None => {}
        Matcher::Rust => {
            if let Some(caps) = RUST_ARROW.captures(line) {
                push(link_of(line, &caps, "col"));
            } else if let Some(caps) = RUST_PANIC.captures(line) {
                push(link_of(line, &caps, "col"));
            }
        }
        Matcher::Go => {
            if let Some(caps) = GO.captures(line) {
                push(link_of(
                    line,
                    &caps,
                    if caps.name("col").is_some() {
                        "col"
                    } else {
                        "line"
                    },
                ));
            }
        }
        Matcher::Typescript => {
            if let Some(caps) = TSC_PAREN.captures(line) {
                push(link_of(line, &caps, "col").map(|mut l| {
                    // the closing parenthesis belongs to the link
                    l.range.end += 1;
                    l
                }));
            } else if let Some(caps) = TSC_PRETTY.captures(line) {
                push(link_of(line, &caps, "col"));
            }
        }
        Matcher::Python => {
            if let Some(caps) = PY_FRAME.captures(line) {
                push(link_of(line, &caps, "line"));
            } else if let Some(caps) = PYTEST.captures(line) {
                push(link_of(line, &caps, "line"));
            }
        }
        Matcher::Generic => {
            if let Some(caps) = GENERIC.captures(line) {
                push(link_of(
                    line,
                    &caps,
                    if caps.name("col").is_some() {
                        "col"
                    } else {
                        "line"
                    },
                ));
            }
        }
    }
    out
}

// frames of Python tracebacks inside these are not the user's code
fn foreign_python(path: &str) -> bool {
    path.starts_with('<') || path.contains("site-packages") || path.contains("/lib/python")
}

// collects the problems of a whole output, matchers that span lines keep state
pub fn scan(matcher: Matcher, lines: &[String]) -> Vec<Problem> {
    let mut out: Vec<Problem> = Vec::new();
    // rustc: the message waits for the arrow line
    let mut pending: Option<(Level, String)> = None;
    // eslint: the file of the rows below it
    let mut file: Option<String> = None;
    // python: frames of the current traceback
    let mut frames: Vec<usize> = Vec::new();
    let mut panic: Option<usize> = None;
    for line in lines {
        let plain = line.trim_end();
        match matcher {
            Matcher::None => {}
            Matcher::Rust => {
                if let Some(ix) = panic.take()
                    && !plain.is_empty()
                {
                    out[ix].message = format!("panicked: {}", plain.trim());
                    continue;
                }
                if let Some(caps) = RUST_HEAD.captures(plain) {
                    let level = level_of(Some(&caps[1]));
                    pending = Some((level, caps[2].to_string()));
                } else if let Some(caps) = RUST_ARROW.captures(plain) {
                    if let Some((level, message)) = pending.take() {
                        out.push(Problem {
                            path: caps["path"].to_string(),
                            line: num(&caps, "line").unwrap_or(1),
                            col: num(&caps, "col").unwrap_or(1),
                            level,
                            message,
                        });
                    }
                } else if let Some(caps) = RUST_PANIC.captures(plain) {
                    panic = Some(out.len());
                    out.push(Problem {
                        path: caps["path"].to_string(),
                        line: num(&caps, "line").unwrap_or(1),
                        col: num(&caps, "col").unwrap_or(1),
                        level: Level::Error,
                        message: "panicked".into(),
                    });
                }
            }
            Matcher::Go => {
                if let Some(caps) = GO.captures(plain) {
                    out.push(Problem {
                        path: caps["path"].to_string(),
                        line: num(&caps, "line").unwrap_or(1),
                        col: num(&caps, "col").unwrap_or(1),
                        level: Level::Error,
                        message: caps["msg"].to_string(),
                    });
                }
            }
            Matcher::Typescript => {
                let caps = TSC_PAREN
                    .captures(plain)
                    .or_else(|| TSC_PRETTY.captures(plain));
                if let Some(caps) = caps {
                    out.push(Problem {
                        path: caps["path"].to_string(),
                        line: num(&caps, "line").unwrap_or(1),
                        col: num(&caps, "col").unwrap_or(1),
                        level: level_of(Some(&caps["sev"])),
                        message: caps["msg"].to_string(),
                    });
                } else if let Some(caps) = ESLINT_ROW.captures(plain) {
                    if let Some(path) = &file {
                        out.push(Problem {
                            path: path.clone(),
                            line: num(&caps, "line").unwrap_or(1),
                            col: num(&caps, "col").unwrap_or(1),
                            level: level_of(Some(&caps["sev"])),
                            message: caps["msg"]
                                .split("  ")
                                .next()
                                .unwrap_or("")
                                .trim()
                                .to_string(),
                        });
                    }
                } else if let Some(caps) = ESLINT_HEAD.captures(plain) {
                    file = Some(caps["path"].to_string());
                }
            }
            Matcher::Python => {
                if let Some(caps) = PY_FRAME.captures(plain) {
                    if !foreign_python(&caps["path"]) {
                        frames.push(out.len());
                        out.push(Problem {
                            path: caps["path"].to_string(),
                            line: num(&caps, "line").unwrap_or(1),
                            col: 1,
                            level: Level::Error,
                            message: caps
                                .name("func")
                                .map_or(String::new(), |f| format!("in {}", f.as_str())),
                        });
                    }
                } else if let Some(caps) = PY_EXCEPTION.captures(plain) {
                    for ix in frames.drain(..) {
                        out[ix].message = caps["msg"].to_string();
                    }
                } else if let Some(caps) = PYTEST.captures(plain) {
                    out.push(Problem {
                        path: caps["path"].to_string(),
                        line: num(&caps, "line").unwrap_or(1),
                        col: 1,
                        level: Level::Error,
                        message: caps["msg"].to_string(),
                    });
                }
            }
            Matcher::Generic => {
                if let Some(caps) = GENERIC.captures(plain) {
                    out.push(Problem {
                        path: caps["path"].to_string(),
                        line: num(&caps, "line").unwrap_or(1),
                        col: num(&caps, "col").unwrap_or(1),
                        level: level_of(caps.name("sev").map(|s| s.as_str())),
                        message: caps["msg"].to_string(),
                    });
                }
            }
        }
    }
    let mut seen = Vec::new();
    out.retain(|p| {
        let key = (p.path.clone(), p.line, p.col, p.message.clone());
        let fresh = !seen.contains(&key);
        seen.push(key);
        fresh
    });
    out
}

// the file a printed path points to: against the task directory, then the root
pub fn resolve(path: &str, cwd: &Path, root: &Path) -> Option<PathBuf> {
    let path = Path::new(path);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    [cwd, root]
        .iter()
        .map(|base| base.join(path))
        .find(|candidate| candidate.is_file())
        .map(|p| std::fs::canonicalize(&p).unwrap_or(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_string).collect()
    }

    fn problem(path: &str, line: usize, col: usize, level: Level, message: &str) -> Problem {
        Problem {
            path: path.into(),
            line,
            col,
            level,
            message: message.into(),
        }
    }

    #[test]
    fn rustc_messages_pair_with_their_arrow() {
        let out = "   Compiling x v0.1.0\nerror[E0308]: mismatched types\n --> src/main.rs:4:5\n  |\n4 |     1\n\nwarning: unused variable: `y`\n  --> src/lib.rs:2:9\n\nwarning: `x` (lib) generated 1 warning\nerror: aborting due to 1 previous error\n";
        assert_eq!(
            scan(Matcher::Rust, &lines(out)),
            [
                problem("src/main.rs", 4, 5, Level::Error, "mismatched types"),
                problem("src/lib.rs", 2, 9, Level::Warning, "unused variable: `y`"),
            ]
        );
    }

    #[test]
    fn rust_panics_take_the_next_line_as_message() {
        let out = "thread 'tests::x' panicked at src/lib.rs:12:9:\nassertion failed: a == b\nnote: run with RUST_BACKTRACE=1";
        assert_eq!(
            scan(Matcher::Rust, &lines(out)),
            [problem(
                "src/lib.rs",
                12,
                9,
                Level::Error,
                "panicked: assertion failed: a == b"
            )]
        );
    }

    #[test]
    fn rust_links_cover_path_line_and_column() {
        let links = line_links(Matcher::Rust, "  --> src/main.rs:10:5");
        assert_eq!(
            links,
            [LineLink {
                range: 6..22,
                path: "src/main.rs".into(),
                line: 10,
                col: Some(5)
            }]
        );
        assert!(line_links(Matcher::Rust, "no location here").is_empty());
    }

    #[test]
    fn go_errors_with_and_without_columns() {
        let out =
            "# example/pkg\n./main.go:10:2: undefined: x\n    main_test.go:12: got 1, want 2\n";
        let found = scan(Matcher::Go, &lines(out));
        assert_eq!(
            found[0],
            problem("./main.go", 10, 2, Level::Error, "undefined: x")
        );
        assert_eq!(
            found[1],
            problem("main_test.go", 12, 1, Level::Error, "got 1, want 2")
        );
        let links = line_links(Matcher::Go, "./main.go:10:2: undefined: x");
        assert_eq!(links[0].range, 0..14);
    }

    #[test]
    fn tsc_and_eslint() {
        let out = "src/a.ts(3,7): error TS2322: Type 'string' is not assignable.\nsrc/b.ts:4:1 - warning TS6133: unused.\n/p/lib/c.js\n  5:3  error  'x' is not defined  no-undef\n  9:1  warning  Unexpected console  no-console\n";
        let found = scan(Matcher::Typescript, &lines(out));
        assert_eq!(found.len(), 4);
        assert_eq!(found[0].path, "src/a.ts");
        assert_eq!((found[0].line, found[0].col), (3, 7));
        assert_eq!(found[1].level, Level::Warning);
        assert_eq!(
            found[2],
            problem("/p/lib/c.js", 5, 3, Level::Error, "'x' is not defined")
        );
        assert_eq!(found[3].level, Level::Warning);
        let link = &line_links(Matcher::Typescript, "src/a.ts(3,7): error TS2322: x")[0];
        assert_eq!(link.range, 0..13);
        assert_eq!((link.line, link.col), (3, Some(7)));
    }

    #[test]
    fn python_tracebacks_and_pytest_lines() {
        let out = "Traceback (most recent call last):\n  File \"app.py\", line 7, in <module>\n    main()\n  File \"/usr/lib/python3/site-packages/x.py\", line 1, in f\n  File \"app.py\", line 3, in main\nValueError: bad\ntests/test_a.py:12: AssertionError\n";
        let found = scan(Matcher::Python, &lines(out));
        assert_eq!(
            found,
            [
                problem("app.py", 7, 1, Level::Error, "ValueError: bad"),
                problem("app.py", 3, 1, Level::Error, "ValueError: bad"),
                problem("tests/test_a.py", 12, 1, Level::Error, "AssertionError"),
            ]
        );
        let link = &line_links(Matcher::Python, "  File \"app.py\", line 7, in <module>")[0];
        assert_eq!(link.range, 8..23);
        assert_eq!(link.line, 7);
    }

    #[test]
    fn generic_matches_gcc_style() {
        let found = scan(
            Matcher::Generic,
            &lines(
                "main.c:3:5: error: expected ';'\nutil.c:9: warning: unused\nfoo.c:1:1: note: here",
            ),
        );
        assert_eq!(
            found[0],
            problem("main.c", 3, 5, Level::Error, "expected ';'")
        );
        assert_eq!(found[1].level, Level::Warning);
        assert_eq!(found[2].level, Level::Info);
        assert!(scan(Matcher::None, &lines("main.c:3:5: error: x")).is_empty());
    }

    #[test]
    fn repeated_problems_are_dropped() {
        let found = scan(Matcher::Go, &lines("a.go:1:1: x\na.go:1:1: x"));
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn paths_resolve_against_cwd_then_root() {
        let fx = crate::fixture::Fixture::new("resolve");
        fx.write("sub/a.rs", "");
        fx.write("b.rs", "");
        let root = fx.path();
        let cwd = root.join("sub");
        assert!(resolve("a.rs", &cwd, root).unwrap().ends_with("sub/a.rs"));
        assert!(resolve("b.rs", &cwd, root).unwrap().ends_with("b.rs"));
        assert!(resolve("missing.rs", &cwd, root).is_none());
    }
}
