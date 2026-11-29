use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use regex::Regex;

use crate::command::{Framework, RustTarget, locate_rust};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
    Skipped,
}

// one test as reported by a runner
#[derive(Clone, Debug, PartialEq)]
pub struct TestResult {
    // cargo: path from the crate root, pytest: path inside the file, go: the function,
    // jest and vitest: the full name
    pub id: String,
    // the file as the runner printed it, cargo gives the entry file of the test target
    pub file: Option<String>,
    pub outcome: Outcome,
    pub duration_ms: Option<f64>,
    pub output: String,
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}

static ANSI: LazyLock<Regex> = LazyLock::new(|| re("\x1b\\[[0-9;?]*[A-Za-z]"));
static CARGO_RUNNING: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\s*Running (?:unittests )?(?P<src>\S+) \("));
static CARGO_TEST: LazyLock<Regex> =
    LazyLock::new(|| re(r"^test (?P<id>.+?) \.\.\. (?P<res>ok|FAILED|ignored)\b"));
static CARGO_FAIL_HEAD: LazyLock<Regex> = LazyLock::new(|| re(r"^---- (?P<id>.+?) stdout ----$"));
static PYTEST_ROW: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?P<res>PASSED|FAILED|ERROR|XFAIL|XPASS)\s+(?P<file>\S+?)::(?P<id>\S+)(?: - (?P<msg>.*))?$",
    )
});
static PYTEST_HEAD: LazyLock<Regex> = LazyLock::new(|| re(r"^_{3,} (?P<name>.+?) _{3,}$"));
static GO_RUN: LazyLock<Regex> =
    LazyLock::new(|| re(r"^=== (?:RUN|CONT|NAME|PAUSE)\s+(?P<name>\S+)"));
static GO_RESULT: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\s*--- (?P<res>PASS|FAIL|SKIP): (?P<name>\S+) \((?P<secs>[\d.]+)s\)"));

pub fn strip_ansi(text: &str) -> String {
    ANSI.replace_all(text, "").into_owned()
}

// results from the output of a run, `json` is the file of reporters that write one
pub fn parse(framework: Framework, output: &str, json: Option<&str>) -> Vec<TestResult> {
    match framework {
        Framework::Cargo => parse_cargo(output),
        Framework::Pytest => parse_pytest(output),
        Framework::Go => parse_go(output),
        Framework::Jest | Framework::Vitest => json.map(parse_jest).unwrap_or_default(),
    }
}

pub fn parse_cargo(output: &str) -> Vec<TestResult> {
    let mut out: Vec<TestResult> = Vec::new();
    let mut entry: Option<String> = None;
    let mut failure: Option<(String, String)> = None;
    let mut failures: Vec<(String, String)> = Vec::new();
    for line in output.lines() {
        let line = line.trim_end();
        if let Some(caps) = CARGO_RUNNING.captures(line) {
            entry = Some(caps["src"].to_string());
            continue;
        }
        if line.starts_with("Doc-tests ") {
            entry = None;
            continue;
        }
        if let Some(caps) = CARGO_FAIL_HEAD.captures(line) {
            failures.extend(failure.take());
            failure = Some((caps["id"].to_string(), String::new()));
            continue;
        }
        if let Some((_, text)) = failure.as_mut() {
            if line == "failures:" {
                failures.extend(failure.take());
            } else {
                text.push_str(line);
                text.push('\n');
                continue;
            }
        }
        if let Some(caps) = CARGO_TEST.captures(line) {
            let id = caps["id"].to_string();
            // doc tests are named `path - item (line n)`
            let file = match id.split_once(" - ") {
                Some((path, _)) => Some(path.to_string()),
                None => entry.clone(),
            };
            out.push(TestResult {
                id,
                file,
                outcome: match &caps["res"] {
                    "ok" => Outcome::Passed,
                    "FAILED" => Outcome::Failed,
                    _ => Outcome::Skipped,
                },
                duration_ms: None,
                output: String::new(),
            });
        }
    }
    failures.extend(failure.take());
    for (id, text) in failures {
        if let Some(result) = out.iter_mut().rev().find(|r| r.id == id) {
            result.output = text.trim().to_string();
        }
    }
    out
}

