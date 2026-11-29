mod config;
mod edit;
pub mod fonts;
pub mod metrics;

pub use config::{Config, LspConfig, SidebarPosition};
pub use edit::{Setting, edit_config_text, set_config_value};

use std::collections::HashMap;

use gpui::{Global, Hsla, Rgba, rgb, rgba};
use serde::Deserialize;

// the theme used when `theme` is unset or unknown
pub const DEFAULT_THEME: &str = "catppuccin-mocha";

#[derive(Clone, PartialEq)]
pub struct Syntax {
    pub keyword: Hsla,
    pub string: Hsla,
    pub comment: Hsla,
    pub function: Hsla,
    pub r#type: Hsla,
    pub number: Hsla,
    pub constant: Hsla,
    pub variable: Hsla,
    pub property: Hsla,
    pub operator: Hsla,
    pub punctuation: Hsla,
    pub attribute: Hsla,
    pub tag: Hsla,
    // function parameters
    pub parameter: Hsla,
    // macro invocations
    pub r#macro: Hsla,
    // draw comments in italics
    pub italic_comments: bool,
}

// accent of an element tile by the kind of what it shows
#[derive(Clone, PartialEq)]
pub struct TileAccents {
    pub term: Hsla,
    pub rust: Hsla,
    pub config: Hsla,
    pub markdown: Hsla,
    pub log: Hsla,
    pub code: Hsla,
    pub git: Hsla,
    pub other: Hsla,
}

impl TileAccents {
    fn blank() -> Self {
        Self {
            term: BLANK,
            rust: BLANK,
            config: BLANK,
            markdown: BLANK,
            log: BLANK,
            code: BLANK,
            git: BLANK,
            other: BLANK,
        }
    }

    fn slot(&mut self, name: &str) -> Option<&mut Hsla> {
        Some(match name {
            "term" => &mut self.term,
            "rust" => &mut self.rust,
            "config" => &mut self.config,
            "markdown" => &mut self.markdown,
            "log" => &mut self.log,
            "code" => &mut self.code,
            "git" => &mut self.git,
            "other" => &mut self.other,
            _ => return None,
        })
    }
}

// placeholder of a slot that `Chrome` fills in
const BLANK: Hsla = Hsla {
    h: 0.,
    s: 0.,
    l: 0.,
    a: 0.,
};

// `color` at the given alpha, whatever alpha it had
pub fn with_alpha(color: Hsla, alpha: f32) -> Hsla {
    Hsla { a: alpha, ..color }
}

// linear mix in rgb, `t` 0 gives `a` and 1 gives `b`
pub fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    Rgba {
        r: lerp(a.r, b.r),
        g: lerp(a.g, b.g),
        b: lerp(a.b, b.b),
        a: lerp(a.a, b.a),
    }
    .into()
}

// the glow of a focused or running element: a ring and a soft halo
pub fn ring_alpha(color: Hsla) -> Hsla {
    with_alpha(color, 0.2)
}

pub fn halo_alpha(color: Hsla) -> Hsla {
    with_alpha(color, 0.33)
}

// black red green yellow blue magenta cyan white, then the bright variants
pub const ANSI_NAMES: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright_black",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_white",
];

#[derive(Clone, PartialEq)]
pub struct Theme {
    pub bg: Hsla,
    pub panel_bg: Hsla,
    pub border: Hsla,
    pub fg: Hsla,
    pub muted_fg: Hsla,
    pub accent: Hsla,
    pub hover: Hsla,
    pub tab_active: Hsla,
    pub tab_inactive: Hsla,
    // the three depths of the chrome: crust is the darkest, then mantle, then bg
    pub crust: Hsla,
    pub mantle: Hsla,
    pub surface0: Hsla,
    pub surface1: Hsla,
    pub surface2: Hsla,
    // secondary and muted text, overlay2 and overlay1 in Catppuccin
    pub subtle_fg: Hsla,
    pub faint_fg: Hsla,
    // the prompt box and its caret
    pub prompt: Hsla,
    // bonds between tiles
    pub bond: Hsla,
    // focus rings and tethers
    pub focus: Hsla,
    pub tile_accents: TileAccents,
    pub selection: Hsla,
    pub cursor: Hsla,
    pub find_match: Hsla,
    pub find_match_active: Hsla,
    pub bracket_match: Hsla,
    pub git_modified: Hsla,
    pub git_added: Hsla,
    pub git_deleted: Hsla,
    pub git_conflict: Hsla,
    pub diff_added_bg: Hsla,
    pub diff_removed_bg: Hsla,
    pub diff_added_word: Hsla,
    pub diff_removed_word: Hsla,
    // backgrounds of the two sides of a merge conflict
    pub conflict_ours_bg: Hsla,
    pub conflict_theirs_bg: Hsla,
    // language server diagnostics, inlay hints and popovers
    pub diag_error: Hsla,
    pub diag_warning: Hsla,
    pub diag_info: Hsla,
    pub diag_hint: Hsla,
    pub inlay_hint_fg: Hsla,
    pub inlay_hint_bg: Hsla,
    pub popover_bg: Hsla,
    pub popover_border: Hsla,
    // status of tasks and tests
    pub task_running: Hsla,
    pub task_success: Hsla,
    pub task_failed: Hsla,
    // jump labels of vim mode
    pub vim_label_bg: Hsla,
    pub vim_label_fg: Hsla,
    pub graph_lanes: [Hsla; 8],
    // terminal palette, indexed like ANSI_NAMES
    pub ansi: [Hsla; 16],
    pub syntax: Syntax,
}

