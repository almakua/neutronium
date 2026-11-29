use std::path::{Path, PathBuf};

use gpui::{AnyElement, App, Hsla, IntoElement, ParentElement, Styled, div, prelude::*, px};
use theme::{Theme, metrics};

use crate::{ItemHandle, PtyInfo};

// first letter uppercase plus the second one, until tiles bring their own symbols
pub(crate) fn badge_symbol(name: &str) -> String {
    let mut letters = name.chars().filter(|c| c.is_alphanumeric());
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    let second = letters.next().map(|c| c.to_lowercase().to_string());
    format!(
        "{}{}",
        first.unwrap_or_default(),
        second.unwrap_or_default()
    )
}

// `zsh · ~/dev/neutronium`
pub(crate) fn terminal_label(shell: &str, cwd: &Path, home: Option<&Path>) -> String {
    format!("{shell} \u{b7} {}", roots::abbreviate_home(cwd, home))
}

// `pid 48213 · 212×47`
pub(crate) fn pty_label(info: &PtyInfo) -> String {
    format!("pid {} \u{b7} {}\u{d7}{}", info.pid, info.cols, info.rows)
}

// the tile accent of a file by its extension
pub(crate) fn file_accent(theme: &Theme, path: Option<&Path>) -> Hsla {
    let accents = &theme.tile_accents;
    match path.and_then(|p| p.extension()).and_then(|e| e.to_str()) {
        Some("rs") => accents.rust,
        Some("toml" | "yaml" | "yml" | "json" | "ini" | "conf") => accents.config,
        Some("md" | "markdown") => accents.markdown,
        Some("log") => accents.log,
        Some(_) => accents.code,
        None => accents.other,
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn badge(symbol: String, accent: Hsla, filled: bool, theme: &Theme) -> impl IntoElement {
    div()
        .flex_none()
        .size(px(22.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.))
        .font(theme::fonts::display_font())
        .when(filled, |d| d.bg(accent).text_color(theme.crust))
        .when(!filled, |d| {
            d.border_1()
                .border_color(accent)
                .bg(theme::with_alpha(accent, 0.13))
                .text_color(accent)
        })
        .child(symbol)
}

// the 30px row above the content of a pane
pub(crate) fn pane_header(
    item: Option<&dyn ItemHandle>,
    roots: &[PathBuf],
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    let row = div()
        .flex_none()
        .h(px(metrics::PANE_HEADER_H))
        .w_full()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(12.))
        .bg(theme.crust)
        .border_b_1()
        .border_color(theme.surface0)
        .text_size(px(12.))
        .text_color(theme.fg)
        .overflow_hidden();
    let Some(item) = item else {
        return row.into_any_element();
    };
    let title = item.title(cx).to_string();
    if let Some(info) = item.pty_info(cx) {
        let cwd = item.working_dir(cx).unwrap_or_default();
        let label = terminal_label(&info.shell, &cwd, home_dir().as_deref());
        return row
            .child(badge(
                badge_symbol(&info.shell),
                theme.tile_accents.term,
                true,
                theme,
            ))
            .child(div().min_w_0().whitespace_nowrap().child(label))
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(theme.subtle_fg)
                    .child(pty_label(&info)),
            )
            .into_any_element();
    }
    let path = item.path(cx);
    let accent = file_accent(theme, path.as_deref());
    let crumbs = match &path {
        Some(path) => roots::breadcrumb(path, roots),
        None => vec![title.clone()],
    };
    let last = crumbs.len().saturating_sub(1);
    let trail = crumbs.into_iter().enumerate().flat_map(|(ix, part)| {
        let separator = (ix > 0).then(|| {
            div()
                .text_color(theme.surface2)
                .child("\u{203a}")
                .into_any_element()
        });
        let part = div()
            .whitespace_nowrap()
            .when(ix == last, |d| d.text_color(theme.fg))
            .when(ix != last, |d| d.text_color(theme.subtle_fg))
            .child(part)
            .into_any_element();
        separator.into_iter().chain(Some(part))
    });
    row.child(badge(badge_symbol(&title), accent, false, theme))
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .children(trail),
        )
        .when(item.is_dirty(cx), |d| {
            d.child(div().text_color(theme.git_modified).child("\u{25cf}"))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_are_two_letters() {
        assert_eq!(badge_symbol("zsh"), "Zs");
        assert_eq!(badge_symbol("osc.rs"), "Os");
        assert_eq!(badge_symbol("ROADMAP.md"), "Ro");
        assert_eq!(badge_symbol(".gitignore"), "Gi");
        assert_eq!(badge_symbol("x"), "X");
        assert_eq!(badge_symbol(""), "");
    }

    #[test]
    fn labels() {
        let home = Path::new("/Users/me");
        assert_eq!(
            terminal_label("zsh", Path::new("/Users/me/dev/n"), Some(home)),
            "zsh \u{b7} ~/dev/n"
        );
        let info = PtyInfo {
            shell: "zsh".into(),
            pid: 48213,
            cols: 212,
            rows: 47,
        };
        assert_eq!(pty_label(&info), "pid 48213 \u{b7} 212\u{d7}47");
    }
}
