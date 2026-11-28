use std::path::Path;

use ignore::{
    Match,
    gitignore::{Gitignore, GitignoreBuilder},
};

// gitignore rules from the repo top down to a directory
pub struct Matcher {
    layers: Vec<Gitignore>,
}

impl Matcher {
    // `top` is the repository root (or the workspace root outside a repository)
    pub fn for_dir(top: &Path, dir: &Path) -> Self {
        let mut layers = Vec::new();
        let exclude = top.join(".git/info/exclude");
        if exclude.is_file() {
            let mut builder = GitignoreBuilder::new(top);
            builder.add(&exclude);
            layers.extend(builder.build());
        }
        let rel = dir.strip_prefix(top).unwrap_or(Path::new(""));
        let mut current = top.to_path_buf();
        let mut chain = vec![current.clone()];
        for part in rel.components() {
            current.push(part);
            chain.push(current.clone());
        }
        for step in chain {
            let file = step.join(".gitignore");
            if file.is_file() {
                let mut builder = GitignoreBuilder::new(&step);
                builder.add(&file);
                layers.extend(builder.build());
            }
        }
        Self { layers }
    }

    pub fn is_ignored(&self, path: &Path, is_dir: bool) -> bool {
        for layer in self.layers.iter().rev() {
            match layer.matched(path, is_dir) {
                Match::Ignore(_) => return true,
                Match::Whitelist(_) => return false,
                Match::None => {}
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("neu-ign-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        dir
    }

    #[test]
    fn nested_rules_and_whitelist() {
        let top = temp("m");
        fs::write(top.join(".gitignore"), "*.log\ntarget/\n").unwrap();
        fs::write(top.join("sub/.gitignore"), "!keep.log\nlocal.txt\n").unwrap();
        let root = Matcher::for_dir(&top, &top);
        assert!(root.is_ignored(&top.join("a.log"), false));
        assert!(root.is_ignored(&top.join("target"), true));
        assert!(!root.is_ignored(&top.join("a.txt"), false));
        let sub = Matcher::for_dir(&top, &top.join("sub"));
        assert!(sub.is_ignored(&top.join("sub/x.log"), false));
        assert!(!sub.is_ignored(&top.join("sub/keep.log"), false));
        assert!(sub.is_ignored(&top.join("sub/local.txt"), false));
        let _ = fs::remove_dir_all(&top);
    }
}
