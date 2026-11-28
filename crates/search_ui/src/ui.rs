use gpui::{
    App, ClickEvent, InteractiveElement, IntoElement, ParentElement, ScrollStrategy,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, div, point, prelude::*,
    px, svg,
};
use theme::Theme;

// scrolls a uniform list just enough to show row `ix`
pub(crate) fn reveal_row(scroll: &UniformListScrollHandle, ix: usize, row_height: f32) {
    let state = scroll.0.borrow();
    let Some(size) = state.last_item_size else {
        drop(state);
        scroll.scroll_to_item(ix, ScrollStrategy::Center);
        return;
    };
    let view: f32 = size.item.height.into();
    let offset = state.base_handle.offset();
    let current: f32 = (-offset.y).into();
    let top = ix as f32 * row_height;
    let bottom = top + row_height;
    let target = if top < current {
        top
    } else if bottom > current + view {
        bottom - view
    } else {
        return;
    };
    state.base_handle.set_offset(point(offset.x, px(-target)));
}

// a small square button holding an icon, lit when `on`
pub(crate) fn toggle_button(
    id: impl Into<gpui::ElementId>,
    icon: &'static str,
    on: bool,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(px(4.))
        .cursor_pointer()
        .border_1()
        .border_color(if on {
            theme.accent
        } else {
            gpui::transparent_black()
        })
        .when(on, |d| d.bg(theme.accent.opacity(0.15)))
        .hover(|s| s.bg(theme.hover))
        .on_click(on_click)
        .child(svg().path(icon).size(px(15.)).text_color(if on {
            theme.accent
        } else {
            theme.muted_fg
        }))
}