impl Global for Theme {}

fn palette(colors: [u32; 16]) -> [Hsla; 16] {
    colors.map(|c| rgb(c).into())
}

fn palette8(colors: [u32; 8]) -> [Hsla; 8] {
    colors.map(|c| rgb(c).into())
}

// a theme file: optional `base`, any color of `Theme` by field name, and a `[syntax]` table
#[derive(Deserialize, Default)]
struct ThemeFile {
    base: Option<String>,
    #[serde(default)]
    syntax: HashMap<String, toml::Value>,
    #[serde(flatten)]
    colors: HashMap<String, toml::Value>,
}

// built in themes as (file name, label)
pub const BUILTIN_THEMES: [(&str, &str); 6] = [
    ("catppuccin-mocha", "Catppuccin Mocha"),
    ("catppuccin-macchiato", "Catppuccin Macchiato"),
    ("catppuccin-frappe", "Catppuccin Frapp\u{e9}"),
    ("catppuccin-latte", "Catppuccin Latte"),
    ("dark", "Dark"),
    ("light", "Light"),
];

// `#rrggbb` or `#rrggbbaa`
pub fn parse_color(text: &str) -> Option<Hsla> {
    let hex = text.trim().strip_prefix('#')?;
    let value = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        6 => Some(rgb(value).into()),
        8 => Some(rgba(value).into()),
        _ => None,
    }
}

impl Theme {
    fn builtin(name: &str) -> Option<Self> {
        Some(match name {
            "catppuccin-mocha" => Self::catppuccin(&MOCHA, false),
            "catppuccin-macchiato" => Self::catppuccin(&MACCHIATO, false),
            "catppuccin-frappe" => Self::catppuccin(&FRAPPE, false),
            "catppuccin-latte" => Self::catppuccin(&LATTE, true),
            "dark" => Self::dark(),
            "light" => Self::light(),
            _ => return None,
        })
    }

    // built in names first, then `~/.config/neutronium/themes/<name>.toml`
    pub fn by_name(name: &str) -> Self {
        Self::load(name).unwrap_or_else(|_| Self::catppuccin_mocha())
    }

    // like `by_name` but says why a theme could not be used
    pub fn load(name: &str) -> Result<Self, String> {
        if let Some(theme) = Self::builtin(name) {
            return Ok(theme);
        }
        let path = Config::themes_dir()
            .map(|dir| dir.join(format!("{name}.toml")))
            .ok_or_else(|| "no home directory".to_string())?;
        let text =
            std::fs::read_to_string(&path).map_err(|_| format!("theme \"{name}\" not found"))?;
        Self::parse(&text).map_err(|err| format!("theme {name}.toml {err}"))
    }

