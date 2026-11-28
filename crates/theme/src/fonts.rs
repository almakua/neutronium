use std::{borrow::Cow, sync::OnceLock};

use gpui::{App, Font, FontFallbacks, font};

pub const SYMBOLS_FAMILY: &str = "Symbols Nerd Font Mono";

const SYMBOLS_TTF: &[u8] = include_bytes!("../assets/fonts/SymbolsNerdFontMono-Regular.ttf");

// first installed wins, Menlo ships with macOS
const PREFERRED_MONO: [&str; 4] = [
    "JetBrainsMono Nerd Font Mono",
    "Hack Nerd Font Mono",
    "FiraCode Nerd Font Mono",
    "MesloLGS Nerd Font Mono",
];
const FALLBACK_MONO: &str = "Menlo";

static DEFAULT_MONO: OnceLock<String> = OnceLock::new();

pub fn pick_default_mono(installed: &[String]) -> String {
    PREFERRED_MONO
        .iter()
        .find(|name| installed.iter().any(|f| f == *name))
        .unwrap_or(&FALLBACK_MONO)
        .to_string()
}

// registers the bundled symbols font and detects the default monospace family, once at startup
pub fn init(cx: &mut App) {
    let text_system = cx.text_system();
    if let Err(err) = text_system.add_fonts(vec![Cow::Borrowed(SYMBOLS_TTF)]) {
        eprintln!("symbols font not loaded: {err}");
    }
    let _ = DEFAULT_MONO.set(pick_default_mono(&text_system.all_font_names()));
}

// the monospace family used when the config does not name one
pub fn default_mono_family() -> String {
    DEFAULT_MONO
        .get()
        .cloned()
        .unwrap_or_else(|| FALLBACK_MONO.to_string())
}

pub fn fallbacks() -> FontFallbacks {
    FontFallbacks::from_fonts(vec![SYMBOLS_FAMILY.to_string()])
}

// a font with the nerd symbols as fallback, so icons render with any primary family
pub fn with_symbols(family: impl Into<gpui::SharedString>) -> Font {
    Font {
        fallbacks: Some(fallbacks()),
        ..font(family)
    }
}

// makes every descendant that only sets a family fall back to the symbols font
pub fn inherit_symbols<E: gpui::Styled>(mut el: E) -> E {
    el.text_style().get_or_insert_default().font_fallbacks = Some(fallbacks());
    el
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn default_family_resolution_order() {
        assert_eq!(pick_default_mono(&names(&["Arial"])), "Menlo");
        let both = names(&["Hack Nerd Font Mono", "FiraCode Nerd Font Mono"]);
        assert_eq!(pick_default_mono(&both), "Hack Nerd Font Mono");
        let all = names(&["MesloLGS Nerd Font Mono", "JetBrainsMono Nerd Font Mono"]);
        assert_eq!(pick_default_mono(&all), "JetBrainsMono Nerd Font Mono");
    }

    #[test]
    fn symbols_fallback_is_attached() {
        let f = with_symbols("Menlo");
        assert_eq!(f.family.as_ref(), "Menlo");
        assert_eq!(f.fallbacks.unwrap().fallback_list(), [SYMBOLS_FAMILY]);
        assert!(!SYMBOLS_TTF.is_empty());
    }
}
