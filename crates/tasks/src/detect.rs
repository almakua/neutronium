use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use regex::Regex;
use serde::Deserialize;

use crate::task::{Matcher, Source, Task};

// every task of a root: user tasks first, then detected ones the user did not override.
// The second value is why the user file could not be read
pub fn all(root: &Path) -> (Vec<Task>, Option<String>) {
    all_with(root, &just_summary)
}

pub fn all_with(
    root: &Path,
    just: &dyn Fn(&Path) -> Option<String>,
) -> (Vec<Task>, Option<String>) {
    let (user, error) = match load_user(root) {
        Ok(user) => (user, None),
        Err(err) => (Vec::new(), Some(err)),
    };
    let mut tasks = user.clone();
    tasks.extend(
        detect_with(root, just)
            .into_iter()
            .filter(|t| !user.iter().any(|u| u.label == t.label)),
    );
    (tasks, error)
}

// true for files whose change can alter the detected tasks
pub fn is_manifest(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    matches!(
        name,
        "Cargo.toml"
            | "package.json"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "bun.lock"
            | "bun.lockb"
            | "Makefile"
            | "makefile"
            | "GNUmakefile"
            | "justfile"
            | "Justfile"
            | ".justfile"
            | "pyproject.toml"
            | "setup.py"
            | "pytest.ini"
            | "go.mod"
            | "tasks.toml"
    )
}

fn just_summary(root: &Path) -> Option<String> {
    let out = Command::new("just")
        .arg("--summary")
        .current_dir(root)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

// tasks found from the manifests of the root, `just` is asked for its recipes
pub fn detect_with(root: &Path, just: &dyn Fn(&Path) -> Option<String>) -> Vec<Task> {
    let mut tasks = Vec::new();
    tasks.extend(cargo(root));
    tasks.extend(package_json(root));
    tasks.extend(makefile(root));
    tasks.extend(justfile(root, just));
    tasks.extend(python(root));
    tasks.extend(go(root));
    tasks
}

// user tasks of `.neutronium/tasks.toml`, a missing file is no tasks
pub fn load_user(root: &Path) -> Result<Vec<Task>, String> {
    let path = root.join(".neutronium/tasks.toml");
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(Vec::new());
    };
    parse_user(&text).map_err(|err| format!("tasks.toml {err}"))
}

#[derive(Deserialize, Default)]
struct UserFile {
    #[serde(default)]
    task: Vec<UserTask>,
}

#[derive(Deserialize)]
struct UserTask {
    label: String,
    command: String,
    #[serde(default)]
    args: Vec<String>,
    cwd: Option<String>,
    #[serde(default)]
    env: std::collections::BTreeMap<String, String>,
    problem_matcher: Option<String>,
}

pub fn parse_user(text: &str) -> Result<Vec<Task>, String> {
    let file: UserFile = toml::from_str(text).map_err(|err| err.to_string())?;
    file.task
        .into_iter()
        .enumerate()
        .map(|(ix, t)| {
            if t.label.trim().is_empty() || t.command.trim().is_empty() {
                return Err(format!("task {} needs a label and a command", ix + 1));
            }
            let matcher = match t.problem_matcher.as_deref() {
                Some(name) => Matcher::from_name(name).ok_or_else(|| {
                    format!("task \"{}\": unknown problem_matcher \"{name}\"", t.label)
                })?,
                None => Matcher::None,
            };
            Ok(Task {
                label: t.label,
                command: t.command,
                args: t.args,
                cwd: t.cwd,
                env: t.env.into_iter().collect(),
                matcher,
                source: Source::User,
            })
        })
        .collect()
}

// cargo

struct Package {
    name: String,
    bins: Vec<String>,
    examples: Vec<String>,
}

fn manifest(dir: &Path) -> Option<toml::Table> {
    fs::read_to_string(dir.join("Cargo.toml"))
        .ok()?
        .parse::<toml::Table>()
        .ok()
}

fn names_of(table: &toml::Table, key: &str) -> Vec<String> {
    table
        .get(key)
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|t| t.get("name")?.as_str().map(str::to_string))
        .collect()
}

// file stems of `dir/*.rs` and names of `dir/*/main.rs`
fn rust_targets(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.is_dir() {
                path.join("main.rs")
                    .is_file()
                    .then(|| e.file_name().to_string_lossy().into_owned())
            } else if path.extension()? == "rs" {
                Some(path.file_stem()?.to_string_lossy().into_owned())
            } else {
                None
            }
        })
        .collect();
    out.sort();
    out
}