    // every theme name that can be picked: built in ones, then files of the themes folder
    pub fn names() -> Vec<String> {
        let mut names: Vec<String> = BUILTIN_THEMES.iter().map(|(n, _)| n.to_string()).collect();
        let mut custom: Vec<String> = Config::themes_dir()
            .and_then(|dir| std::fs::read_dir(dir).ok())
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                if path.extension()? != "toml" {
                    return None;
                }
                Some(path.file_stem()?.to_string_lossy().into_owned())
            })
            .filter(|name| !names.contains(name))
            .collect();
        custom.sort();
        names.extend(custom);
        names
    }

    // the text shown for a theme name
    pub fn label(name: &str) -> String {
        BUILTIN_THEMES
            .iter()
            .find(|(n, _)| *n == name)
            .map_or_else(|| name.to_string(), |(_, label)| label.to_string())
    }

    // partial overrides on top of the base theme, bad entries are ignored
    pub fn from_toml(text: &str) -> Self {
        Self::parse(text).unwrap_or_else(|_| Self::dark())
    }

    // as `from_toml` but a file that is not valid toml is an error
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: ThemeFile = toml::from_str(text).map_err(|err| config::describe(text, &err))?;
        let mut theme = file
            .base
            .as_deref()
            .and_then(Self::builtin)
            .unwrap_or_else(Self::dark);
        for (key, value) in &file.colors {
            if let Some(color) = value.as_str().and_then(parse_color) {
                theme.set_color(key, color);
            }
        }
        for (key, value) in &file.syntax {
            theme.syntax.set_value(key, value);
        }
        // slots the file leaves out follow the base slots it did change
        let touched = |name: &str| file.colors.contains_key(name);
        let derived = theme.chrome();
        derived.apply(&mut theme, |slot| {
            !touched(slot)
                && !(slot == "tile_accents"
                    && file.colors.keys().any(|k| k.starts_with("tile_accent_")))
                && derived_from(slot).iter().any(|src| touched(src))
        });
        Ok(theme)
    }

    fn set_color(&mut self, key: &str, color: Hsla) {
        if let Some(n) = key.strip_prefix("graph_lane_") {
            if let Some(slot) = n
                .parse::<usize>()
                .ok()
                .and_then(|n| self.graph_lanes.get_mut(n))
            {
                *slot = color;
            }
            return;
        }
        if let Some(name) = key.strip_prefix("ansi_") {
            if let Some(ix) = ANSI_NAMES.iter().position(|n| *n == name) {
                self.ansi[ix] = color;
            }
            return;
        }
        if let Some(name) = key.strip_prefix("tile_accent_") {
            if let Some(slot) = self.tile_accents.slot(name) {
                *slot = color;
            }
            return;
        }
        let slot = match key {
            "bg" => &mut self.bg,
            "panel_bg" => &mut self.panel_bg,
            "border" => &mut self.border,
            "fg" => &mut self.fg,
            "muted_fg" => &mut self.muted_fg,
            "accent" => &mut self.accent,
            "hover" => &mut self.hover,
            "tab_active" => &mut self.tab_active,
            "tab_inactive" => &mut self.tab_inactive,
            "crust" => &mut self.crust,
            "mantle" => &mut self.mantle,
            "surface0" => &mut self.surface0,
            "surface1" => &mut self.surface1,
            "surface2" => &mut self.surface2,
            "subtle_fg" => &mut self.subtle_fg,
            "faint_fg" => &mut self.faint_fg,
            "prompt" => &mut self.prompt,
            "bond" => &mut self.bond,
            "focus" => &mut self.focus,
            "selection" => &mut self.selection,
            "cursor" => &mut self.cursor,
            "find_match" => &mut self.find_match,
            "find_match_active" => &mut self.find_match_active,
            "bracket_match" => &mut self.bracket_match,
            "git_modified" => &mut self.git_modified,
            "git_added" => &mut self.git_added,
            "git_deleted" => &mut self.git_deleted,
            "git_conflict" => &mut self.git_conflict,
            "diff_added_bg" => &mut self.diff_added_bg,
            "diff_removed_bg" => &mut self.diff_removed_bg,
            "diff_added_word" => &mut self.diff_added_word,
            "diff_removed_word" => &mut self.diff_removed_word,
            "conflict_ours_bg" => &mut self.conflict_ours_bg,
            "conflict_theirs_bg" => &mut self.conflict_theirs_bg,
            "diag_error" => &mut self.diag_error,
            "diag_warning" => &mut self.diag_warning,
            "diag_info" => &mut self.diag_info,
            "diag_hint" => &mut self.diag_hint,
            "inlay_hint_fg" => &mut self.inlay_hint_fg,
            "inlay_hint_bg" => &mut self.inlay_hint_bg,
            "popover_bg" => &mut self.popover_bg,
            "popover_border" => &mut self.popover_border,
            "task_running" => &mut self.task_running,
            "task_success" => &mut self.task_success,
            "task_failed" => &mut self.task_failed,
            "vim_label_bg" => &mut self.vim_label_bg,
            "vim_label_fg" => &mut self.vim_label_fg,
            _ => return,
        };
        *slot = color;
    }

    pub fn catppuccin_mocha() -> Self {
        Self::catppuccin(&MOCHA, false)
    }

    // an official Catppuccin palette mapped with its style guide, flamingo and sapphire have
    // no slot yet
    fn catppuccin(p: &Palette, light: bool) -> Self {
        let c = |v: u32| -> Hsla { rgb(v).into() };
        // a color with an alpha byte
        let with = |v: u32, a: u32| -> Hsla { rgba(v << 8 | a).into() };
        // the official terminal mapping swaps the grays on light flavors
        let grays = if light {
            [p.subtext1, p.surface2, p.subtext0, p.surface1]
        } else {
            [p.surface1, p.subtext1, p.surface2, p.subtext0]
        };
        Self {
            bg: c(p.base),
            panel_bg: c(p.mantle),
            border: c(p.surface0),
            fg: c(p.text),
            muted_fg: c(p.overlay1),
            accent: c(p.mauve),
            hover: c(p.surface0),
            tab_active: c(p.base),
            tab_inactive: c(p.crust),
            crust: c(p.crust),
            mantle: c(p.mantle),
            surface0: c(p.surface0),
            surface1: c(p.surface1),
            surface2: c(p.surface2),
            subtle_fg: c(p.overlay2),
            faint_fg: c(p.overlay1),
            prompt: c(p.pink),
            bond: c(p.lavender),
            focus: c(p.mauve),
            tile_accents: TileAccents {
                term: c(p.mauve),
                rust: c(p.peach),
                config: c(p.yellow),
                markdown: c(p.blue),
                log: c(p.teal),
                code: c(p.sky),
                git: c(p.green),
                other: c(p.overlay2),
            },
            selection: with(p.overlay2, 0x40),
            cursor: c(p.mauve),
            find_match: with(p.yellow, 0x40),
            find_match_active: with(p.yellow, 0x99),
            bracket_match: with(p.mauve, 0x55),
            git_modified: c(p.yellow),
            git_added: c(p.green),
            git_deleted: c(p.red),
            git_conflict: c(p.peach),
            diff_added_bg: with(p.green, 0x1f),
            diff_removed_bg: with(p.red, 0x1f),
            diff_added_word: with(p.green, 0x55),
            diff_removed_word: with(p.red, 0x66),
            conflict_ours_bg: with(p.blue, 0x26),
            conflict_theirs_bg: with(p.mauve, 0x26),
            diag_error: c(p.red),
            diag_warning: c(p.yellow),
            diag_info: c(p.sky),
            diag_hint: c(p.overlay1),
            inlay_hint_fg: c(p.overlay1),
            inlay_hint_bg: with(p.surface0, 0x80),
            popover_bg: c(p.mantle),
            popover_border: c(p.surface0),
            task_running: c(p.yellow),
            task_success: c(p.green),
            task_failed: c(p.red),
            vim_label_bg: c(p.peach),
            vim_label_fg: c(p.crust),
            graph_lanes: palette8([
                p.blue, p.green, p.yellow, p.mauve, p.teal, p.red, p.peach, p.pink,
            ]),
            ansi: palette([
                grays[0], p.red, p.green, p.yellow, p.blue, p.pink, p.teal, grays[1], grays[2],
                p.red, p.green, p.yellow, p.blue, p.pink, p.teal, grays[3],
            ]),
            syntax: Syntax {
                keyword: c(p.mauve),
                string: c(p.green),
                comment: c(p.overlay1),
                function: c(p.blue),
                r#type: c(p.yellow),
                number: c(p.peach),
                constant: c(p.peach),
                variable: c(p.text),
                property: c(p.lavender),
                operator: c(p.overlay2),
                punctuation: c(p.overlay2),
                attribute: c(p.yellow),
                tag: c(p.mauve),
                parameter: c(p.maroon),
                r#macro: c(p.teal),
                italic_comments: true,
            },
        }
    }

    // one dark inspired palette
    pub fn dark() -> Self {
        let mut theme = Self::dark_base();
        theme.chrome().apply(&mut theme, |_| true);
        theme
    }

    fn dark_base() -> Self {
        Self {
            bg: rgb(0x282c34).into(),
            panel_bg: rgb(0x21252b).into(),
            border: rgb(0x181a1f).into(),
            fg: rgb(0xabb2bf).into(),
            muted_fg: rgb(0x636d83).into(),
            accent: rgb(0x61afef).into(),
            hover: rgb(0x2c313a).into(),
            tab_active: rgb(0x282c34).into(),
            tab_inactive: rgb(0x21252b).into(),
            crust: BLANK,
            mantle: BLANK,
            surface0: BLANK,
            surface1: BLANK,
            surface2: BLANK,
            subtle_fg: BLANK,
            faint_fg: BLANK,
            prompt: BLANK,
            bond: BLANK,
            focus: BLANK,
            tile_accents: TileAccents::blank(),
            selection: rgba(0x61afef40).into(),
            cursor: rgb(0x528bff).into(),
            find_match: rgba(0xe5c07b40).into(),
            find_match_active: rgba(0xe5c07b99).into(),
            bracket_match: rgba(0x61afef55).into(),
            git_modified: rgb(0xe5c07b).into(),
            git_added: rgb(0x98c379).into(),
            git_deleted: rgb(0xe06c75).into(),
            git_conflict: rgb(0xd19a66).into(),
            diff_added_bg: rgba(0x98c3791f).into(),
            diff_removed_bg: rgba(0xe06c751f).into(),
            diff_added_word: rgba(0x98c37955).into(),
            diff_removed_word: rgba(0xe06c7566).into(),
            conflict_ours_bg: rgba(0x61afef26).into(),
            conflict_theirs_bg: rgba(0xc678dd26).into(),
            diag_error: rgb(0xe06c75).into(),
            diag_warning: rgb(0xe5c07b).into(),
            diag_info: rgb(0x61afef).into(),
            diag_hint: rgb(0x7f848e).into(),
            inlay_hint_fg: rgb(0x7f848e).into(),
            inlay_hint_bg: rgba(0x7f848e22).into(),
            popover_bg: rgb(0x21252b).into(),
            popover_border: rgb(0x3e4451).into(),
            task_running: rgb(0xe5c07b).into(),
            task_success: rgb(0x98c379).into(),
            task_failed: rgb(0xe06c75).into(),
            vim_label_bg: rgb(0xd19a66).into(),
            vim_label_fg: rgb(0x21252b).into(),
            graph_lanes: palette8([
                0x61afef, 0x98c379, 0xe5c07b, 0xc678dd, 0x56b6c2, 0xe06c75, 0xd19a66, 0xabb2bf,
            ]),
            ansi: palette([
                0x3f4451, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf,
                0x4f5666, 0xff7b86, 0xa5e075, 0xf0cf65, 0x4dc4ff, 0xde73ff, 0x4cd1e0, 0xffffff,
            ]),
            syntax: Syntax {
                keyword: rgb(0xc678dd).into(),
                string: rgb(0x98c379).into(),
                comment: rgb(0x5c6370).into(),
                function: rgb(0x61afef).into(),
                r#type: rgb(0xe5c07b).into(),
                number: rgb(0xd19a66).into(),
                constant: rgb(0xd19a66).into(),
                variable: rgb(0xdcdfe4).into(),
                property: rgb(0xe06c75).into(),
                operator: rgb(0x56b6c2).into(),
                punctuation: rgb(0x9da5b4).into(),
                attribute: rgb(0xd19a66).into(),
                tag: rgb(0xe06c75).into(),
                parameter: rgb(0xe9967a).into(),
                r#macro: rgb(0x56b6c2).into(),
                italic_comments: false,
            },
        }
    }

    // one light inspired palette
    pub fn light() -> Self {
        let mut theme = Self::light_base();
        theme.chrome().apply(&mut theme, |_| true);
        theme
    }

    fn light_base() -> Self {
        Self {
            bg: rgb(0xfafafa).into(),
            panel_bg: rgb(0xeaeaeb).into(),
            border: rgb(0xdbdbdc).into(),
            fg: rgb(0x383a42).into(),
            muted_fg: rgb(0xa0a1a7).into(),
            accent: rgb(0x4078f2).into(),
            hover: rgb(0xf0f0f1).into(),
            tab_active: rgb(0xfafafa).into(),
            tab_inactive: rgb(0xeaeaeb).into(),
            crust: BLANK,
            mantle: BLANK,
            surface0: BLANK,
            surface1: BLANK,
            surface2: BLANK,
            subtle_fg: BLANK,
            faint_fg: BLANK,
            prompt: BLANK,
            bond: BLANK,
            focus: BLANK,
            tile_accents: TileAccents::blank(),
            selection: rgba(0x4078f240).into(),
            cursor: rgb(0x526fff).into(),
            find_match: rgba(0xc1840140).into(),
            find_match_active: rgba(0xc1840199).into(),
            bracket_match: rgba(0x4078f255).into(),
            git_modified: rgb(0xc18401).into(),
            git_added: rgb(0x50a14f).into(),
            git_deleted: rgb(0xe45649).into(),
            git_conflict: rgb(0xc2410c).into(),
            diff_added_bg: rgba(0x50a14f26).into(),
            diff_removed_bg: rgba(0xe4564926).into(),
            diff_added_word: rgba(0x50a14f55).into(),
            diff_removed_word: rgba(0xe4564966).into(),
            conflict_ours_bg: rgba(0x4078f230).into(),
            conflict_theirs_bg: rgba(0xa626a430).into(),
            diag_error: rgb(0xe45649).into(),
            diag_warning: rgb(0xc18401).into(),
            diag_info: rgb(0x4078f2).into(),
            diag_hint: rgb(0xa0a1a7).into(),
            inlay_hint_fg: rgb(0x8a8c93).into(),
            inlay_hint_bg: rgba(0xa0a1a722).into(),
            popover_bg: rgb(0xeaeaeb).into(),
            popover_border: rgb(0xd3d3d4).into(),
            task_running: rgb(0xc18401).into(),
            task_success: rgb(0x50a14f).into(),
            task_failed: rgb(0xe45649).into(),
            vim_label_bg: rgb(0xc18401).into(),
            vim_label_fg: rgb(0xfafafa).into(),
            graph_lanes: palette8([
                0x4078f2, 0x50a14f, 0xc18401, 0xa626a4, 0x0184bc, 0xe45649, 0x986801, 0x696c77,
            ]),
            ansi: palette([
                0x383a42, 0xe45649, 0x50a14f, 0xc18401, 0x4078f2, 0xa626a4, 0x0184bc, 0xa0a1a7,
                0x4f525e, 0xdf6c75, 0x60ac39, 0xd19a66, 0x3a82f7, 0xc25bc0, 0x2b9eb8, 0x696c77,
            ]),
            syntax: Syntax {
                keyword: rgb(0xa626a4).into(),
                string: rgb(0x50a14f).into(),
                comment: rgb(0xa0a1a7).into(),
                function: rgb(0x4078f2).into(),
                r#type: rgb(0xc18401).into(),
                number: rgb(0x986801).into(),
                constant: rgb(0x986801).into(),
                variable: rgb(0x383a42).into(),
                property: rgb(0xe45649).into(),
                operator: rgb(0x0184bc).into(),
                punctuation: rgb(0x696c77).into(),
                attribute: rgb(0x986801).into(),
                tag: rgb(0xe45649).into(),
                parameter: rgb(0xb5523b).into(),
                r#macro: rgb(0x0184bc).into(),
                italic_comments: false,
            },
        }
    }
}

