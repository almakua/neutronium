use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const EXTENSION: &str = "neutronium-workspace";

pub fn is_workspace_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == EXTENSION)
}

#[derive(Serialize, Deserialize, Default)]
struct Raw {
    #[serde(default)]
    folders: Vec<Folder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settings: Option<toml::Table>,
}

#[derive(Serialize, Deserialize)]
struct Folder {
    path: String,
}

// a parsed `.neutronium-workspace`: folders made absolute and the settings of the window
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkspaceFile {
    pub folders: Vec<PathBuf>,
    pub settings: Option<toml::Table>,
}

// relative folder paths are taken against the folder holding the file
pub fn parse(text: &str, base: &Path) -> Result<WorkspaceFile, String> {
    let raw: Raw = toml::from_str(text).map_err(|e| e.to_string())?;
    let folders: Vec<PathBuf> = raw
        .folders
        .into_iter()
        .map(|f| {
            let path = Path::new(&f.path);
            if path.is_absolute() {
                path.to_path_buf()
            } else {
                base.join(path)
            }
        })
        .collect();
    Ok(WorkspaceFile {
        folders: crate::dedup(folders),
        settings: raw.settings.filter(|t| !t.is_empty()),
    })
}

// folders inside the file's folder are written relative to it
pub fn serialize(file: &WorkspaceFile, base: &Path) -> String {
    let raw = Raw {
        folders: file
            .folders
            .iter()
            .map(|folder| Folder {
                path: folder
                    .strip_prefix(base)
                    .ok()
                    .filter(|rel| !rel.as_os_str().is_empty())
                    .unwrap_or(folder)
                    .to_string_lossy()
                    .into_owned(),
            })
            .collect(),
        settings: file.settings.clone(),
    };
    toml::to_string(&raw).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_check() {
        assert!(is_workspace_file(Path::new("/a/x.neutronium-workspace")));
        assert!(!is_workspace_file(Path::new("/a/x.toml")));
    }

    #[test]
    fn relative_and_absolute_folders() {
        let text =
            "folders = [{ path = \"app\" }, { path = \"/abs/lib\" }, { path = \"../up\" }]\n";
        let file = parse(text, Path::new("/w")).unwrap();
        assert_eq!(
            file.folders,
            [
                PathBuf::from("/w/app"),
                PathBuf::from("/abs/lib"),
                PathBuf::from("/w/../up")
            ]
        );
        assert_eq!(file.settings, None);
    }

    #[test]
    fn round_trip_with_settings() {
        let dir = std::env::temp_dir().join(format!("neu-wsfile-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        let base = crate::canonical(&dir);
        let mut settings = toml::Table::new();
        settings.insert("font_size".into(), toml::Value::Float(15.0));
        let file = WorkspaceFile {
            folders: vec![base.join("app"), PathBuf::from("/elsewhere/lib")],
            settings: Some(settings),
        };
        let text = serialize(&file, &base);
        assert!(text.contains("path = \"app\""), "{text}");
        assert!(text.contains("path = \"/elsewhere/lib\""), "{text}");
        assert_eq!(parse(&text, &base).unwrap(), file);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_files_are_errors_and_empty_is_fine() {
        assert!(parse("folders = 3", Path::new("/w")).is_err());
        assert_eq!(
            parse("", Path::new("/w")).unwrap(),
            WorkspaceFile::default()
        );
    }

    #[test]
    fn duplicate_folders_collapse() {
        let text = "folders = [{ path = \"a\" }, { path = \"a\" }]";
        assert_eq!(parse(text, Path::new("/w")).unwrap().folders.len(), 1);
    }
}
