use std::path::Path;

use toml_edit::{DocumentMut, Item, Table, value};

// a value written to config.toml
#[derive(Clone, Debug, PartialEq)]
pub enum Setting {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    // removes the key so the default applies again
    Unset,
}

// sets `path` (like `["lsp", "rust", "format_on_save"]`) and returns the new text, comments and
// the order of everything else stay as they are
pub fn edit_config_text(text: &str, path: &[&str], setting: &Setting) -> Result<String, String> {
    let mut doc: DocumentMut = text.parse().map_err(|err| format!("config.toml: {err}"))?;
    let Some((last, parents)) = path.split_last() else {
        return Err("empty key".into());
    };
    let mut table: &mut Table = doc.as_table_mut();
    for key in parents {
        if !table.contains_key(key) {
            if *setting == Setting::Unset {
                return Ok(doc.to_string());
            }
            let mut child = Table::new();
            child.set_implicit(true);
            table.insert(key, Item::Table(child));
        }
        table = table
            .get_mut(key)
            .and_then(Item::as_table_mut)
            .ok_or_else(|| format!("{key} is not a table"))?;
    }
    match setting {
        Setting::Unset => {
            table.remove(last);
        }
        Setting::Bool(v) => set_item(table, last, value(*v)),
        Setting::Int(v) => set_item(table, last, value(*v)),
        Setting::Float(v) => set_item(table, last, value(*v)),
        Setting::Str(v) => set_item(table, last, value(v.as_str())),
    }
    Ok(doc.to_string())
}

// replaces the value in place, so the key's comments and the one trailing the value stay
fn set_item(table: &mut Table, key: &str, mut new: Item) {
    let Some(slot) = table.get_mut(key) else {
        table.insert(key, new);
        return;
    };
    if let (Some(old), Some(new_value)) = (slot.as_value(), new.as_value_mut()) {
        *new_value.decor_mut() = old.decor().clone();
    }
    *slot = new;
}

// edits the file at `path`, creating it when missing, and refuses to touch an invalid one
pub fn set_config_value(path: &Path, key: &[&str], setting: &Setting) -> Result<(), String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err.to_string()),
    };
    let edited = edit_config_text(&text, key, setting)?;
    if edited == text {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    }
    // write next to the file and rename so a watcher never sees half a file
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, edited).map_err(|err| err.to_string())?;
    std::fs::rename(&tmp, path).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# my config\ntheme = \"dark\" # the look\n\nfont_size = 13.0\n\n[lsp.rust]\n# keep this\ncommand = [\"ra\"]\n";

    #[test]
    fn replacing_a_value_keeps_comments_and_layout() {
        let out = edit_config_text(SAMPLE, &["theme"], &Setting::Str("light".into())).unwrap();
        assert_eq!(out, SAMPLE.replace("theme = \"dark\"", "theme = \"light\""));
    }

    #[test]
    fn new_keys_are_appended_and_nested_tables_created() {
        let out = edit_config_text(SAMPLE, &["soft_wrap"], &Setting::Bool(true)).unwrap();
        assert!(out.contains("soft_wrap = true"));
        assert!(out.starts_with("# my config\n"));
        assert!(out.contains("# keep this"));
        let out =
            edit_config_text("", &["lsp", "go", "format_on_save"], &Setting::Bool(false)).unwrap();
        let config = crate::Config::parse_strict(&out).unwrap();
        assert_eq!(config.lsp["go"].format_on_save, Some(false));
    }

    #[test]
    fn existing_tables_are_edited_in_place() {
        let out = edit_config_text(
            SAMPLE,
            &["lsp", "rust", "format_on_save"],
            &Setting::Bool(true),
        )
        .unwrap();
        assert!(out.contains("# keep this\ncommand = [\"ra\"]"));
        let config = crate::Config::parse_strict(&out).unwrap();
        assert_eq!(config.lsp["rust"].format_on_save, Some(true));
    }

    #[test]
    fn unset_removes_the_key_only() {
        let out = edit_config_text(SAMPLE, &["font_size"], &Setting::Unset).unwrap();
        assert!(!out.contains("font_size"));
        assert!(out.contains("# the look"));
        let same =
            edit_config_text(SAMPLE, &["lsp", "python", "enabled"], &Setting::Unset).unwrap();
        assert_eq!(same, SAMPLE);
    }

    #[test]
    fn numbers_roundtrip() {
        let out = edit_config_text(SAMPLE, &["font_size"], &Setting::Float(14.5)).unwrap();
        assert_eq!(crate::Config::parse(&out).font_size, 14.5);
        let out = edit_config_text(SAMPLE, &["terminal_scrollback"], &Setting::Int(500)).unwrap();
        assert_eq!(crate::Config::parse(&out).terminal_scrollback, 500);
    }

    #[test]
    fn an_invalid_file_is_refused() {
        assert!(edit_config_text("not [valid", &["theme"], &Setting::Str("x".into())).is_err());
    }
}