// the slots of the chrome that follow the base slots when a theme does not define them
struct Chrome {
    crust: Hsla,
    mantle: Hsla,
    surface0: Hsla,
    surface1: Hsla,
    surface2: Hsla,
    subtle_fg: Hsla,
    faint_fg: Hsla,
    accent: Hsla,
    tile_accents: TileAccents,
}

// the base slots each derived slot is computed from
fn derived_from(slot: &str) -> &'static [&'static str] {
    match slot {
        "crust" | "mantle" => &["panel_bg", "bg"],
        "surface0" | "surface1" | "surface2" => &["bg", "fg"],
        "subtle_fg" | "faint_fg" => &["muted_fg", "fg"],
        "prompt" | "bond" | "focus" => &["accent"],
        "tile_accents" => &[
            "accent",
            "git_conflict",
            "git_modified",
            "git_added",
            "muted_fg",
        ],
        _ => &[],
    }
}

impl Theme {
    fn chrome(&self) -> Chrome {
        let dark = self.bg.l < 0.5;
        let black = Hsla {
            h: 0.,
            s: 0.,
            l: 0.,
            a: 1.,
        };
        let faint = mix(self.muted_fg, self.fg, 0.2);
        Chrome {
            crust: mix(self.panel_bg, black, if dark { 0.3 } else { 0.04 }),
            mantle: self.panel_bg,
            surface0: mix(self.bg, self.fg, 0.12),
            surface1: mix(self.bg, self.fg, 0.2),
            surface2: mix(self.bg, self.fg, 0.3),
            subtle_fg: mix(self.muted_fg, self.fg, 0.5),
            faint_fg: faint,
            accent: self.accent,
            tile_accents: TileAccents {
                term: self.accent,
                rust: self.git_conflict,
                config: self.git_modified,
                markdown: self.syntax.function,
                log: self.diag_info,
                code: self.syntax.string,
                git: self.git_added,
                other: faint,
            },
        }
    }
}

