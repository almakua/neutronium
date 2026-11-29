use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{
    case::{CaseKind, Lang, TestCase},
    task::{Matcher, Source, Task, quote},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framework {
    Cargo,
    Pytest,
    Go,
    Jest,
    Vitest,
}

// what to run
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    Case(TestCase),
    // a test by its name inside the file, like a result of an earlier run
    Named { id: String, suite: bool },
    // every test of the file, the cases are what the editor found in it
    File(Vec<TestCase>),
    All,
}

// a task that runs tests, plus how to read its results
#[derive(Clone, Debug, PartialEq)]
pub struct TestRun {
    pub task: Task,
    pub framework: Framework,
    // reporters that write json to a file
    pub json_out: Option<PathBuf>,
}

// where a Rust file sits in its package
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RustLoc {
    pub package: String,
    pub target: RustTarget,
    // module path of the file inside its target, empty for the crate root
    pub prefix: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RustTarget {
    Lib,
    Bin(String),
    Test(String),
}

fn package_name(dir: &Path) -> Option<String> {
    let table = fs::read_to_string(dir.join("Cargo.toml"))
        .ok()?
        .parse::<toml::Table>()
        .ok()?;
    Some(table.get("package")?.get("name")?.as_str()?.to_string())
}

// the package, target and module path of a Rust source file
pub fn locate_rust(file: &Path) -> Option<RustLoc> {
    let dir = file
        .ancestors()
        .skip(1)
        .find(|d| package_name(d).is_some())?;
    let package = package_name(dir)?;
    let rel = file.strip_prefix(dir).ok()?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let stem = |s: &str| s.strip_suffix(".rs").unwrap_or(s).to_string();
    // module path of the remaining components, `mod.rs` stands for its folder
    let module = |rest: &[String]| -> String {
        let mut names: Vec<String> = rest.iter().map(|p| stem(p)).collect();
        if names.last().is_some_and(|n| n == "mod") {
            names.pop();
        }
        names.join("::")
    };
    match parts.first().map(String::as_str)? {
        "tests" => {
            let name = stem(parts.get(1)?);
            let rest = if parts.len() > 2 {
                module(&parts[2..])
            } else {
                String::new()
            };
            Some(RustLoc {
                package,
                target: RustTarget::Test(name),
                prefix: rest,
            })
        }
        "src" => {
            let rest = &parts[1..];
            match rest {
                [f] if f == "lib.rs" => Some(RustLoc {
                    package,
                    target: RustTarget::Lib,
                    prefix: String::new(),
                }),
                [f] if f == "main.rs" => {
                    let target = RustTarget::Bin(package.clone());
                    Some(RustLoc {
                        package,
                        target,
                        prefix: String::new(),
                    })
                }
                [b, name, ..] if b == "bin" => {
                    let mut prefix = module(&rest[2..]);
                    if prefix == "main" {
                        prefix.clear();
                    }
                    Some(RustLoc {
                        package,
                        target: RustTarget::Bin(stem(name)),
                        prefix,
                    })
                }
                _ => {
                    let target = if dir.join("src/lib.rs").is_file() {
                        RustTarget::Lib
                    } else {
                        RustTarget::Bin(package.clone())
                    };
                    Some(RustLoc {
                        package,
                        target,
                        prefix: module(rest),
                    })
                }
            }
        }
        _ => None,
    }
}

fn joined(prefix: &str, id: &str) -> String {
    if prefix.is_empty() {
        id.to_string()
    } else {
        format!("{prefix}::{id}")
    }
}

fn rel(file: &Path, root: &Path) -> String {
    file.strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .into_owned()
}

// the framework of a JS root, from its dependencies
pub fn js_framework(root: &Path) -> Framework {
    let deps = fs::read_to_string(root.join("package.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let has = |name: &str| {
        deps.as_ref().is_some_and(|json| {
            ["dependencies", "devDependencies"]
                .iter()
                .any(|section| json.get(section).and_then(|d| d.get(name)).is_some())
        })
    };
    if has("vitest") {
        Framework::Vitest
    } else {
        Framework::Jest
    }
}

// escapes regex metacharacters, for the `-t` pattern of jest and vitest
fn regex_escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if "\\^$.|?*+()[]{}".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn task(label: String, source: Source, matcher: Matcher, command: &str, args: Vec<String>) -> Task {
    Task {
        label,
        command: command.to_string(),
        args,
        cwd: None,
        env: Vec::new(),
        matcher,
        source,
    }
}

// the name and kind of the single test or group a scope stands for
fn named(scope: &Scope) -> Option<(String, bool)> {
    match scope {
        Scope::Case(case) => Some((case.id(), case.kind == CaseKind::Suite)),
        Scope::Named { id, suite } => Some((id.clone(), *suite)),
        _ => None,
    }
}

fn label_of(scope: &Scope, file: &Path, root: &Path) -> String {
    match scope {
        Scope::Case(_) | Scope::Named { .. } => format!("test {}", named(scope).unwrap().0),
        Scope::File(_) => format!("tests in {}", rel(file, root)),
        Scope::All => "all tests".to_string(),
    }
}

// the command that runs `scope` for a file of language `lang`, `json_out` is where reporters
// that write a file put it
pub fn build(
    lang: Lang,
    scope: &Scope,
    file: &Path,
    root: &Path,
    json_out: &Path,
) -> Result<TestRun, String> {
    let label = label_of(scope, file, root);
    match lang {
        Lang::Rust => rust(scope, file, label),
        Lang::Python => Ok(python(scope, file, root, label)),
        Lang::Go => Ok(go(scope, file, root, label)),
        Lang::Js => Ok(js(scope, file, root, json_out, label)),
    }
}

fn rust(scope: &Scope, file: &Path, label: String) -> Result<TestRun, String> {
    let run = |args: Vec<String>, label: String| TestRun {
        task: task(label, Source::Cargo, Matcher::Rust, "cargo", args),
        framework: Framework::Cargo,
        json_out: None,
    };
    if matches!(scope, Scope::All) {
        return Ok(run(vec!["test".into()], label));
    }
    let loc = locate_rust(file).ok_or("this file is not part of a cargo test target")?;
    let mut args: Vec<String> = vec!["test".into(), "-p".into(), loc.package.clone()];
    match &loc.target {
        RustTarget::Lib => args.push("--lib".into()),
        RustTarget::Bin(name) => args.extend(["--bin".into(), name.clone()]),
        RustTarget::Test(name) => args.extend(["--test".into(), name.clone()]),
    }
    match (named(scope), scope) {
        (Some((id, false)), _) => {
            args.push(joined(&loc.prefix, &id));
            args.extend(["--".into(), "--exact".into()]);
        }
        // a module filter matches by substring, so the trailing separator keeps it to the module
        (Some((id, true)), _) => args.push(format!("{}::", joined(&loc.prefix, &id))),
        (None, Scope::File(_)) if !loc.prefix.is_empty() => args.push(format!("{}::", loc.prefix)),
        _ => {}
    }
    Ok(run(args, label))
}

fn python(scope: &Scope, file: &Path, root: &Path, label: String) -> TestRun {
    let mut args: Vec<String> = Vec::new();
    match (named(scope), scope) {
        (Some((id, _)), _) => args.push(format!("{}::{id}", rel(file, root))),
        (None, Scope::File(_)) => args.push(rel(file, root)),
        _ => {}
    }
    args.push("-rA".into());
    TestRun {
        task: task(label, Source::Python, Matcher::Python, "pytest", args),
        framework: Framework::Pytest,
        json_out: None,
    }
}

fn go(scope: &Scope, file: &Path, root: &Path, label: String) -> TestRun {
    let dir = file.parent().map(|d| rel(d, root)).unwrap_or_default();
    let pkg = if dir.is_empty() {
        ".".to_string()
    } else {
        format!("./{dir}")
    };
    let mut args: Vec<String> = vec!["test".into(), "-v".into()];
    match scope {
        Scope::Case(_) | Scope::Named { .. } => {
            args.push(pkg);
            let (id, _) = named(scope).unwrap();
            // each level of a subtest name is matched on its own
            let pattern: Vec<String> = id.split('/').map(|part| format!("^{part}$")).collect();
            args.extend(["-run".into(), pattern.join("/")]);
        }
        Scope::File(cases) => {
            args.push(pkg);
            let names: Vec<String> = cases
                .iter()
                .filter(|c| c.kind == CaseKind::Test)
                .map(TestCase::id)
                .collect();
            if !names.is_empty() {
                args.extend(["-run".into(), format!("^({})$", names.join("|"))]);
            }
        }
        Scope::All => args.push("./...".into()),
    }
    TestRun {
        task: task(label, Source::Go, Matcher::Go, "go", args),
        framework: Framework::Go,
        json_out: None,
    }
}

fn js(scope: &Scope, file: &Path, root: &Path, json_out: &Path, label: String) -> TestRun {
    let framework = js_framework(root);
    let out = json_out.to_string_lossy().into_owned();
    let mut args: Vec<String> = Vec::new();
    match framework {
        Framework::Vitest => args.extend(["vitest".into(), "run".into()]),
        _ => args.push("jest".into()),
    }
    if !matches!(scope, Scope::All) {
        args.push(rel(file, root));
    }
    if let Some((id, _)) = named(scope) {
        args.extend(["-t".into(), regex_escape(&id)]);
    }
    match framework {
        Framework::Vitest => args.extend([
            "--reporter=default".into(),
            "--reporter=json".into(),
            format!("--outputFile.json={out}"),
        ]),
        _ => args.extend(["--json".into(), format!("--outputFile={out}")]),
    }
    TestRun {
        task: task(label, Source::Npm, Matcher::Typescript, "npx", args),
        framework,
        json_out: Some(json_out.to_path_buf()),
    }
}

// the command as a shell line, for tests and logs
pub fn line(run: &TestRun) -> String {
    let mut parts = vec![run.task.command.clone()];
    parts.extend(run.task.args.iter().map(|a| quote(a)));
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Fixture;

    fn case(lang: Lang, kind: CaseKind, scope: &[&str], name: &str) -> TestCase {
        TestCase {
            kind,
            lang,
            name: name.into(),
            scope: scope.iter().map(|s| s.to_string()).collect(),
            line: 0,
            end_line: 0,
        }
    }

    fn cargo_fixture(name: &str) -> Fixture {
        let fx = Fixture::new(name);
        fx.write("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n");
        fx.write("crates/pkg/Cargo.toml", "[package]\nname = \"pkg\"\n");
        fx.write("crates/pkg/src/lib.rs", "");
        fx.write("crates/pkg/src/scan/mod.rs", "");
        fx.write("crates/pkg/src/util.rs", "");
        fx.write("crates/pkg/src/main.rs", "");
        fx.write("crates/pkg/src/bin/tool.rs", "");
        fx.write("crates/pkg/tests/api.rs", "");
        fx
    }

    #[test]
    fn rust_files_are_located_in_their_target() {
        let fx = cargo_fixture("locate");
        let at = |rel: &str| locate_rust(&fx.path().join("crates/pkg").join(rel)).unwrap();
        assert_eq!(
            at("src/lib.rs"),
            RustLoc {
                package: "pkg".into(),
                target: RustTarget::Lib,
                prefix: "".into()
            }
        );
        assert_eq!(at("src/util.rs").prefix, "util");
        assert_eq!(at("src/scan/mod.rs").prefix, "scan");
        assert_eq!(at("src/main.rs").target, RustTarget::Bin("pkg".into()));
        assert_eq!(at("src/bin/tool.rs").target, RustTarget::Bin("tool".into()));
        assert_eq!(at("tests/api.rs").target, RustTarget::Test("api".into()));
        assert!(locate_rust(&fx.path().join("outside.rs")).is_none());
    }

    #[test]
    fn rust_commands() {
        let fx = cargo_fixture("rust-cmd");
        let root = fx.path();
        let file = root.join("crates/pkg/src/util.rs");
        let out = Path::new("/tmp/x.json");
        let t = case(Lang::Rust, CaseKind::Test, &["tests"], "adds");
        let run = build(Lang::Rust, &Scope::Case(t), &file, root, out).unwrap();
        assert_eq!(
            line(&run),
            "cargo test -p pkg --lib util::tests::adds -- --exact"
        );
        let m = case(Lang::Rust, CaseKind::Suite, &["tests"], "inner");
        let run = build(Lang::Rust, &Scope::Case(m), &file, root, out).unwrap();
        assert_eq!(line(&run), "cargo test -p pkg --lib util::tests::inner::");
        let run = build(Lang::Rust, &Scope::File(Vec::new()), &file, root, out).unwrap();
        assert_eq!(line(&run), "cargo test -p pkg --lib util::");
        let lib = root.join("crates/pkg/src/lib.rs");
        let run = build(Lang::Rust, &Scope::File(Vec::new()), &lib, root, out).unwrap();
        assert_eq!(line(&run), "cargo test -p pkg --lib");
        let integration = root.join("crates/pkg/tests/api.rs");
        let t = case(Lang::Rust, CaseKind::Test, &[], "works");
        let run = build(Lang::Rust, &Scope::Case(t), &integration, root, out).unwrap();
        assert_eq!(line(&run), "cargo test -p pkg --test api works -- --exact");
        let named = Scope::Named {
            id: "tests::adds".into(),
            suite: false,
        };
        let run = build(Lang::Rust, &named, &file, root, out).unwrap();
        assert_eq!(
            line(&run),
            "cargo test -p pkg --lib util::tests::adds -- --exact"
        );
        let run = build(Lang::Rust, &Scope::All, &file, root, out).unwrap();
        assert_eq!(line(&run), "cargo test");
        assert_eq!(run.framework, Framework::Cargo);
        assert!(build(Lang::Rust, &Scope::All, Path::new("/x/a.rs"), root, out).is_ok());
        assert!(
            build(
                Lang::Rust,
                &Scope::File(vec![]),
                Path::new("/x/a.rs"),
                root,
                out
            )
            .is_err()
        );
    }

    #[test]
    fn pytest_commands() {
        let root = Path::new("/r");
        let file = Path::new("/r/tests/test_a.py");
        let out = Path::new("/tmp/x.json");
        let t = case(Lang::Python, CaseKind::Test, &["TestA"], "test_b");
        let run = build(Lang::Python, &Scope::Case(t), file, root, out).unwrap();
        assert_eq!(line(&run), "pytest tests/test_a.py::TestA::test_b -rA");
        let run = build(Lang::Python, &Scope::File(vec![]), file, root, out).unwrap();
        assert_eq!(line(&run), "pytest tests/test_a.py -rA");
        let run = build(Lang::Python, &Scope::All, file, root, out).unwrap();
        assert_eq!(line(&run), "pytest -rA");
    }

    #[test]
    fn go_commands() {
        let root = Path::new("/r");
        let file = Path::new("/r/pkg/a_test.go");
        let out = Path::new("/tmp/x.json");
        let t = case(Lang::Go, CaseKind::Test, &[], "TestX");
        let run = build(Lang::Go, &Scope::Case(t.clone()), file, root, out).unwrap();
        assert_eq!(line(&run), "go test -v ./pkg -run '^TestX$'");
        let u = case(Lang::Go, CaseKind::Test, &[], "TestY");
        let run = build(Lang::Go, &Scope::File(vec![t.clone(), u]), file, root, out).unwrap();
        assert_eq!(line(&run), "go test -v ./pkg -run '^(TestX|TestY)$'");
        let top = Path::new("/r/main_test.go");
        let run = build(Lang::Go, &Scope::Case(t), top, root, out).unwrap();
        assert_eq!(line(&run), "go test -v . -run '^TestX$'");
        let sub = Scope::Named {
            id: "TestX/sub".into(),
            suite: false,
        };
        let run = build(Lang::Go, &sub, file, root, out).unwrap();
        assert_eq!(line(&run), "go test -v ./pkg -run '^TestX$/^sub$'");
        let run = build(Lang::Go, &Scope::All, file, root, out).unwrap();
        assert_eq!(line(&run), "go test -v ./...");
    }

    #[test]
    fn js_commands_follow_the_framework() {
        let fx = Fixture::new("js-cmd");
        let root = fx.path();
        let file = root.join("src/a.test.ts");
        let out = Path::new("/tmp/o.json");
        let t = case(Lang::Js, CaseKind::Test, &["math (v1)"], "adds");
        fx.write("package.json", "{\"devDependencies\": {\"jest\": \"1\"}}");
        let run = build(Lang::Js, &Scope::Case(t.clone()), &file, root, out).unwrap();
        assert_eq!(run.framework, Framework::Jest);
        assert_eq!(
            line(&run),
            "npx jest src/a.test.ts -t 'math \\(v1\\) adds' --json --outputFile=/tmp/o.json"
        );
        fx.write("package.json", "{\"devDependencies\": {\"vitest\": \"1\"}}");
        let run = build(Lang::Js, &Scope::File(vec![]), &file, root, out).unwrap();
        assert_eq!(run.framework, Framework::Vitest);
        assert_eq!(
            line(&run),
            "npx vitest run src/a.test.ts --reporter=default --reporter=json --outputFile.json=/tmp/o.json"
        );
        assert_eq!(run.json_out.as_deref(), Some(out));
    }
}