fn read_package(dir: &Path, table: &toml::Table) -> Option<Package> {
    let name = table.get("package")?.get("name")?.as_str()?.to_string();
    let mut bins = names_of(table, "bin");
    if dir.join("src/main.rs").is_file() && !bins.contains(&name) {
        bins.insert(0, name.clone());
    }
    for extra in rust_targets(&dir.join("src/bin")) {
        if !bins.contains(&extra) {
            bins.push(extra);
        }
    }
    let mut examples = names_of(table, "example");
    for extra in rust_targets(&dir.join("examples")) {
        if !examples.contains(&extra) {
            examples.push(extra);
        }
    }
    Some(Package {
        name,
        bins,
        examples,
    })
}

// the directories a workspace lists, with `dir/*` patterns expanded and excludes removed
fn workspace_members(root: &Path, table: &toml::Table) -> Vec<PathBuf> {
    let list = |key: &str| -> Vec<String> {
        table
            .get("workspace")
            .and_then(|w| w.get(key))
            .and_then(|m| m.as_array())
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect()
    };
    let excluded: Vec<PathBuf> = list("exclude").iter().map(|e| root.join(e)).collect();
    let mut out = Vec::new();
    for pattern in list("members") {
        match pattern.strip_suffix("/*") {
            Some(base) => {
                let mut dirs: Vec<PathBuf> = fs::read_dir(root.join(base))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .collect();
                dirs.sort();
                out.extend(dirs);
            }
            None => out.push(root.join(&pattern)),
        }
    }
    out.retain(|d| d.join("Cargo.toml").is_file() && !excluded.contains(d));
    out
}

fn cargo_task(label: &str, args: &[&str]) -> Task {
    Task::new(label, Source::Cargo, Matcher::Rust, "cargo", args)
}

fn cargo(root: &Path) -> Vec<Task> {
    let Some(table) = manifest(root) else {
        return Vec::new();
    };
    let members = workspace_members(root, &table);
    let package = read_package(root, &table);
    let mut tasks = vec![cargo_task("cargo build", &["build"])];
    if package.as_ref().is_some_and(|p| !p.bins.is_empty()) {
        tasks.push(cargo_task("cargo run", &["run"]));
    }
    tasks.push(cargo_task("cargo test", &["test"]));
    tasks.push(cargo_task("cargo clippy", &["clippy"]));
    tasks.push(cargo_task("cargo check", &["check"]));

    if members.is_empty() {
        if let Some(package) = package {
            if package.bins.len() > 1 {
                for bin in &package.bins {
                    tasks.push(cargo_task(
                        &format!("cargo run --bin {bin}"),
                        &["run", "--bin", bin],
                    ));
                }
            }
            for example in &package.examples {
                tasks.push(cargo_task(
                    &format!("cargo run --example {example}"),
                    &["run", "--example", example],
                ));
            }
        }
        return tasks;
    }
    for dir in members {
        let Some(member) = manifest(&dir).and_then(|t| read_package(&dir, &t)) else {
            continue;
        };
        let name = &member.name;
        for verb in ["build", "test", "clippy", "check"] {
            tasks.push(cargo_task(
                &format!("cargo {verb} -p {name}"),
                &[verb, "-p", name],
            ));
        }
        for bin in &member.bins {
            let label = if bin == name {
                format!("cargo run -p {name}")
            } else {
                format!("cargo run -p {name} --bin {bin}")
            };
            let args: Vec<&str> = if bin == name && member.bins.len() == 1 {
                vec!["run", "-p", name]
            } else {
                vec!["run", "-p", name, "--bin", bin]
            };
            tasks.push(cargo_task(&label, &args));
        }
        for example in &member.examples {
            tasks.push(cargo_task(
                &format!("cargo run -p {name} --example {example}"),
                &["run", "-p", name, "--example", example],
            ));
        }
    }
    tasks
}

// package.json

// the package manager of a root, by its lockfile
pub fn node_runner(root: &Path) -> &'static str {
    let has = |name: &str| root.join(name).exists();
    if has("pnpm-lock.yaml") {
        "pnpm"
    } else if has("yarn.lock") {
        "yarn"
    } else if has("bun.lockb") || has("bun.lock") {
        "bun"
    } else {
        "npm"
    }
}

