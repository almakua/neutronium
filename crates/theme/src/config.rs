use std::{collections::HashMap, path::PathBuf};

use gpui::Global;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SidebarPosition {
    // anything but "right" is left, so a typo does not discard the whole config
    Right,
    #[default]
    #[serde(other)]
    Left,
}

impl SidebarPosition {
    pub fn toggled(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

// `[vim]` in config.toml: leader key and key mappings by mode, `noremap` variants do not expand
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default)]
pub struct VimConfig {
    pub leader: String,
    pub nmap: HashMap<String, String>,
    pub imap: HashMap<String, String>,
    pub vmap: HashMap<String, String>,
    pub omap: HashMap<String, String>,
    pub nnoremap: HashMap<String, String>,
    pub inoremap: HashMap<String, String>,
    pub vnoremap: HashMap<String, String>,
    pub onoremap: HashMap<String, String>,
}

impl Default for VimConfig {
    fn default() -> Self {
        Self {
            leader: " ".into(),
            nmap: HashMap::new(),
            imap: HashMap::new(),
            vmap: HashMap::new(),
            omap: HashMap::new(),
            nnoremap: HashMap::new(),
            inoremap: HashMap::new(),
            vnoremap: HashMap::new(),
            onoremap: HashMap::new(),
        }
    }
}

// `[lsp.<language>]` in config.toml
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct LspConfig {
    pub command: Option<Vec<String>>,
    pub initialization_options: Option<toml::Value>,
    pub settings: Option<toml::Value>,
    pub format_on_save: Option<bool>,
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub theme: String,
    // interface font, JetBrains Mono when unset
    pub ui_font_family: Option<String>,
    pub font_family: String,
    pub font_size: f32,
    pub soft_wrap: bool,
    // terminal font falls back to the editor one when unset
    pub terminal_font_family: Option<String>,
    pub terminal_font_size: Option<f32>,
    pub terminal_scrollback: usize,
    // shell for new terminals, $SHELL when unset
    pub terminal_shell: Option<String>,
    // bring back panes, tabs and cursors of a folder when it is opened again
    pub restore_session: bool,
    // reveal the focused editor's file in the sidebar
    pub follow_active_file: bool,
    // fetch every 10 minutes while the window is active
    pub git_auto_fetch: bool,
    // where the sidebar sits, unless the user toggled it (state.json then wins)
    pub sidebar_position: SidebarPosition,
    // inline type and parameter hints from language servers
    pub inlay_hints: bool,
    // modal editing, toggled in settings and the command palette
    pub vim_mode: bool,
    // make the unnamed register the system clipboard
    pub vim_use_system_clipboard: bool,
    // how long an ambiguous mapping prefix waits for the next key
    pub vim_timeout_ms: u64,
    pub vim: VimConfig,
    // language servers by language: rust, python, typescript, go, bash, toml, json, markdown
    pub lsp: HashMap<String, LspConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: crate::DEFAULT_THEME.into(),
            ui_font_family: None,
            font_family: crate::fonts::default_mono_family(),
            font_size: 13.0,
            soft_wrap: false,
            terminal_font_family: None,
            terminal_font_size: None,
            terminal_scrollback: 10_000,
            terminal_shell: None,
            restore_session: true,
            follow_active_file: true,
            git_auto_fetch: true,
            sidebar_position: SidebarPosition::Left,
            inlay_hints: true,
            vim_mode: false,
            vim_use_system_clipboard: false,
            vim_timeout_ms: 300,
            vim: VimConfig::default(),
            lsp: HashMap::new(),
        }
    }
}

impl Global for Config {}

impl Config {
    pub fn dir() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join(".config/neutronium"))
    }

    pub fn path() -> Option<PathBuf> {
        Some(Self::dir()?.join("config.toml"))
    }

    pub fn themes_dir() -> Option<PathBuf> {
        Some(Self::dir()?.join("themes"))
    }

    // missing or invalid files fall back to defaults
    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    pub fn parse(text: &str) -> Self {
        toml::from_str(text).unwrap_or_default()
    }

    // like `parse` but says what is wrong, for reloads that keep the previous config
    pub fn parse_strict(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|err| describe(text, &err))
    }
}