impl Chrome {
    // writes the slots `wanted` says yes to
    fn apply(self, theme: &mut Theme, wanted: impl Fn(&str) -> bool) {
        let set = |slot: &mut Hsla, name: &str, value: Hsla| {
            if wanted(name) {
                *slot = value;
            }
        };
        set(&mut theme.crust, "crust", self.crust);
        set(&mut theme.mantle, "mantle", self.mantle);
        set(&mut theme.surface0, "surface0", self.surface0);
        set(&mut theme.surface1, "surface1", self.surface1);
        set(&mut theme.surface2, "surface2", self.surface2);
        set(&mut theme.subtle_fg, "subtle_fg", self.subtle_fg);
        set(&mut theme.faint_fg, "faint_fg", self.faint_fg);
        set(&mut theme.prompt, "prompt", self.accent);
        set(&mut theme.bond, "bond", self.accent);
        set(&mut theme.focus, "focus", self.accent);
        if wanted("tile_accents") {
            theme.tile_accents = self.tile_accents;
        }
    }
}

impl Syntax {
    fn set_value(&mut self, key: &str, value: &toml::Value) {
        if key == "italic_comments" {
            if let Some(flag) = value.as_bool() {
                self.italic_comments = flag;
            }
            return;
        }
        let Some(color) = value.as_str().and_then(parse_color) else {
            return;
        };
        let slot = match key {
            "keyword" => &mut self.keyword,
            "string" => &mut self.string,
            "comment" => &mut self.comment,
            "function" => &mut self.function,
            "type" => &mut self.r#type,
            "number" => &mut self.number,
            "constant" => &mut self.constant,
            "variable" => &mut self.variable,
            "property" => &mut self.property,
            "operator" => &mut self.operator,
            "punctuation" => &mut self.punctuation,
            "attribute" => &mut self.attribute,
            "tag" => &mut self.tag,
            "parameter" => &mut self.parameter,
            "macro" => &mut self.r#macro,
            _ => return,
        };
        *slot = color;
    }
}