fn package_json(root: &Path) -> Vec<Task> {
    let Ok(text) = fs::read_to_string(root.join("package.json")) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let runner = node_runner(root);
    json.get("scripts")
        .and_then(|s| s.as_object())
        .into_iter()
        .flatten()
        .map(|(name, _)| {
            Task::new(
                format!("{runner}: {name}"),
                Source::Npm,
                Matcher::Typescript,
                runner,
                &["run", name],
            )
        })
        .collect()
}

// Makefile and justfile

fn read_first(root: &Path, names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|n| fs::read_to_string(root.join(n)).ok())
}

// targets of a Makefile: plain names before a colon, no special, pattern or variable targets
pub fn make_targets(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        if line.starts_with(['\t', ' ', '#', '.']) {
            continue;
        }
        let Some((names, rest)) = line.split_once(':') else {
            continue;
        };
        // `VAR := x`, `VAR ::= x` and `VAR : = x` are assignments
        if rest.starts_with('=') || rest.starts_with(":=") || names.contains('=') {
            continue;
        }
        for name in names.split_whitespace() {
            let plain =
                !name.contains(['%', '$', '(', ')', '=', '*', '?']) && !name.starts_with('.');
            if plain && !out.iter().any(|n| n == name) {
                out.push(name.to_string());
            }
        }
    }
    out
}

fn makefile(root: &Path) -> Vec<Task> {
    let Some(text) = read_first(root, &["Makefile", "makefile", "GNUmakefile"]) else {
        return Vec::new();
    };
    make_targets(&text)
        .into_iter()
        .map(|t| {
            Task::new(
                format!("make {t}"),
                Source::Make,
                Matcher::Generic,
                "make",
                &[&t],
            )
        })
        .collect()
}

// recipes read straight from a justfile, used when `just` is not installed
pub fn just_recipes(text: &str) -> Vec<String> {
    let line = Regex::new(r"^@?([A-Za-z_][\w-]*)((?:\s+[^:\s][^:]*)?)\s*:(?:[^=]|$)").unwrap();
    let mut out: Vec<String> = Vec::new();
    for l in text.lines() {
        if l.starts_with([' ', '\t', '#']) {
            continue;
        }
        let Some(caps) = line.captures(l) else {
            continue;
        };
        let name = &caps[1];
        if matches!(name, "set" | "alias" | "export" | "import" | "mod") {
            continue;
        }
        if !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    out
}

fn justfile(root: &Path, just: &dyn Fn(&Path) -> Option<String>) -> Vec<Task> {
    let Some(text) = read_first(root, &["justfile", "Justfile", ".justfile"]) else {
        return Vec::new();
    };
    let names = match just(root) {
        Some(summary) => summary.split_whitespace().map(str::to_string).collect(),
        None => just_recipes(&text),
    };
    names
        .into_iter()
        .map(|n| {
            Task::new(
                format!("just {n}"),
                Source::Just,
                Matcher::Generic,
                "just",
                &[&n],
            )
        })
        .collect()
}

// python

fn has_py(dir: &Path) -> bool {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.path().extension().is_some_and(|x| x == "py"))
}

fn python(root: &Path) -> Vec<Task> {
    let markers = [
        "pyproject.toml",
        "setup.py",
        "setup.cfg",
        "pytest.ini",
        "tox.ini",
        "conftest.py",
        "requirements.txt",
    ];
    let python = markers.iter().any(|m| root.join(m).is_file())
        || has_py(root)
        || has_py(&root.join("tests"));
    if !python {
        return Vec::new();
    }
    let mut tasks = vec![Task::new(
        "pytest",
        Source::Python,
        Matcher::Python,
        "pytest",
        &[],
    )];
    for base in [root.to_path_buf(), root.join("src")] {
        let mut dirs: Vec<PathBuf> = fs::read_dir(&base)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.join("__main__.py").is_file())
            .collect();
        dirs.sort();
        for dir in dirs {
            let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let mut task = Task::new(
                format!("python -m {name}"),
                Source::Python,
                Matcher::Python,
                "python3",
                &["-m", name],
            );
            if base != root {
                task.env = vec![("PYTHONPATH".into(), "src".into())];
            }
            tasks.push(task);
        }
    }
    tasks
}

