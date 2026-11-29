use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

// an embedded svg and the color it is tinted with
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Icon {
    pub path: &'static str,
    pub color: u32,
}

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[
            $((
                concat!("icons/", $name, ".svg"),
                include_bytes!(concat!("../assets/icons/", $name, ".svg")),
            )),*
        ];
    };
}

icons!(
    "chevron-right",
    "chevron-down",
    "folder",
    "folder-open",
    "file",
    "rust",
    "toml",
    "json",
    "markdown",
    "python",
    "javascript",
    "typescript",
    "go",
    "shell",
    "yaml",
    "html",
    "css",
    "lock",
    "git",
    "image",
    "new-file",
    "new-folder",
    "collapse-all",
    "refresh",
    "eye",
    "eye-off",
    "plus",
    "minus",
    "undo",
    "pull",
    "push",
    "history",
    "git-branch",
    "sync",
    "columns",
    "rows",
    "arrow-up",
    "arrow-down",
    "check",
    "files",
    "x",
    "edit",
    "trash",
    "panel-left",
    "panel-right",
    "search",
    "case",
    "whole-word",
    "regex",
    "replace",
    "flask",
    "play",
);

// serves the embedded icons to gpui's `svg()`
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

const MUTED: u32 = 0x8b93a5;
const FOLDER: u32 = 0x7aa2c8;

pub fn folder_icon(open: bool) -> Icon {
    Icon {
        path: if open {
            "icons/folder-open.svg"
        } else {
            "icons/folder.svg"
        },
        color: FOLDER,
    }
}

// icon by well known name first, then by extension
pub fn file_icon(name: &str) -> Icon {
    let lower = name.to_lowercase();
    let (path, color) = match lower.as_str() {
        "cargo.lock" | "package-lock.json" | "yarn.lock" | "pnpm-lock.yaml" | "go.sum"
        | "poetry.lock" => ("lock", MUTED),
        ".gitignore" | ".gitattributes" | ".gitmodules" | ".gitkeep" | ".mailmap" => {
            ("git", 0xf1502f)
        }
        "makefile" | "dockerfile" | ".bashrc" | ".zshrc" | ".zshenv" | ".profile" => {
            ("shell", 0x89e051)
        }
        "cargo.toml" | "rust-toolchain.toml" => ("toml", 0xdea584),
        "go.mod" => ("go", 0x00add8),
        _ => match lower.rsplit_once('.').map(|(_, ext)| ext) {
            Some("rs") => ("rust", 0xdea584),
            Some("toml") => ("toml", 0x9c7a5b),
            Some("json" | "jsonc" | "json5") => ("json", 0xe5c07b),
            Some("md" | "markdown" | "mdx") => ("markdown", 0x519aba),
            Some("py" | "pyi") => ("python", 0xffd43b),
            Some("js" | "mjs" | "cjs" | "jsx") => ("javascript", 0xf1e05a),
            Some("ts" | "mts" | "cts" | "tsx") => ("typescript", 0x3178c6),
            Some("go") => ("go", 0x00add8),
            Some("sh" | "bash" | "zsh" | "fish") => ("shell", 0x89e051),
            Some("yaml" | "yml") => ("yaml", 0xe06c75),
            Some("html" | "htm") => ("html", 0xe44d26),
            Some("css" | "scss" | "sass" | "less") => ("css", 0xa074c4),
            Some("lock") => ("lock", MUTED),
            Some("png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "ico" | "bmp" | "avif") => {
                ("image", 0xc678dd)
            }
            _ => ("file", MUTED),
        },
    };
    Icon {
        path: ICONS
            .iter()
            .map(|(p, _)| *p)
            .find(|p| {
                p.strip_prefix("icons/")
                    .and_then(|p| p.strip_suffix(".svg"))
                    == Some(path)
            })
            .unwrap_or("icons/file.svg"),
        color,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_by_name_then_extension() {
        assert_eq!(file_icon("main.rs").path, "icons/rust.svg");
        assert_eq!(file_icon("Cargo.lock").path, "icons/lock.svg");
        assert_eq!(file_icon("Cargo.toml").path, "icons/toml.svg");
        assert_eq!(file_icon(".gitignore").path, "icons/git.svg");
        assert_eq!(file_icon("PHOTO.PNG").path, "icons/image.svg");
        assert_eq!(file_icon("notes.md").path, "icons/markdown.svg");
        assert_eq!(file_icon("app.tsx").path, "icons/typescript.svg");
        assert_eq!(file_icon("README").path, "icons/file.svg");
        assert_eq!(file_icon("Makefile").path, "icons/shell.svg");
    }

    #[test]
    fn every_icon_is_embedded() {
        for (name, bytes) in ICONS {
            assert!(!bytes.is_empty(), "{name}");
            assert!(Assets.load(name).unwrap().is_some());
        }
        assert_eq!(folder_icon(true).path, "icons/folder-open.svg");
    }
}
