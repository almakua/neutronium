// the texts of the status bar, kept apart from the views so they can be tested

// what owns the keyboard focus, which decides the mode block
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Terminal,
    Editor,
    Other,
}

// the text of the mode block: TERM, EDIT, vim's mode, or the tile kind of another item
pub fn mode_block(focus: Focus, vim: Option<&str>, kind: &str) -> String {
    match focus {
        Focus::Terminal => "TERM".into(),
        Focus::Editor => vim.map_or("EDIT".into(), |mode| mode.to_string()),
        Focus::Other if kind.is_empty() => "VIEW".into(),
        Focus::Other => kind.to_uppercase(),
    }
}

pub fn position_label(line: usize, col: usize) -> String {
    format!("Ln {line}, Col {col}")
}

pub fn pty_label(pid: i32, cols: usize, rows: usize) -> String {
    format!("pty {pid} \u{b7} {cols}\u{d7}{rows}")
}

pub fn bonded_label(panes: usize) -> String {
    format!("{panes} bonded")
}

pub fn files_label(count: usize) -> String {
    match count {
        1 => "~1 file".into(),
        n => format!("~{n} files"),
    }
}

pub fn errors_label(count: usize) -> String {
    match count {
        1 => "\u{25cf} 1 error".into(),
        n => format!("\u{25cf} {n} errors"),
    }
}

// `~2` and `+1` of the title bar, left out when zero
pub fn change_marks(modified: usize, added: usize) -> (Option<String>, Option<String>) {
    (
        (modified > 0).then(|| format!("~{modified}")),
        (added > 0).then(|| format!("+{added}")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mode_block_follows_the_focus() {
        assert_eq!(mode_block(Focus::Terminal, None, "term"), "TERM");
        assert_eq!(mode_block(Focus::Editor, None, "rust"), "EDIT");
        assert_eq!(mode_block(Focus::Editor, Some("NORMAL"), "rust"), "NORMAL");
        assert_eq!(mode_block(Focus::Other, None, "conf"), "CONF");
        assert_eq!(mode_block(Focus::Other, None, "diff"), "DIFF");
        assert_eq!(mode_block(Focus::Other, None, ""), "VIEW");
    }

    #[test]
    fn labels() {
        assert_eq!(position_label(3, 14), "Ln 3, Col 14");
        assert_eq!(pty_label(48213, 212, 47), "pty 48213 \u{b7} 212\u{d7}47");
        assert_eq!(bonded_label(2), "2 bonded");
        assert_eq!(files_label(1), "~1 file");
        assert_eq!(files_label(2), "~2 files");
        assert_eq!(errors_label(1), "\u{25cf} 1 error");
        assert_eq!(errors_label(0), "\u{25cf} 0 errors");
        assert_eq!(change_marks(2, 0), (Some("~2".into()), None));
        assert_eq!(change_marks(0, 1), (None, Some("+1".into())));
    }
}