// go

fn is_main_package(dir: &Path) -> bool {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.ends_with(".go") && !name.ends_with("_test.go")
        })
        .any(|e| {
            fs::read_to_string(e.path())
                .is_ok_and(|text| text.lines().any(|l| l.trim_end() == "package main"))
        })
}

fn go(root: &Path) -> Vec<Task> {
    if !root.join("go.mod").is_file() {
        return Vec::new();
    }
    let task = |label: &str, args: &[&str]| Task::new(label, Source::Go, Matcher::Go, "go", args);
    let mut tasks = vec![
        task("go build ./...", &["build", "./..."]),
        task("go test ./...", &["test", "./..."]),
    ];
    if is_main_package(root) {
        tasks.push(task("go run .", &["run", "."]));
    }
    let mut cmds: Vec<PathBuf> = fs::read_dir(root.join("cmd"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && is_main_package(p))
        .collect();
    cmds.sort();
    for dir in cmds {
        if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
            let path = format!("./cmd/{name}");
            tasks.push(task(&format!("go run {path}"), &["run", &path]));
        }
    }
    tasks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Fixture;

    fn labels(tasks: &[Task]) -> Vec<&str> {
        tasks.iter().map(|t| t.label.as_str()).collect()
    }

    fn no_just(_: &Path) -> Option<String> {
        None
    }

    #[test]
    fn cargo_workspace_members_bins_and_examples() {
        let fx = Fixture::new("cargo-ws");
        fx.write(
            "Cargo.toml",
            "[workspace]\nmembers = [\"crates/*\", \"tools/x\"]\nexclude = [\"crates/skip\"]\n",
        );
        fx.write("crates/a/Cargo.toml", "[package]\nname = \"a\"\n");
        fx.write("crates/a/src/main.rs", "fn main() {}");
        fx.write("crates/a/examples/demo.rs", "fn main() {}");
        fx.write(
            "crates/b/Cargo.toml",
            "[package]\nname = \"b\"\n\n[[bin]]\nname = \"one\"\n\n[[bin]]\nname = \"two\"\n",
        );
        fx.write("crates/skip/Cargo.toml", "[package]\nname = \"skip\"\n");
        fx.write("tools/x/Cargo.toml", "[package]\nname = \"x\"\n");
        let tasks = detect_with(fx.path(), &no_just);
        let l = labels(&tasks);
        assert_eq!(
            &l[..4],
            ["cargo build", "cargo test", "cargo clippy", "cargo check"]
        );
        assert!(l.contains(&"cargo test -p a"));
        assert!(l.contains(&"cargo run -p a"));
        assert!(l.contains(&"cargo run -p a --example demo"));
        assert!(l.contains(&"cargo run -p b --bin one"));
        assert!(l.contains(&"cargo run -p b --bin two"));
        assert!(l.contains(&"cargo check -p x"));
        assert!(!l.iter().any(|t| t.contains("skip")));
        assert!(!l.contains(&"cargo run"));
        let run = tasks
            .iter()
            .find(|t| t.label == "cargo run -p b --bin two")
            .unwrap();
        assert_eq!(run.args, ["run", "-p", "b", "--bin", "two"]);
        assert_eq!(run.source, Source::Cargo);
    }

    #[test]
    fn cargo_single_package_with_extra_bins() {
        let fx = Fixture::new("cargo-one");
        fx.write("Cargo.toml", "[package]\nname = \"p\"\n");
        fx.write("src/main.rs", "fn main() {}");
        fx.write("src/bin/tool.rs", "fn main() {}");
        let l = labels(&detect_with(fx.path(), &no_just)).join("|");
        assert!(l.contains("cargo run|"));
        assert!(l.contains("cargo run --bin p"));
        assert!(l.contains("cargo run --bin tool"));
    }

    #[test]
    fn node_scripts_use_the_lockfile_runner() {
        let fx = Fixture::new("node");
        fx.write(
            "package.json",
            "{\"scripts\": {\"build\": \"tsc\", \"test\": \"vitest\"}}",
        );
        let tasks = detect_with(fx.path(), &no_just);
        assert_eq!(labels(&tasks), ["npm: build", "npm: test"]);
        assert_eq!(tasks[0].args, ["run", "build"]);
        fx.write("pnpm-lock.yaml", "");
        let tasks = detect_with(fx.path(), &no_just);
        assert_eq!(tasks[0].command, "pnpm");
        assert_eq!(node_runner(fx.path()), "pnpm");
    }

    #[test]
    fn makefile_targets_skip_special_and_pattern_ones() {
        let text = ".PHONY: all\nCC := gcc\nVAR = 1\nall: build test\n\techo hi\n%.o: %.c\n\t$(CC) -c $<\nbuild test: dep\nbuild:\n# comment: x\nclean :\n$(OBJ): x\n";
        assert_eq!(make_targets(text), ["all", "build", "test", "clean"]);
    }

    #[test]
    fn just_uses_the_summary_or_parses_the_file() {
        let fx = Fixture::new("just");
        fx.write("justfile", "set shell := [\"sh\"]\nname := \"x\"\n\nbuild:\n    cargo build\n\n@test target='all': build\n    echo\n");
        let parsed = detect_with(fx.path(), &no_just);
        assert_eq!(labels(&parsed), ["just build", "just test"]);
        let summary = detect_with(fx.path(), &|_| Some("alpha beta\n".into()));
        assert_eq!(labels(&summary), ["just alpha", "just beta"]);
    }

    #[test]
    fn python_pytest_and_main_modules() {
        let fx = Fixture::new("py");
        fx.write("pyproject.toml", "[project]\nname = \"p\"\n");
        fx.write("src/app/__main__.py", "");
        fx.write("tool/__main__.py", "");
        let tasks = detect_with(fx.path(), &no_just);
        assert_eq!(
            labels(&tasks),
            ["pytest", "python -m tool", "python -m app"]
        );
        assert_eq!(
            tasks[2].env,
            [("PYTHONPATH".to_string(), "src".to_string())]
        );
        assert!(detect_with(Fixture::new("empty").path(), &no_just).is_empty());
    }

    #[test]
    fn go_module_with_main_and_cmd() {
        let fx = Fixture::new("go");
        fx.write("go.mod", "module x\n");
        fx.write("main.go", "package main\n\nfunc main() {}\n");
        fx.write("cmd/tool/main.go", "package main\n");
        fx.write("lib/lib.go", "package lib\n");
        let l = labels(&detect_with(fx.path(), &no_just)).join("|");
        assert_eq!(l, "go build ./...|go test ./...|go run .|go run ./cmd/tool");
    }

    #[test]
    fn user_tasks_override_detected_ones() {
        let fx = Fixture::new("user");
        fx.write("Makefile", "build:\n\ttrue\n");
        fx.write(
            ".neutronium/tasks.toml",
            "[[task]]\nlabel = \"make build\"\ncommand = \"echo\"\nargs = [\"mine\"]\nproblem_matcher = \"gcc\"\n\n[[task]]\nlabel = \"fmt\"\ncommand = \"cargo fmt\"\ncwd = \"sub\"\nenv = { A = \"1\" }\n",
        );
        let (tasks, error) = all_with(fx.path(), &no_just);
        assert!(error.is_none());
        assert_eq!(labels(&tasks), ["make build", "fmt"]);
        assert_eq!(tasks[0].command, "echo");
        assert_eq!(tasks[0].source, Source::User);
        assert_eq!(tasks[0].matcher, Matcher::Generic);
        assert_eq!(tasks[1].env, [("A".to_string(), "1".to_string())]);
    }

    #[test]
    fn broken_user_files_report_an_error() {
        assert!(parse_user("[[task]]\nlabel = \"x\"\n").is_err());
        assert!(parse_user("[[task]]\nlabel = \"\"\ncommand = \"x\"\n").is_err());
        assert!(
            parse_user("[[task]]\nlabel = \"x\"\ncommand = \"y\"\nproblem_matcher = \"nope\"\n")
                .unwrap_err()
                .contains("nope")
        );
        let fx = Fixture::new("user-bad");
        fx.write(".neutronium/tasks.toml", "not toml [");
        let (_, error) = all_with(fx.path(), &no_just);
        assert!(error.is_some());
    }

    #[test]
    fn manifests_are_recognised() {
        assert!(is_manifest(Path::new("/r/Cargo.toml")));
        assert!(is_manifest(Path::new("/r/.neutronium/tasks.toml")));
        assert!(!is_manifest(Path::new("/r/src/main.rs")));
    }
}