pub fn parse_pytest(output: &str) -> Vec<TestResult> {
    let mut out: Vec<TestResult> = Vec::new();
    let mut sections: Vec<(String, String)> = Vec::new();
    let mut open: Option<(String, String)> = None;
    for line in output.lines() {
        let line = line.trim_end();
        if line.starts_with("====") {
            sections.extend(open.take());
        } else if let Some(caps) = PYTEST_HEAD.captures(line) {
            sections.extend(open.take());
            open = Some((caps["name"].to_string(), String::new()));
            continue;
        } else if let Some((_, text)) = open.as_mut() {
            text.push_str(line);
            text.push('\n');
            continue;
        }
        if let Some(caps) = PYTEST_ROW.captures(line) {
            let outcome = match &caps["res"] {
                "PASSED" | "XPASS" => Outcome::Passed,
                "XFAIL" => Outcome::Skipped,
                _ => Outcome::Failed,
            };
            out.push(TestResult {
                id: caps["id"].to_string(),
                file: Some(caps["file"].to_string()),
                outcome,
                duration_ms: None,
                output: caps
                    .name("msg")
                    .map_or(String::new(), |m| m.as_str().to_string()),
            });
        }
    }
    sections.extend(open.take());
    for result in out.iter_mut().filter(|r| r.outcome == Outcome::Failed) {
        // headers use dots between class and function
        let dotted = result.id.replace("::", ".");
        let leaf = result
            .id
            .rsplit("::")
            .next()
            .unwrap_or(&result.id)
            .to_string();
        let found = sections
            .iter()
            .find(|(name, _)| *name == dotted)
            .or_else(|| sections.iter().find(|(name, _)| *name == leaf));
        if let Some((_, text)) = found {
            result.output = text.trim().to_string();
        }
    }
    out
}

pub fn parse_go(output: &str) -> Vec<TestResult> {
    let mut out: Vec<TestResult> = Vec::new();
    let mut current: Option<String> = None;
    let mut logs: HashMap<String, Vec<String>> = HashMap::new();
    for line in output.lines() {
        let line = line.trim_end();
        if let Some(caps) = GO_RUN.captures(line) {
            current = Some(caps["name"].to_string());
            continue;
        }
        if let Some(caps) = GO_RESULT.captures(line) {
            let name = caps["name"].to_string();
            out.push(TestResult {
                outcome: match &caps["res"] {
                    "PASS" => Outcome::Passed,
                    "FAIL" => Outcome::Failed,
                    _ => Outcome::Skipped,
                },
                duration_ms: caps["secs"].parse::<f64>().ok().map(|s| s * 1000.0),
                output: logs.remove(&name).map(|l| l.join("\n")).unwrap_or_default(),
                id: name,
                file: None,
            });
            continue;
        }
        let summary = matches!(line, "PASS" | "FAIL")
            || line.starts_with("ok ")
            || line.starts_with("FAIL\t")
            || line.starts_with("FAIL ")
            || line.starts_with("? ");
        if let Some(name) = &current
            && !summary
            && !line.is_empty()
        {
            logs.entry(name.clone()).or_default().push(line.to_string());
        }
    }
    out
}

pub fn parse_jest(json: &str) -> Vec<TestResult> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for file in value["testResults"].as_array().into_iter().flatten() {
        let name = file["name"].as_str().map(str::to_string);
        for test in file["assertionResults"].as_array().into_iter().flatten() {
            // vitest starts the name with the empty title of the file
            let Some(id) = test["fullName"].as_str().map(str::trim) else {
                continue;
            };
            let outcome = match test["status"].as_str() {
                Some("passed") => Outcome::Passed,
                Some("failed") => Outcome::Failed,
                _ => Outcome::Skipped,
            };
            let output = test["failureMessages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m.as_str())
                .map(strip_ansi)
                .collect::<Vec<_>>()
                .join("\n");
            out.push(TestResult {
                id: id.to_string(),
                file: name.clone(),
                outcome,
                duration_ms: test["duration"].as_f64(),
                output,
            });
        }
    }
    out
}

