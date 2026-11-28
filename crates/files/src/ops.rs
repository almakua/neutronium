use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};

#[derive(Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    Separator,
    Reserved,
    TooLong,
    Exists,
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "A name must be provided",
            Self::Separator => "A name cannot contain / or a null character",
            Self::Reserved => "This name is not allowed",
            Self::TooLong => "This name is too long",
            Self::Exists => "A file or folder with this name already exists",
        })
    }
}

// checks a new or renamed entry name, `renaming` is the entry being renamed (its own name is fine)
pub fn validate_name(name: &str, dir: &Path, renaming: Option<&Path>) -> Result<(), NameError> {
    if name.trim().is_empty() {
        return Err(NameError::Empty);
    }
    if name.contains('/') || name.contains('\0') {
        return Err(NameError::Separator);
    }
    if name == "." || name == ".." {
        return Err(NameError::Reserved);
    }
    if name.len() > 255 {
        return Err(NameError::TooLong);
    }
    let target = dir.join(name);
    if let Some(from) = renaming {
        // same name with other letters is a case only rename, fine on a case insensitive disk
        if from == target || same_entry_ignoring_case(from, &target) {
            return Ok(());
        }
    }
    if target.symlink_metadata().is_ok() {
        return Err(NameError::Exists);
    }
    Ok(())
}

fn same_entry_ignoring_case(a: &Path, b: &Path) -> bool {
    a.parent() == b.parent()
        && a.file_name().map(|n| n.to_string_lossy().to_lowercase())
            == b.file_name().map(|n| n.to_string_lossy().to_lowercase())
}

#[derive(Debug, PartialEq, Eq)]
pub enum MoveError {
    IntoItself,
    SameFolder,
    Exists,
}

impl fmt::Display for MoveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::IntoItself => "A folder cannot be moved into itself",
            Self::SameFolder => "The item is already in this folder",
            Self::Exists => "An item with this name already exists in the destination",
        })
    }
}

// path only rules for moving `src` into the folder `dest_dir`, returns the new path
pub fn move_target(src: &Path, dest_dir: &Path) -> Result<PathBuf, MoveError> {
    if dest_dir.starts_with(src) {
        return Err(MoveError::IntoItself);
    }
    if src.parent() == Some(dest_dir) {
        return Err(MoveError::SameFolder);
    }
    let name = src.file_name().ok_or(MoveError::IntoItself)?;
    Ok(dest_dir.join(name))
}

// like `move_target` but also refuses to overwrite
pub fn checked_move_target(src: &Path, dest_dir: &Path) -> Result<PathBuf, MoveError> {
    let target = move_target(src, dest_dir)?;
    if target.symlink_metadata().is_ok() {
        return Err(MoveError::Exists);
    }
    Ok(target)
}

// "name copy.ext", then "name copy 2.ext" and so on, first one that is free
pub fn copy_name(path: &Path, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let dir = path.parent().unwrap_or(Path::new(""));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    let name = name.unwrap_or_default();
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name.as_str(), ""),
    };
    let mut n = 1;
    loop {
        let suffix = if n == 1 {
            " copy".to_string()
        } else {
            format!(" copy {n}")
        };
        let candidate = dir.join(format!("{stem}{suffix}{ext}"));
        if !exists(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

pub fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

pub fn copy_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    let meta = src.symlink_metadata()?;
    if meta.file_type().is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(src)?, dst)
    } else if meta.is_dir() {
        fs::create_dir(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(src, dst).map(drop)
    }
}

// renames, falling back to copy and remove across devices
pub fn move_entry(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::CrossesDevices => {
            copy_recursive(src, dst)?;
            if src.is_dir() && !src.is_symlink() {
                fs::remove_dir_all(src)
            } else {
                fs::remove_file(src)
            }
        }
        Err(err) => Err(err),
    }
}