// the colors of an official Catppuccin flavor
struct Palette {
    pink: u32,
    mauve: u32,
    red: u32,
    maroon: u32,
    peach: u32,
    yellow: u32,
    green: u32,
    teal: u32,
    sky: u32,
    blue: u32,
    lavender: u32,
    text: u32,
    subtext1: u32,
    subtext0: u32,
    overlay2: u32,
    overlay1: u32,
    surface2: u32,
    surface1: u32,
    surface0: u32,
    base: u32,
    mantle: u32,
    crust: u32,
}

const LATTE: Palette = Palette {
    pink: 0xea76cb,
    mauve: 0x8839ef,
    red: 0xd20f39,
    maroon: 0xe64553,
    peach: 0xfe640b,
    yellow: 0xdf8e1d,
    green: 0x40a02b,
    teal: 0x179299,
    sky: 0x04a5e5,
    blue: 0x1e66f5,
    lavender: 0x7287fd,
    text: 0x4c4f69,
    subtext1: 0x5c5f77,
    subtext0: 0x6c6f85,
    overlay2: 0x7c7f93,
    overlay1: 0x8c8fa1,
    surface2: 0xacb0be,
    surface1: 0xbcc0cc,
    surface0: 0xccd0da,
    base: 0xeff1f5,
    mantle: 0xe6e9ef,
    crust: 0xdce0e8,
};

const FRAPPE: Palette = Palette {
    pink: 0xf4b8e4,
    mauve: 0xca9ee6,
    red: 0xe78284,
    maroon: 0xea999c,
    peach: 0xef9f76,
    yellow: 0xe5c890,
    green: 0xa6d189,
    teal: 0x81c8be,
    sky: 0x99d1db,
    blue: 0x8caaee,
    lavender: 0xbabbf1,
    text: 0xc6d0f5,
    subtext1: 0xb5bfe2,
    subtext0: 0xa5adce,
    overlay2: 0x949cbb,
    overlay1: 0x838ba7,
    surface2: 0x626880,
    surface1: 0x51576d,
    surface0: 0x414559,
    base: 0x303446,
    mantle: 0x292c3c,
    crust: 0x232634,
};

