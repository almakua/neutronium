use std::{fs, io, path::Path};

use crate::{
    ignored::Matcher,
    tree::{Kind, RawEntry},
};

// reads one directory, hiding `.git` and flagging gitignored entries
pub fn read_dir(
    top: &Path,
    dir: &Path,
    parent_ignored: bool,
    use_matcher: bool,
) -> io::Result<Vec<RawEntry>> {
    let matcher = (use_matcher && !parent_ignored).then(|| Matcher::for_dir(top, dir));
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        // symlinks to directories behave like directories
        let is_dir = if file_type.is_symlink() {
            fs::metadata(entry.path()).is_ok_and(|m| m.is_dir())
        } else {
            file_type.is_dir()
        };
        let ignored = parent_ignored
            || matcher
                .as_ref()
                .is_some_and(|m| m.is_ignored(&entry.path(), is_dir));
        out.push(RawEntry {
            name,
            kind: if is_dir { Kind::Dir } else { Kind::File },
            ignored,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_git_and_marks_ignored() {
        let dir = std::env::temp_dir().join(format!("neu-read-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::create_dir_all(dir.join("target")).unwrap();
        fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        fs::write(dir.join("a.rs"), "").unwrap();
        let mut entries = read_dir(&dir, &dir, false, true).unwrap();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<_> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.ignored))
            .collect();
        assert_eq!(
            names,
            [(".gitignore", false), ("a.rs", false), ("target", true)]
        );
        let inner = read_dir(&dir, &dir, true, true).unwrap();
        assert!(inner.iter().all(|e| e.ignored));
        let _ = fs::remove_dir_all(&dir);
    }
}