// copies `src` into `dest_dir`, picking a free "copy" name when the name is taken
pub fn copy_into(src: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
    let name = src
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let mut target = dest_dir.join(name);
    if exists(&target) {
        target = copy_name(&target, exists);
    }
    copy_recursive(src, &target)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("neu-ops-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn name_rules() {
        let dir = temp("names");
        fs::write(dir.join("taken.txt"), "").unwrap();
        assert_eq!(validate_name("", &dir, None), Err(NameError::Empty));
        assert_eq!(validate_name("  ", &dir, None), Err(NameError::Empty));
        assert_eq!(validate_name("a/b", &dir, None), Err(NameError::Separator));
        assert_eq!(validate_name("..", &dir, None), Err(NameError::Reserved));
        assert_eq!(
            validate_name("taken.txt", &dir, None),
            Err(NameError::Exists)
        );
        assert_eq!(validate_name("free.txt", &dir, None), Ok(()));
        assert_eq!(
            validate_name(&"x".repeat(300), &dir, None),
            Err(NameError::TooLong)
        );
        let own = dir.join("taken.txt");
        assert_eq!(validate_name("taken.txt", &dir, Some(&own)), Ok(()));
        assert_eq!(validate_name("TAKEN.txt", &dir, Some(&own)), Ok(()));
        fs::write(dir.join("other.txt"), "").unwrap();
        assert_eq!(
            validate_name("other.txt", &dir, Some(&own)),
            Err(NameError::Exists)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn move_rules() {
        let src = Path::new("/r/a");
        assert_eq!(
            move_target(src, Path::new("/r/a")),
            Err(MoveError::IntoItself)
        );
        assert_eq!(
            move_target(src, Path::new("/r/a/b/c")),
            Err(MoveError::IntoItself)
        );
        assert_eq!(
            move_target(src, Path::new("/r")),
            Err(MoveError::SameFolder)
        );
        assert_eq!(
            move_target(src, Path::new("/r/b")),
            Ok(PathBuf::from("/r/b/a"))
        );
        // a sibling with a common prefix is not inside
        assert_eq!(
            move_target(src, Path::new("/r/ab")),
            Ok(PathBuf::from("/r/ab/a"))
        );
    }

    #[test]
    fn checked_move_refuses_overwrite() {
        let dir = temp("move");
        fs::create_dir_all(dir.join("x")).unwrap();
        fs::write(dir.join("f"), "").unwrap();
        fs::write(dir.join("x/f"), "").unwrap();
        assert_eq!(
            checked_move_target(&dir.join("f"), &dir.join("x")),
            Err(MoveError::Exists)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_names() {
        let none = |_: &Path| false;
        assert_eq!(
            copy_name(Path::new("/d/a.rs"), none),
            Path::new("/d/a copy.rs")
        );
        assert_eq!(
            copy_name(Path::new("/d/Makefile"), none),
            Path::new("/d/Makefile copy")
        );
        assert_eq!(
            copy_name(Path::new("/d/.env"), none),
            Path::new("/d/.env copy")
        );
        assert_eq!(
            copy_name(Path::new("/d/x.tar.gz"), none),
            Path::new("/d/x.tar copy.gz")
        );
        let taken = |p: &Path| p == Path::new("/d/a copy.rs") || p == Path::new("/d/a copy 2.rs");
        assert_eq!(
            copy_name(Path::new("/d/a.rs"), taken),
            Path::new("/d/a copy 3.rs")
        );
    }

    #[test]
    fn copy_and_move_trees() {
        let dir = temp("tree");
        fs::create_dir_all(dir.join("src/inner")).unwrap();
        fs::write(dir.join("src/inner/f.txt"), "hi").unwrap();
        fs::create_dir_all(dir.join("dst")).unwrap();
        let copied = copy_into(&dir.join("src"), &dir.join("dst")).unwrap();
        assert_eq!(
            fs::read_to_string(copied.join("inner/f.txt")).unwrap(),
            "hi"
        );
        let again = copy_into(&dir.join("src"), &dir.join("dst")).unwrap();
        assert_eq!(again, dir.join("dst/src copy"));
        move_entry(&dir.join("src"), &dir.join("moved")).unwrap();
        assert!(!dir.join("src").exists() && dir.join("moved/inner/f.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
