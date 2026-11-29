use git::{Change, Status};
use gpui::{
    App, ClickEvent, Hsla, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px, svg,
};
use theme::Theme;

pub fn change_color(theme: &Theme, change: Change) -> Hsla {
    match Status::from(change) {
        Status::Modified => theme.git_modified,
        Status::Added | Status::Untracked => theme.git_added,
        Status::Deleted => theme.git_deleted,
        Status::Conflicted => theme.git_conflict,
    }
}

pub fn change_letter(change: Change) -> &'static str {
    match change {
        Change::Added => "A",
        Change::Modified => "M",
        Change::Deleted => "D",
        Change::Renamed => "R",
        Change::Typechange => "T",
        Change::Untracked => "U",
        Change::Conflicted => "!",
    }
}

// a small square icon button
pub fn icon_button(
    id: impl Into<gpui::ElementId>,
    path: &'static str,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(22.))
        .rounded(px(4.))
        .cursor_pointer()
        .hover(|s| s.bg(theme.hover))
        .on_click(on_click)
        .child(svg().path(path).size(px(14.)).text_color(theme.muted_fg))
}

// a text button with a border
pub fn text_button(
    id: impl Into<gpui::ElementId>,
    label: &str,
    enabled: bool,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let button = div()
        .id(id)
        .px_2()
        .py_0p5()
        .rounded(px(4.))
        .border_1()
        .border_color(theme.surface0)
        .text_xs()
        .child(label.to_string());
    if enabled {
        button
            .cursor_pointer()
            .text_color(theme.fg)
            .hover(|s| s.bg(theme.hover))
            .on_click(on_click)
    } else {
        button.text_color(theme.muted_fg.opacity(0.6))
    }
}
