use std::path::{Path, PathBuf};

use serde_json::Value;

// the language of a file as the server sees it, and which server family handles it
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lang {
    // config key and server family: rust, python, typescript, go, bash, toml, json, markdown
    pub key: &'static str,
    pub language_id: &'static str,
}

pub fn lang_for_path(path: &Path) -> Option<Lang> {
    let name = path.file_name()?.to_str()?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let (key, language_id) = match ext {
        "rs" => ("rust", "rust"),
        "py" | "pyi" => ("python", "python"),
        "ts" | "mts" | "cts" => ("typescript", "typescript"),
        "tsx" => ("typescript", "typescriptreact"),
        "js" | "mjs" | "cjs" => ("typescript", "javascript"),
        "jsx" => ("typescript", "javascriptreact"),
        "go" => ("go", "go"),
        "sh" | "bash" | "zsh" => ("bash", "shellscript"),
        "toml" => ("toml", "toml"),
        "json" => ("json", "json"),
        "jsonc" => ("json", "jsonc"),
        "md" | "markdown" => ("markdown", "markdown"),
        _ if matches!(name, ".bashrc" | ".zshrc" | ".bash_profile") => ("bash", "shellscript"),
        _ => return None,
    };
    Some(Lang { key, language_id })
}

// candidate commands in order of preference
pub fn default_commands(key: &str) -> Vec<Vec<String>> {
    let c = |parts: &[&str]| parts.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match key {
        "rust" => vec![c(&["rust-analyzer"])],
        "python" => vec![c(&["pyright-langserver", "--stdio"]), c(&["pylsp"])],
        "typescript" => vec![c(&["typescript-language-server", "--stdio"])],
        "go" => vec![c(&["gopls"])],
        "bash" => vec![c(&["bash-language-server", "start"])],
        "toml" => vec![c(&["taplo", "lsp", "stdio"])],
        "json" => vec![c(&["vscode-json-language-server", "--stdio"])],
        "markdown" => vec![c(&["marksman", "server"])],
        _ => Vec::new(),
    }
}

// markers of a project root per family
fn markers(key: &str) -> &'static [&'static str] {
    match key {
        "rust" => &["Cargo.toml"],
        "python" => &[
            "pyproject.toml",
            "setup.py",
            "setup.cfg",
            "requirements.txt",
            "pyrightconfig.json",
        ],
        "typescript" => &["tsconfig.json", "jsconfig.json", "package.json"],
        "go" => &["go.work", "go.mod"],
        _ => &[],
    }
}

// the deepest window root holding the file, else the closest folder with a project marker
pub fn find_root(file: &Path, window_roots: &[PathBuf], key: &str) -> PathBuf {
    if let Some(root) = roots::root_for(window_roots, file) {
        return root.to_path_buf();
    }
    let start = file.parent().unwrap_or(file);
    for dir in start.ancestors() {
        if markers(key).iter().any(|m| dir.join(m).exists()) {
            return dir.to_path_buf();
        }
    }
    start.to_path_buf()
}

// per language settings from `config.toml`, `[lsp.<language>]`
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Override {
    pub command: Option<Vec<String>>,
    pub initialization_options: Option<Value>,
    pub settings: Option<Value>,
    pub format_on_save: Option<bool>,
    pub enabled: Option<bool>,
}

// default for format on save: rust and go only
pub fn format_on_save(key: &str, over: Option<&Override>) -> bool {
    over.and_then(|o| o.format_on_save)
        .unwrap_or(matches!(key, "rust" | "go"))
}

pub fn enabled(over: Option<&Override>) -> bool {
    over.and_then(|o| o.enabled).unwrap_or(true)
}

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    // a GUI launch has a short PATH, look in the usual places too
    if let Some(cargo) = std::env::var_os("CARGO_HOME").map(PathBuf::from) {
        dirs.push(cargo.join("bin"));
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".cargo/bin"));
        dirs.push(home.join("go/bin"));
        dirs.push(home.join(".local/bin"));
    }
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    dirs
}

pub fn which(program: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    if program.contains('/') {
        return Path::new(program).is_file().then(|| PathBuf::from(program));
    }
    search_dirs()
        .into_iter()
        .map(|d| d.join(program))
        .find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

// the first command whose binary exists, with its program resolved to a full path
pub fn resolve_command(key: &str, over: Option<&Override>) -> Result<Vec<String>, String> {
    let candidates = match over.and_then(|o| o.command.clone()) {
        Some(cmd) if !cmd.is_empty() => vec![cmd],
        _ => default_commands(key),
    };
    for mut command in candidates.clone() {
        if let Some(path) = which(&command[0]) {
            command[0] = path.to_string_lossy().into_owned();
            return Ok(command);
        }
    }
    let names: Vec<_> = candidates.iter().map(|c| c[0].as_str()).collect();
    Err(names.join(" or "))
}

// the `workspace/configuration` answer for one requested section
pub fn section(settings: &Value, name: Option<&str>) -> Value {
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        return settings.clone();
    };
    let mut at = settings;
    for part in name.split('.') {
        match at.get(part) {
            Some(next) => at = next,
            None => return Value::Null,
        }
    }
    at.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn languages_by_extension() {
        let l = lang_for_path(Path::new("/x/a.rs")).unwrap();
        assert_eq!((l.key, l.language_id), ("rust", "rust"));
        let l = lang_for_path(Path::new("b.tsx")).unwrap();
        assert_eq!((l.key, l.language_id), ("typescript", "typescriptreact"));
        assert_eq!(lang_for_path(Path::new("c.js")).unwrap().key, "typescript");
        assert!(lang_for_path(Path::new("notes.txt")).is_none());
    }

    #[test]
    fn root_prefers_the_window_root() {
        let root = Path::new("/w");
        let list = [root.to_path_buf()];
        assert_eq!(find_root(Path::new("/w/a/b.rs"), &list, "rust"), root);
        // outside the root and without markers it is the folder of the file
        assert_eq!(
            find_root(Path::new("/nonexistent-dir/x.rs"), &list, "rust"),
            Path::new("/nonexistent-dir")
        );
    }

    #[test]
    fn root_finds_project_markers() {
        let dir = std::env::temp_dir().join(format!("neu-lsp-root-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        assert_eq!(find_root(&dir.join("src/lib.rs"), &[], "rust"), dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_on_save_defaults() {
        assert!(format_on_save("rust", None));
        assert!(!format_on_save("python", None));
        let o = Override {
            format_on_save: Some(true),
            ..Default::default()
        };
        assert!(format_on_save("python", Some(&o)));
        let o = Override {
            enabled: Some(false),
            ..Default::default()
        };
        assert!(!enabled(Some(&o)));
    }

    #[test]
    fn missing_server_names_what_was_tried() {
        let o = Override {
            command: Some(vec!["definitely-not-installed-lsp".into()]),
            ..Default::default()
        };
        assert_eq!(
            resolve_command("rust", Some(&o)).unwrap_err(),
            "definitely-not-installed-lsp"
        );
        let o = Override {
            command: Some(vec!["/bin/sh".into(), "-c".into()]),
            ..Default::default()
        };
        assert_eq!(resolve_command("rust", Some(&o)).unwrap()[0], "/bin/sh");
    }

    #[test]
    fn configuration_sections() {
        let s = json!({"rust-analyzer": {"check": {"command": "clippy"}}});
        assert_eq!(
            section(&s, Some("rust-analyzer.check.command")),
            json!("clippy")
        );
        assert_eq!(section(&s, Some("other")), Value::Null);
        assert_eq!(section(&s, None), s);
    }
}