const MACCHIATO: Palette = Palette {
    pink: 0xf5bde6,
    mauve: 0xc6a0f6,
    red: 0xed8796,
    maroon: 0xee99a0,
    peach: 0xf5a97f,
    yellow: 0xeed49f,
    green: 0xa6da95,
    teal: 0x8bd5ca,
    sky: 0x91d7e3,
    blue: 0x8aadf4,
    lavender: 0xb7bdf8,
    text: 0xcad3f5,
    subtext1: 0xb8c0e0,
    subtext0: 0xa5adcb,
    overlay2: 0x939ab7,
    overlay1: 0x8087a2,
    surface2: 0x5b6078,
    surface1: 0x494d64,
    surface0: 0x363a4f,
    base: 0x24273a,
    mantle: 0x1e2030,
    crust: 0x181926,
};

const MOCHA: Palette = Palette {
    pink: 0xf5c2e7,
    mauve: 0xcba6f7,
    red: 0xf38ba8,
    maroon: 0xeba0ac,
    peach: 0xfab387,
    yellow: 0xf9e2af,
    green: 0xa6e3a1,
    teal: 0x94e2d5,
    sky: 0x89dceb,
    blue: 0x89b4fa,
    lavender: 0xb4befe,
    text: 0xcdd6f4,
    subtext1: 0xbac2de,
    subtext0: 0xa6adc8,
    overlay2: 0x9399b2,
    overlay1: 0x7f849c,
    surface2: 0x585b70,
    surface1: 0x45475a,
    surface0: 0x313244,
    base: 0x1e1e2e,
    mantle: 0x181825,
    crust: 0x11111b,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catppuccin_is_the_default() {
        assert_eq!(Config::default().theme, DEFAULT_THEME);
        let theme = Theme::by_name(DEFAULT_THEME);
        assert_eq!(theme.bg, rgb(0x1e1e2e).into());
        assert_eq!(theme.tab_inactive, rgb(0x11111b).into());
        assert_eq!(theme.syntax.keyword, rgb(0xcba6f7).into());
        // an unknown name falls back to it, the old themes stay reachable
        let unknown = Theme::by_name("no-such-theme-here");
        assert_eq!(unknown.bg, theme.bg);
        assert_eq!(Theme::by_name("dark").bg, Theme::dark().bg);
        assert_eq!(Theme::by_name("light").bg, Theme::light().bg);
        let based = Theme::from_toml("base = \"catppuccin-mocha\"");
        assert_eq!(based.fg, theme.fg);
    }

    #[test]
    fn parses_hex_colors() {
        assert_eq!(parse_color("#ff0000"), Some(rgb(0xff0000).into()));
        assert_eq!(parse_color("#ff000080"), Some(rgba(0xff000080).into()));
        assert_eq!(parse_color("ff0000"), None);
        assert_eq!(parse_color("#fff"), None);
    }

    #[test]
    fn partial_overrides_keep_the_base() {
        let theme = Theme::from_toml("bg = \"#000000\"\n[syntax]\nkeyword = \"#ffffff\"");
        assert_eq!(theme.bg, rgb(0x000000).into());
        assert_eq!(theme.syntax.keyword, rgb(0xffffff).into());
        assert_eq!(theme.fg, Theme::dark().fg);
    }

    #[test]
    fn ansi_slots_can_be_overridden() {
        let theme = Theme::from_toml("ansi_red = \"#010203\"\nansi_bright_white = \"#ffffff\"");
        assert_eq!(theme.ansi[1], rgb(0x010203).into());
        assert_eq!(theme.ansi[15], rgb(0xffffff).into());
        assert_eq!(theme.ansi[2], Theme::dark().ansi[2]);
    }

    #[test]
    fn git_slots_can_be_overridden() {
        let theme = Theme::from_toml("git_modified = \"#010203\"");
        assert_eq!(theme.git_modified, rgb(0x010203).into());
        assert_eq!(theme.git_added, Theme::dark().git_added);
    }

    #[test]
    fn git_view_slots_can_be_overridden() {
        let theme = Theme::from_toml(
            "diff_added_bg = \"#010203\"\ngraph_lane_2 = \"#ffffff\"\ngraph_lane_9 = \"#ffffff\"",
        );
        assert_eq!(theme.diff_added_bg, rgb(0x010203).into());
        assert_eq!(theme.graph_lanes[2], rgb(0xffffff).into());
        assert_eq!(theme.graph_lanes[1], Theme::dark().graph_lanes[1]);
    }

    #[test]
    fn light_base_and_bad_entries() {
        let theme = Theme::from_toml("base = \"light\"\nfg = \"nope\"\nbg = 3");
        assert_eq!(theme.bg, Theme::light().bg);
        assert_eq!(theme.fg, Theme::light().fg);
        assert_eq!(Theme::from_toml("not [valid").bg, Theme::dark().bg);
    }

    #[test]
    fn catppuccin_flavors_use_the_official_palettes() {
        let latte = Theme::by_name("catppuccin-latte");
        assert_eq!(latte.bg, rgb(0xeff1f5).into());
        assert_eq!(latte.syntax.keyword, rgb(0x8839ef).into());
        // light flavors swap the terminal grays
        assert_eq!(latte.ansi[0], rgb(0x5c5f77).into());
        assert_eq!(Theme::by_name("catppuccin-frappe").bg, rgb(0x303446).into());
        assert_eq!(
            Theme::by_name("catppuccin-macchiato").tab_inactive,
            rgb(0x181926).into()
        );
        let mocha = Theme::by_name("catppuccin-mocha");
        assert_eq!(mocha.syntax.parameter, rgb(0xeba0ac).into());
        assert!(mocha.syntax.italic_comments && !Theme::dark().syntax.italic_comments);
        for (name, _) in BUILTIN_THEMES {
            assert!(Theme::load(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn theme_files_can_set_the_new_slots_and_any_base() {
        let theme = Theme::parse(
            "base = \"catppuccin-latte\"\n[syntax]\nparameter = \"#010203\"\nitalic_comments = false",
        )
        .unwrap();
        assert_eq!(theme.bg, Theme::by_name("catppuccin-latte").bg);
        assert_eq!(theme.syntax.parameter, rgb(0x010203).into());
        assert!(!theme.syntax.italic_comments);
        assert!(Theme::parse("not [valid").is_err());
    }

    #[test]
    fn chrome_slots_follow_the_palettes_and_are_derived_elsewhere() {
        let mocha = Theme::catppuccin_mocha();
        assert_eq!(mocha.crust, rgb(0x11111b).into());
        assert_eq!(mocha.mantle, rgb(0x181825).into());
        assert_eq!(mocha.surface0, rgb(0x313244).into());
        assert_eq!(mocha.surface2, rgb(0x585b70).into());
        assert_eq!(mocha.subtle_fg, rgb(0x9399b2).into());
        assert_eq!(mocha.faint_fg, rgb(0x7f849c).into());
        assert_eq!(mocha.prompt, rgb(0xf5c2e7).into());
        assert_eq!(mocha.bond, rgb(0xb4befe).into());
        assert_eq!(mocha.focus, rgb(0xcba6f7).into());
        assert_eq!(mocha.tile_accents.rust, rgb(0xfab387).into());
        assert_eq!(mocha.syntax.r#macro, rgb(0x94e2d5).into());
        assert_eq!(mocha.syntax.comment, mocha.faint_fg);
        assert_eq!(mocha.syntax.operator, mocha.subtle_fg);
        assert_eq!(
            Theme::by_name("catppuccin-latte").crust,
            rgb(0xdce0e8).into()
        );
        // built in non Catppuccin themes derive them, crust is darker than the panels
        let dark = Theme::dark();
        assert_eq!(dark.mantle, dark.panel_bg);
        assert!(dark.crust.l < dark.mantle.l);
        assert_eq!(dark.focus, dark.accent);
        assert!(Theme::light().crust.l < Theme::light().mantle.l);
        for theme in [Theme::dark(), Theme::light()] {
            assert!(theme.surface0.a == 1. && theme.tile_accents.term.a == 1.);
        }
    }

    #[test]
    fn user_themes_derive_what_they_leave_out() {
        // a new background moves the derived surfaces, explicit slots stay
        let theme = Theme::from_toml("bg = \"#101010\"\nfg = \"#f0f0f0\"\nfocus = \"#010203\"");
        assert_ne!(theme.surface0, Theme::dark().surface0);
        assert_eq!(theme.focus, rgb(0x010203).into());
        assert_eq!(theme.prompt, Theme::dark().prompt);
        let accent = Theme::from_toml("accent = \"#ff0000\"");
        assert_eq!(accent.prompt, rgb(0xff0000).into());
        assert_eq!(accent.tile_accents.term, rgb(0xff0000).into());
        // on a Catppuccin base the palette slots survive unrelated overrides
        let based = Theme::from_toml("base = \"catppuccin-mocha\"\nborder = \"#000000\"");
        assert_eq!(based.crust, rgb(0x11111b).into());
        let slots = Theme::from_toml(
            "crust = \"#000001\"\ntile_accent_git = \"#000002\"\n[syntax]\nmacro = \"#000003\"",
        );
        assert_eq!(slots.crust, rgb(0x000001).into());
        assert_eq!(slots.tile_accents.git, rgb(0x000002).into());
        assert_eq!(slots.syntax.r#macro, rgb(0x000003).into());
    }

    #[test]
    fn mixing_and_alpha() {
        let a = rgb(0x000000).into();
        let b = rgb(0xffffff).into();
        assert_eq!(mix(a, b, 0.), a);
        assert_eq!(mix(a, b, 1.), b);
        assert_eq!(with_alpha(b, 0.5).a, 0.5);
        assert_eq!(ring_alpha(b).a, 0.2);
    }

    #[test]
    fn unknown_names_are_an_error_for_load_only() {
        assert!(Theme::load("no-such-theme-here").is_err());
        let names = Theme::names();
        assert_eq!(names[0], DEFAULT_THEME);
        assert_eq!(Theme::label("catppuccin-frappe"), "Catppuccin Frapp\u{e9}");
        assert_eq!(Theme::label("mine"), "mine");
    }
}
