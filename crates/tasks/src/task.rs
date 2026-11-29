use std::path::{Path, PathBuf};

// where a task came from, shown as a badge in the picker
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Cargo,
    Npm,
    Make,
    Just,
    Python,
    Go,
    User,
}

impl Source {
    pub fn badge(self) -> &'static str {
        match self {
            Source::Cargo => "cargo",
            Source::Npm => "npm",
            Source::Make => "make",
            Source::Just => "just",
            Source::Python => "python",
            Source::Go => "go",
            Source::User => "user",
        }
    }
}

// how the output of a task is searched for file locations
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Matcher {
    #[default]
    None,
    Rust,
    Go,
    Typescript,
    Python,
    Generic,
}

impl Matcher {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "" | "none" => Matcher::None,
            "rustc" | "cargo" | "rust" => Matcher::Rust,
            "go" => Matcher::Go,
            "tsc" | "typescript" | "eslint" | "node" => Matcher::Typescript,
            "python" | "pytest" => Matcher::Python,
            "generic" | "gcc" => Matcher::Generic,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub label: String,
    pub command: String,
    pub args: Vec<String>,
    // relative to the root unless absolute
    pub cwd: Option<String>,
    pub env: Vec<(String, String)>,
    pub matcher: Matcher,
    pub source: Source,
}

impl Task {
    pub fn new(
        label: impl Into<String>,
        source: Source,
        matcher: Matcher,
        command: &str,
        args: &[&str],
    ) -> Self {
        Self {
            label: label.into(),
            command: command.to_string(),
            args: args.iter().map(|a| a.to_string()).collect(),
            cwd: None,
            env: Vec::new(),
            matcher,
            source,
        }
    }

    // the line handed to the shell: the command as written, then quoted arguments
    pub fn shell_line(&self) -> String {
        let mut line = self.command.clone();
        for arg in &self.args {
            line.push(' ');
            line.push_str(&quote(arg));
        }
        line
    }

    // the working directory against the root
    pub fn working_dir(&self, root: &Path) -> PathBuf {
        match self.cwd.as_deref().filter(|c| !c.is_empty()) {
            Some(cwd) => root.join(cwd),
            None => root.to_path_buf(),
        }
    }
}

// quotes a shell argument unless it only has safe characters
pub fn quote(text: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "/._-+@%:,=~".contains(c);
    if !text.is_empty() && text.chars().all(safe) {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_line_quotes_arguments_only() {
        let mut task = Task::new("t", Source::User, Matcher::None, "cargo test && echo", &[]);
        task.args = vec!["a b".into(), "it's".into(), "plain".into()];
        assert_eq!(
            task.shell_line(),
            "cargo test && echo 'a b' 'it'\\''s' plain"
        );
    }

    #[test]
    fn working_dir_is_relative_to_the_root() {
        let mut task = Task::new("t", Source::User, Matcher::None, "x", &[]);
        assert_eq!(task.working_dir(Path::new("/r")), Path::new("/r"));
        task.cwd = Some("sub".into());
        assert_eq!(task.working_dir(Path::new("/r")), Path::new("/r/sub"));
        task.cwd = Some("/abs".into());
        assert_eq!(task.working_dir(Path::new("/r")), Path::new("/abs"));
    }

    #[test]
    fn matcher_names() {
        assert_eq!(Matcher::from_name("rustc"), Some(Matcher::Rust));
        assert_eq!(Matcher::from_name("ESLint"), Some(Matcher::Typescript));
        assert_eq!(Matcher::from_name(""), Some(Matcher::None));
        assert_eq!(Matcher::from_name("zzz"), None);
    }
}