// a toml error as `line 3: message`
pub(crate) fn describe(text: &str, err: &toml::de::Error) -> String {
    let message = err.message().lines().next().unwrap_or_default();
    match err.span() {
        Some(span) => {
            let line = text[..span.start.min(text.len())].matches('\n').count() + 1;
            format!("line {line}: {message}")
        }
        None => message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_config_keeps_defaults() {
        let config = Config::parse("font_size = 15.0");
        assert_eq!(config.font_size, 15.0);
        assert_eq!(config.font_family, "JetBrains Mono");
    }

    #[test]
    fn soft_wrap_flag() {
        assert!(!Config::default().soft_wrap);
        assert!(Config::parse("soft_wrap = true").soft_wrap);
    }

    #[test]
    fn terminal_settings() {
        let config = Config::default();
        assert_eq!(config.terminal_scrollback, 10_000);
        assert_eq!(config.terminal_font_family, None);
        let config = Config::parse("terminal_font_size = 12.5\nterminal_scrollback = 500");
        assert_eq!(config.terminal_font_size, Some(12.5));
        assert_eq!(config.terminal_scrollback, 500);
    }

    #[test]
    fn follow_active_file_defaults_on() {
        assert!(Config::default().follow_active_file);
        assert!(!Config::parse("follow_active_file = false").follow_active_file);
    }

    #[test]
    fn sidebar_position_parses() {
        assert_eq!(Config::default().sidebar_position, SidebarPosition::Left);
        let right = Config::parse("sidebar_position = \"right\"");
        assert_eq!(right.sidebar_position, SidebarPosition::Right);
        let typo = Config::parse("sidebar_position = \"middle\"\nfont_size = 20.0");
        assert_eq!(typo.sidebar_position, SidebarPosition::Left);
        assert_eq!(typo.font_size, 20.0);
        assert_eq!(SidebarPosition::Left.toggled(), SidebarPosition::Right);
    }

    #[test]
    fn lsp_tables_and_inlay_hints() {
        let config = Config::parse(
            "inlay_hints = false\n[lsp.rust]\ncommand = [\"ra\", \"-v\"]\nformat_on_save = false\n[lsp.rust.settings.check]\ncommand = \"clippy\"\n[lsp.python]\nenabled = false",
        );
        assert!(!config.inlay_hints);
        let rust = &config.lsp["rust"];
        assert_eq!(
            rust.command.as_deref(),
            Some(&["ra".to_string(), "-v".to_string()][..])
        );
        assert_eq!(rust.format_on_save, Some(false));
        assert!(rust.settings.is_some());
        assert_eq!(config.lsp["python"].enabled, Some(false));
        assert!(Config::default().inlay_hints);
    }

    #[test]
    fn strict_parse_reports_the_line() {
        assert!(Config::parse_strict("font_size = 12.0").is_ok());
        let err = Config::parse_strict("theme = \"x\"\nfont_size = \"big\"\n").unwrap_err();
        assert!(err.starts_with("line 2:"), "{err}");
        assert!(Config::parse_strict("not [valid").is_err());
    }

    #[test]
    fn new_settings_have_defaults() {
        let config = Config::default();
        assert!(config.restore_session);
        assert_eq!(config.ui_font_family, None);
        assert_eq!(config.terminal_shell, None);
        assert!(!Config::parse("restore_session = false").restore_session);
    }

    #[test]
    fn vim_settings_have_defaults() {
        let config = Config::default();
        assert!(!config.vim_mode);
        assert!(!config.vim_use_system_clipboard);
        assert_eq!(config.vim_timeout_ms, 300);
        assert_eq!(config.vim.leader, " ");
        assert!(config.vim.nmap.is_empty());
    }

    #[test]
    fn vim_tables_and_flags_parse() {
        let config = Config::parse(
            "vim_mode = true\nvim_timeout_ms = 500\nvim_use_system_clipboard = true\n[vim]\nleader = \",\"\nimap = { \"jk\" = \"<esc>\" }\nnmap = { \"<leader>w\" = \":w<cr>\" }\nnnoremap = { \"Q\" = \"<action>workspace::SplitRight\" }\n",
        );
        assert!(config.vim_mode && config.vim_use_system_clipboard);
        assert_eq!(config.vim_timeout_ms, 500);
        assert_eq!(config.vim.leader, ",");
        assert_eq!(config.vim.imap["jk"], "<esc>");
        assert_eq!(config.vim.nmap["<leader>w"], ":w<cr>");
        assert_eq!(config.vim.nnoremap["Q"], "<action>workspace::SplitRight");
        // a partial table keeps the other defaults
        let config = Config::parse("[vim]\nimap = { \"jj\" = \"<esc>\" }");
        assert_eq!(config.vim.leader, " ");
    }

    #[test]
    fn invalid_config_falls_back() {
        assert_eq!(Config::parse("not [valid"), Config::default());
    }
}