// a result tied to a file on disk and the name of the test inside that file
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub file: Option<PathBuf>,
    pub local_id: String,
    pub result: TestResult,
}

// the file of a cargo test: the entry file of its target, or the module file the path leads to
fn rust_file(root: &Path, entry: &str, id: &str) -> Option<PathBuf> {
    let entry = root.join(entry);
    let base = entry.parent()?;
    let name = entry.file_name()?.to_string_lossy().into_owned();
    // integration tests and doc tests name their file
    if !base.ends_with("src") || !(name == "lib.rs" || name == "main.rs") {
        return entry.is_file().then_some(entry);
    }
    let mut modules: Vec<&str> = id.split("::").collect();
    modules.pop();
    let mut found = entry.clone();
    let mut dir = base.to_path_buf();
    for module in modules {
        let flat = dir.join(format!("{module}.rs"));
        let nested = dir.join(module).join("mod.rs");
        if flat.is_file() {
            found = flat;
        } else if nested.is_file() {
            found = nested;
        } else {
            break;
        }
        dir = dir.join(module);
    }
    found.is_file().then_some(found)
}

// the name of a cargo test inside its file: the module path of the file is removed
fn rust_local(file: &Path, id: &str) -> String {
    let prefix = locate_rust(file).map(|l| l.prefix).unwrap_or_default();
    match id.strip_prefix(&format!("{prefix}::")) {
        Some(rest) if !prefix.is_empty() => rest.to_string(),
        _ => id.to_string(),
    }
}

// test files of a Go module and the test functions in them
fn go_functions(root: &Path) -> HashMap<String, PathBuf> {
    let func = re(r"(?m)^func (Test\w*)\(");
    let mut out = HashMap::new();
    let mut stack = vec![root.to_path_buf()];
    let mut visited = 0;
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if !name.starts_with('.') && name != "vendor" && name != "node_modules" {
                    stack.push(path);
                }
            } else if name.ends_with("_test.go") && visited < 2000 {
                visited += 1;
                if let Ok(text) = fs::read_to_string(&path) {
                    for caps in func.captures_iter(&text) {
                        out.insert(caps[1].to_string(), path.clone());
                    }
                }
            }
        }
    }
    out
}

// ties results to files, `default` is the file a run was started from, used when the
// output does not say
pub fn place(
    framework: Framework,
    root: &Path,
    default: Option<&Path>,
    results: Vec<TestResult>,
) -> Vec<Placed> {
    let go = (framework == Framework::Go).then(|| go_functions(root));
    results
        .into_iter()
        .map(|result| {
            let (file, local_id) = match framework {
                Framework::Cargo => {
                    let file = result
                        .file
                        .as_deref()
                        .and_then(|entry| rust_file(root, entry, &result.id));
                    let local = match &file {
                        Some(f) => rust_local(f, &result.id),
                        None => result.id.clone(),
                    };
                    (file, local)
                }
                Framework::Pytest => (
                    result.file.as_deref().map(|f| root.join(f)),
                    result.id.clone(),
                ),
                Framework::Go => {
                    let top = result.id.split('/').next().unwrap_or(&result.id);
                    let file = go
                        .as_ref()
                        .and_then(|index| index.get(top).cloned())
                        .or_else(|| default.map(Path::to_path_buf));
                    (file, result.id.clone())
                }
                Framework::Jest | Framework::Vitest => {
                    (result.file.as_deref().map(PathBuf::from), result.id.clone())
                }
            };
            Placed {
                file,
                local_id,
                result,
            }
        })
        .collect()
}

