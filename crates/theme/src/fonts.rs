use std::borrow::Cow;

use gpui::{App, Font, FontFallbacks, font};

pub const SYMBOLS_FAMILY: &str = "Symbols Nerd Font Mono";

const SYMBOLS_TTF: &[u8] = include_bytes!("../assets/fonts/SymbolsNerdFontMono-Regular.ttf");

// the bundled families: the default for every text, and the display face of wordmark and badges
pub const MONO_FAMILY: &str = "JetBrains Mono";
pub const DISPLAY_FAMILY: &str = "Space Grotesk";

const BUNDLED: [&[u8]; 6] = [
    SYMBOLS_TTF,
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Italic.ttf"),
    include_bytes!("../assets/fonts/SpaceGrotesk-Bold.ttf"),
];

// registers the bundled fonts, once at startup
pub fn init(cx: &mut App) {
    let fonts = BUNDLED.iter().map(|ttf| Cow::Borrowed(*ttf)).collect();
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        eprintln!("bundled fonts not loaded: {err}");
    }
}

// the monospace family used when the config does not name one
pub fn default_mono_family() -> String {
    MONO_FAMILY.to_string()
}

// Space Grotesk bold, for the wordmark and the symbols of badges
pub fn display_font() -> Font {
    Font {
        weight: gpui::FontWeight::BOLD,
        ..font(DISPLAY_FAMILY)
    }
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

    #[test]
    fn default_family_is_the_bundled_mono() {
        assert_eq!(default_mono_family(), "JetBrains Mono");
        assert!(BUNDLED.iter().all(|ttf| !ttf.is_empty()));
    }

    #[test]
    fn symbols_fallback_is_attached() {
        let f = with_symbols("Menlo");
        assert_eq!(f.family.as_ref(), "Menlo");
        assert_eq!(f.fallbacks.unwrap().fallback_list(), [SYMBOLS_FAMILY]);
    }
}
