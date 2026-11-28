mod config;

pub use config::{Config, LspConfig, SidebarPosition};

use std::collections::HashMap;

use gpui::{Global, Hsla, rgb, rgba};
use serde::Deserialize;

// the theme used when `theme` is unset or unknown
pub const DEFAULT_THEME: &str = "catppuccin-mocha";

#[derive(Clone)]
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

#[derive(Clone)]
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
    syntax: HashMap<String, String>,
    #[serde(flatten)]
    colors: HashMap<String, toml::Value>,
}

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
    // built in names first, then `~/.config/neutronium/themes/<name>.toml`
    pub fn by_name(name: &str) -> Self {
        match name {
            DEFAULT_THEME => return Self::catppuccin_mocha(),
            "dark" => return Self::dark(),
            "light" => return Self::light(),
            _ => {}
        }
        Config::themes_dir()
            .map(|dir| dir.join(format!("{name}.toml")))
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::from_toml(&text))
            .unwrap_or_else(Self::catppuccin_mocha)
    }

    // partial overrides on top of the base theme, bad entries are ignored
    pub fn from_toml(text: &str) -> Self {
        let file: ThemeFile = toml::from_str(text).unwrap_or_default();
        let mut theme = match file.base.as_deref() {
            Some("light") => Self::light(),
            Some(DEFAULT_THEME) => Self::catppuccin_mocha(),
            _ => Self::dark(),
        };
        for (key, value) in &file.colors {
            if let Some(color) = value.as_str().and_then(parse_color) {
                theme.set_color(key, color);
            }
        }
        for (key, value) in &file.syntax {
            if let Some(color) = parse_color(value) {
                theme.syntax.set_color(key, color);
            }
        }
        theme
    }

    fn set_color(&mut self, key: &str, color: Hsla) {
        if let Some(n) = key.strip_prefix("graph_lane_") {
            if let Some(slot) = n.parse::<usize>().ok().and_then(|n| self.graph_lanes.get_mut(n)) {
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
            _ => return,
        };
        *slot = color;
    }

    // the official Catppuccin Mocha palette mapped with its style guide, flamingo, maroon
    // and sapphire have no slot yet
    pub fn catppuccin_mocha() -> Self {
        let rosewater = 0xf5e0dc;
        let pink = 0xf5c2e7;
        let mauve = 0xcba6f7;
        let red = 0xf38ba8;
        let peach = 0xfab387;
        let yellow = 0xf9e2af;
        let green = 0xa6e3a1;
        let teal = 0x94e2d5;
        let sky = 0x89dceb;
        let blue = 0x89b4fa;
        let lavender = 0xb4befe;
        let text = 0xcdd6f4;
        let subtext1 = 0xbac2de;
        let subtext0 = 0xa6adc8;
        let overlay2 = 0x9399b2;
        let overlay1 = 0x7f849c;
        let surface2 = 0x585b70;
        let surface1 = 0x45475a;
        let surface0 = 0x313244;
        let base = 0x1e1e2e;
        let mantle = 0x181825;
        let crust = 0x11111b;
        // a color with an alpha byte
        let with = |c: u32, a: u32| -> Hsla { rgba(c << 8 | a).into() };
        Self {
            bg: rgb(base).into(),
            panel_bg: rgb(mantle).into(),
            border: rgb(surface0).into(),
            fg: rgb(text).into(),
            muted_fg: rgb(overlay1).into(),
            accent: rgb(mauve).into(),
            hover: rgb(surface0).into(),
            tab_active: rgb(base).into(),
            tab_inactive: rgb(crust).into(),
            selection: with(overlay2, 0x40),
            cursor: rgb(rosewater).into(),
            find_match: with(yellow, 0x40),
            find_match_active: with(yellow, 0x99),
            bracket_match: with(mauve, 0x55),
            git_modified: rgb(yellow).into(),
            git_added: rgb(green).into(),
            git_deleted: rgb(red).into(),
            git_conflict: rgb(peach).into(),
            diff_added_bg: with(green, 0x1f),
            diff_removed_bg: with(red, 0x1f),
            diff_added_word: with(green, 0x55),
            diff_removed_word: with(red, 0x66),
            conflict_ours_bg: with(blue, 0x26),
            conflict_theirs_bg: with(mauve, 0x26),
            diag_error: rgb(red).into(),
            diag_warning: rgb(yellow).into(),
            diag_info: rgb(sky).into(),
            diag_hint: rgb(overlay1).into(),
            inlay_hint_fg: rgb(overlay1).into(),
            inlay_hint_bg: with(surface0, 0x80),
            popover_bg: rgb(mantle).into(),
            popover_border: rgb(surface1).into(),
            graph_lanes: palette8([blue, green, yellow, mauve, teal, red, peach, pink]),
            ansi: palette([
                surface1, red, green, yellow, blue, pink, teal, subtext1, surface2, red, green,
                yellow, blue, pink, teal, subtext0,
            ]),
            syntax: Syntax {
                keyword: rgb(mauve).into(),
                string: rgb(green).into(),
                comment: rgb(overlay2).into(),
                function: rgb(blue).into(),
                r#type: rgb(yellow).into(),
                number: rgb(peach).into(),
                constant: rgb(peach).into(),
                variable: rgb(text).into(),
                property: rgb(lavender).into(),
                operator: rgb(sky).into(),
                punctuation: rgb(overlay2).into(),
                attribute: rgb(yellow).into(),
                tag: rgb(mauve).into(),
            },
        }
    }

    // one dark inspired palette
    pub fn dark() -> Self {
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
            },
        }
    }

    // one light inspired palette
    pub fn light() -> Self {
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
            },
        }
    }
}

impl Syntax {
    fn set_color(&mut self, key: &str, color: Hsla) {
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
            _ => return,
        };
        *slot = color;
    }
}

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
        let theme =
            Theme::from_toml("diff_added_bg = \"#010203\"\ngraph_lane_2 = \"#ffffff\"\ngraph_lane_9 = \"#ffffff\"");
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
}
