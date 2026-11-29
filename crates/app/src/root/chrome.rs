use gpui::{
    Context, Hsla, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, WindowControlArea, div, prelude::*, px,
};
use theme::{Theme, metrics};
use workspace::TileState;

use super::{Root, filler};
use crate::{
    CommandPalette,
    logo::logo,
    status::{self, Focus},
};

// text between the primary and the muted colors, subtext0 in Catppuccin
fn secondary(theme: &Theme) -> Hsla {
    theme::mix(theme.subtle_fg, theme.fg, 0.35)
}

// a key cap chip
pub(super) fn key_cap(text: &str, theme: &Theme) -> impl IntoElement + use<> {
    div()
        .flex_none()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(theme.surface0)
        .text_color(theme.fg)
        .text_size(px(11.))
        .child(text.to_string())
}

impl Root {
    pub(super) fn titlebar(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement + use<> {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let path = roots::title_path(&self.roots, self.workspace_file.as_deref(), home.as_deref())
            .unwrap_or_else(|| self.title(cx));
        let git = self.active_git(cx);
        let branch = git
            .as_ref()
            .and_then(|git| git.read(cx).head.branch.clone());
        let (modified, added) = git
            .as_ref()
            .map(|git| git.read(cx).sections.counts())
            .map_or((None, None), |(m, a)| status::change_marks(m, a));
        let version = env!("CARGO_PKG_VERSION");
        let muted = theme.subtle_fg;
        let left = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(logo(24., theme))
            .child(
                div()
                    .font(theme::fonts::display_font())
                    .text_size(px(15.))
                    .text_color(theme.fg)
                    .child("neutronium"),
            )
            .child(
                div()
                    .px(px(8.))
                    .py(px(1.))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.surface0)
                    .text_size(px(11.))
                    .text_color(muted)
                    .child(version),
            );
        // inset so a long path never runs under the wordmark or the palette button
        let centre = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(340.))
            .right(px(280.))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .text_size(px(12.))
            .text_color(secondary(theme))
            .child(div().min_w_0().truncate().child(path))
            .when_some(branch, |d, branch| {
                d.child(div().text_color(theme.surface2).child("/"))
                    .child(div().flex_none().text_color(theme.git_added).child(branch))
            })
            .children(modified.map(|m| div().text_color(theme.git_modified).child(m)))
            .children(added.map(|a| div().text_color(theme.git_added).child(a)));
        let palette =
            div()
                .id("palette-button")
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(8.))
                .bg(theme.mantle)
                .border_1()
                .border_color(theme.surface0)
                .text_size(px(12.))
                .text_color(secondary(theme))
                .cursor_pointer()
                .hover(|s| s.border_color(theme.surface2))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.command_palette(&CommandPalette, window, cx)
                }))
                .child("Command palette")
                .child(key_cap("cmd shift p", theme));
        div()
            .relative()
            .flex_none()
            .h(px(metrics::TITLEBAR_H))
            .w_full()
            .flex()
            .items_center()
            .pl(px(78.))
            .pr(px(16.))
            .bg(theme.crust)
            .window_control_area(WindowControlArea::Drag)
            .child(left)
            // the fillers are the empty area, so the title and branch ignore double clicks
            .child(filler("titlebar-left"))
            .child(filler("titlebar-right"))
            .child(palette)
            .child(centre)
    }

    pub(super) fn statusbar(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workspace = self.workspace.read(cx);
        let item = workspace.active_item();
        let pty = item.and_then(|i| i.pty_info(cx));
        let is_editor = item.is_some_and(|i| i.cursor_position(cx).is_some());
        let focus = match item {
            _ if pty.is_some() => Focus::Terminal,
            _ if is_editor => Focus::Editor,
            _ => Focus::Other,
        };
        let vim = item.and_then(|i| i.mode_text(cx));
        let tile = workspace
            .strip(cx)
            .into_iter()
            .find(|t| t.state == TileState::Active);
        let kind = tile.as_ref().map(|t| t.kind.clone()).unwrap_or_default();
        let (mode, block_bg) = match focus {
            Focus::Terminal => (
                status::mode_block(focus, None, &kind),
                theme.tile_accents.term,
            ),
            Focus::Editor => (
                status::mode_block(focus, vim.as_deref(), &kind),
                theme.vim_label_bg,
            ),
            Focus::Other => (
                status::mode_block(focus, None, &kind),
                tile.as_ref().map_or(theme.tile_accents.other, |t| {
                    workspace::tile_accent(theme, t.accent)
                }),
            ),
        };
        let right = match (&pty, item.and_then(|i| i.cursor_position(cx))) {
            (Some(info), _) => Some(status::pty_label(info.pid, info.cols, info.rows)),
            (None, Some((line, col))) => Some(status::position_label(line, col)),
            _ => None,
        };
        let language = item.and_then(|i| i.language_name(cx));
        let files = self
            .status_git(cx)
            .map(|git| git.read(cx).sections.counts().0)
            .filter(|n| *n > 0);
        div()
            .flex_none()
            .h(px(metrics::STATUSBAR_H))
            .w_full()
            .flex()
            .items_center()
            .gap(px(14.))
            .bg(theme.crust)
            .text_size(px(11.5))
            .text_color(secondary(theme))
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    .px(px(14.))
                    .bg(block_bg)
                    .text_color(theme.crust)
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(mode),
            )
            .children(self.git_status_items(theme, cx))
            .children(self.lsp_status_items(theme, cx))
            .children(files.map(|n| {
                div()
                    .text_color(theme.git_modified)
                    .child(status::files_label(n))
            }))
            .child(div().flex_1())
            .children(right)
            .children(language)
            .child("utf-8")
            .child(
                div()
                    .pr(px(16.))
                    .child(status::bonded_label(workspace.bonded_count())),
            )
    }
}
