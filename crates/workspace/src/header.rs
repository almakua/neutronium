use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, Hsla, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use theme::{Theme, metrics};

use crate::{ItemHandle, PtyInfo, StripTile, strip::tile_accent};

// `zsh · ~/dev/neutronium`
pub(crate) fn terminal_label(shell: &str, cwd: &Path, home: Option<&Path>) -> String {
    format!("{shell} \u{b7} {}", roots::abbreviate_home(cwd, home))
}

// `pid 48213 · 212×47`
pub(crate) fn pty_label(info: &PtyInfo) -> String {
    format!("pid {} \u{b7} {}\u{d7}{}", info.pid, info.cols, info.rows)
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
    tile: Option<&StripTile>,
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
    let symbol = tile.map(|t| t.symbol.clone()).unwrap_or_default();
    let accent = tile.map_or(theme.tile_accents.other, |t| tile_accent(theme, t.accent));
    if let Some(info) = item.pty_info(cx) {
        let cwd = item.working_dir(cx).unwrap_or_default();
        let label = terminal_label(&info.shell, &cwd, home_dir().as_deref());
        return row
            .child(badge(symbol, accent, true, theme))
            .child(div().flex_1().min_w_0().truncate().child(label))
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
    row.child(badge(symbol, accent, false, theme))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(6.))
                .children(trail),
        )
        .when(item.is_dirty(cx), |d| {
            d.child(div().text_color(theme.git_modified).child("\u{25cf}"))
        })
        .child(div().flex_1())
        .children(item.tether_label(cx).map(|label| {
            let handle = item.boxed_clone();
            div()
                .id("tether-chip")
                .flex_none()
                .whitespace_nowrap()
                .px(px(9.))
                .py(px(1.))
                .rounded_full()
                .border_1()
                .border_dashed()
                .border_color(theme::with_alpha(theme.focus, 0.4))
                .text_size(px(11.))
                .text_color(theme.focus)
                .cursor_pointer()
                .on_click(move |_, _, cx| handle.tether_focus(cx))
                .child(label)
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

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
            command: None,
        };
        assert_eq!(pty_label(&info), "pid 48213 \u{b7} 212\u{d7}47");
    }
}