// the kind of Rust target a run used, for the label of the panel
pub fn target_label(target: &RustTarget) -> String {
    match target {
        RustTarget::Lib => "lib".into(),
        RustTarget::Bin(name) => format!("bin {name}"),
        RustTarget::Test(name) => format!("test {name}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Fixture;

    const CARGO: &str = "   Compiling x v0.1.0\n     Running unittests src/lib.rs (target/debug/deps/x-abc)\n\nrunning 3 tests\ntest scan::tests::adds ... ok\ntest scan::tests::breaks ... FAILED\ntest scan::tests::later ... ignored\n\nfailures:\n\n---- scan::tests::breaks stdout ----\nthread 'scan::tests::breaks' panicked at src/scan.rs:9:9:\nassertion failed\n\nfailures:\n    scan::tests::breaks\n\ntest result: FAILED. 1 passed; 1 failed; 1 ignored\n\n     Running tests/api.rs (target/debug/deps/api-abc)\n\nrunning 1 test\ntest works ... ok\n\n   Doc-tests x\n\nrunning 1 test\ntest src/lib.rs - run (line 3) ... ok\n";

    #[test]
    fn cargo_output() {
        let results = parse_cargo(CARGO);
        assert_eq!(results.len(), 5);
        assert_eq!(results[0].id, "scan::tests::adds");
        assert_eq!(results[0].outcome, Outcome::Passed);
        assert_eq!(results[0].file.as_deref(), Some("src/lib.rs"));
        assert_eq!(results[1].outcome, Outcome::Failed);
        assert!(results[1].output.contains("panicked at src/scan.rs:9:9"));
        assert!(results[1].output.contains("assertion failed"));
        assert!(!results[1].output.contains("failures:"));
        assert_eq!(results[2].outcome, Outcome::Skipped);
        assert_eq!(results[3].file.as_deref(), Some("tests/api.rs"));
        assert_eq!(results[4].file.as_deref(), Some("src/lib.rs"));
    }

    #[test]
    fn pytest_summary_and_failure_sections() {
        let out = "==== FAILURES ====\n____ TestA.test_bad ____\n\n    def test_bad(self):\n>       assert 1 == 2\nE       assert 1 == 2\n\ntests/test_a.py:7: AssertionError\n==== short test summary info ====\nPASSED tests/test_a.py::test_ok\nFAILED tests/test_a.py::TestA::test_bad - assert 1 == 2\nSKIPPED [1] tests/test_a.py:3: skip\n==== 1 failed, 1 passed ====\n";
        let results = parse_pytest(out);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].id, "test_ok");
        assert_eq!(results[0].file.as_deref(), Some("tests/test_a.py"));
        assert_eq!(results[1].id, "TestA::test_bad");
        assert_eq!(results[1].outcome, Outcome::Failed);
        assert!(results[1].output.contains("assert 1 == 2"));
        assert!(results[1].output.contains("AssertionError"));
    }

    // output of the pytest 9 run on the fixture project
    #[test]
    fn real_pytest_output() {
        let out = "collected 2 items\n\ntests/test_a.py .F                                                       [100%]\n\n=================================== FAILURES ===================================\n______________________________ TestMath.test_bad _______________________________\n\nself = <test_a.TestMath object at 0x1073c6210>\n\n    def test_bad(self):\n>       assert add(1, 1) == 3\nE       assert 2 == 3\nE        +  where 2 = add(1, 1)\n\ntests/test_a.py:11: AssertionError\n==================================== PASSES ====================================\n=========================== short test summary info ============================\nPASSED tests/test_a.py::test_ok\nFAILED tests/test_a.py::TestMath::test_bad - assert 2 == 3\n========================= 1 failed, 1 passed in 0.02s ==========================\n";
        let results = parse_pytest(out);
        assert_eq!(results.len(), 2);
        assert_eq!(results[1].id, "TestMath::test_bad");
        assert!(results[1].output.contains("assert 2 == 3"));
        assert!(results[1].output.contains("tests/test_a.py:11"));
    }

    // json written by the vitest reporter
    #[test]
    fn real_vitest_json() {
        let json = r#"{"testResults":[{"assertionResults":[{"ancestorTitles":["","math"],"fullName":" math adds","status":"passed","title":"adds","duration":0,"failureMessages":[]},{"ancestorTitles":["","math"],"fullName":" math breaks","status":"failed","title":"breaks","duration":3,"failureMessages":["expected 2 to be 3 // Object.is equality"]}],"name":"/p/a.test.ts","status":"failed"}]}"#;
        let results = parse_jest(json);
        assert_eq!(results[0].id, "math adds");
        assert_eq!(results[1].id, "math breaks");
        assert_eq!(results[1].outcome, Outcome::Failed);
        assert_eq!(results[1].file.as_deref(), Some("/p/a.test.ts"));
    }

    #[test]
    fn go_verbose_output() {
        let out = "=== RUN   TestOk\n--- PASS: TestOk (0.00s)\n=== RUN   TestBad\n    a_test.go:12: got 1, want 2\n--- FAIL: TestBad (0.25s)\n=== RUN   TestBad/sub\n--- SKIP: TestBad/sub (0.00s)\nFAIL\nFAIL\texample/pkg\t0.3s\n";
        let results = parse_go(out);
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].outcome, Outcome::Passed);
        assert_eq!(results[1].id, "TestBad");
        assert_eq!(results[1].duration_ms, Some(250.0));
        assert_eq!(results[1].output, "    a_test.go:12: got 1, want 2");
        assert_eq!(results[2].outcome, Outcome::Skipped);
    }

    #[test]
    fn jest_and_vitest_json() {
        let json = r#"{"testResults":[{"name":"/p/a.test.ts","assertionResults":[
            {"fullName":"math adds","status":"passed","duration":3.5,"failureMessages":[]},
            {"fullName":"math breaks","status":"failed","duration":1,"failureMessages":["\u001b[31mexpected 1\u001b[39m"]},
            {"fullName":"math later","status":"pending","duration":null,"failureMessages":[]}]}]}"#;
        let results = parse(Framework::Jest, "", Some(json));
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].duration_ms, Some(3.5));
        assert_eq!(results[1].output, "expected 1");
        assert_eq!(results[1].file.as_deref(), Some("/p/a.test.ts"));
        assert_eq!(results[2].outcome, Outcome::Skipped);
        assert!(parse(Framework::Vitest, "", None).is_empty());
        assert!(parse_jest("not json").is_empty());
    }

    #[test]
    fn cargo_results_find_their_file_and_local_name() {
        let fx = Fixture::new("place");
        fx.write("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n");
        fx.write("crates/x/Cargo.toml", "[package]\nname = \"x\"\n");
        fx.write("crates/x/src/lib.rs", "");
        fx.write("crates/x/src/scan.rs", "");
        fx.write("crates/x/tests/api.rs", "");
        let results = vec![
            TestResult {
                id: "scan::tests::adds".into(),
                file: Some("crates/x/src/lib.rs".into()),
                outcome: Outcome::Passed,
                duration_ms: None,
                output: String::new(),
            },
            TestResult {
                id: "top".into(),
                file: Some("crates/x/src/lib.rs".into()),
                outcome: Outcome::Passed,
                duration_ms: None,
                output: String::new(),
            },
            TestResult {
                id: "works".into(),
                file: Some("crates/x/tests/api.rs".into()),
                outcome: Outcome::Passed,
                duration_ms: None,
                output: String::new(),
            },
        ];
        let placed = place(Framework::Cargo, fx.path(), None, results);
        assert!(placed[0].file.as_ref().unwrap().ends_with("src/scan.rs"));
        assert_eq!(placed[0].local_id, "tests::adds");
        assert!(placed[1].file.as_ref().unwrap().ends_with("src/lib.rs"));
        assert_eq!(placed[1].local_id, "top");
        assert!(placed[2].file.as_ref().unwrap().ends_with("tests/api.rs"));
        assert_eq!(placed[2].local_id, "works");
    }

    #[test]
    fn go_results_find_their_test_file() {
        let fx = Fixture::new("place-go");
        fx.write(
            "pkg/a_test.go",
            "package pkg\n\nfunc TestOk(t *testing.T) {}\n",
        );
        let results = vec![TestResult {
            id: "TestOk/sub".into(),
            file: None,
            outcome: Outcome::Passed,
            duration_ms: None,
            output: String::new(),
        }];
        let placed = place(Framework::Go, fx.path(), None, results);
        assert!(placed[0].file.as_ref().unwrap().ends_with("pkg/a_test.go"));
    }
}
