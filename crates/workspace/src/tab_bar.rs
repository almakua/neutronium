use gpui::{
    ClickEvent, Context, DragMoveEvent, ExternalPaths, InteractiveElement, IntoElement,
    MouseButton, ParentElement, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use theme::Theme;

use crate::{
    DiskState, DraggedPaths, ItemStatus,
    layout::DropZone,
    split_tree::PaneId,
    workspace::{DraggedTab, Hint, TabDragPreview, Workspace, WorkspaceEvent},
};

// owner id of the free part of a bar in `Hint::Insert`
const FILL_OWNER: u64 = u64::MAX;

impl Workspace {
    pub(crate) fn render_tab_bar(
        &self,
        pane: PaneId,
        highlight: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let state = self.layout.pane(pane);
        let count = state.map_or(0, |p| p.items.len());
        let dragging = cx.has_active_drag();
        let insert_at = match self.hint {
            Some(Hint::Insert { pane: p, ix, .. }) if p == pane && dragging => Some(ix),
            _ => None,
        };
        let tabs = state.into_iter().flat_map(|state| {
            state
                .items
                .iter()
                .enumerate()
                .map(move |(ix, item)| (state, ix, item))
        });
        let tabs: Vec<_> = tabs
            .map(|(state, ix, item)| {
                let active = ix == state.active;
                let preview = state.preview == Some(ix);
                let handle = &item.handle;
                let item_id = handle.item_id();
                let key = item_id.as_u64();
                let tab_id = key as usize;
                let dirty = handle.is_dirty(cx);
                let disk = self.disk_state_of(pane, ix, cx);
                let title = handle.title(cx);
                let tint = handle.path(cx).and_then(|p| crate::path_tint(&p, cx));
                let status = handle.status(cx).map(|status| match status {
                    ItemStatus::Running => theme.task_running,
                    ItemStatus::Success => theme.task_success,
                    ItemStatus::Failed(_) => theme.task_failed,
                });

                // close button, replaces the dirty dot while hovering
                let slot = div()
                    .relative()
                    .flex_none()
                    .size(px(16.))
                    .child(
                        div()
                            .id(("close", tab_id))
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .text_xs()
                            .text_color(theme.muted_fg)
                            .invisible()
                            .group_hover("tab", |s| s.visible())
                            .hover(|s| s.bg(theme.border).text_color(theme.fg))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.request_close_item(item_id, window, cx);
                            }))
                            .child("×"),
                    )
                    .when(dirty, |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .group_hover("tab", |s| s.invisible())
                                .child(div().size(px(7.)).rounded_full().bg(theme.fg)),
                        )
                    });

                let drag = DraggedTab { item: item_id };
                let drag_title = title.clone();
                div()
                    .id(("tab", tab_id))
                    .group("tab")
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h_full()
                    .min_w(px(110.))
                    .pl_3()
                    .pr_2()
                    .border_r_1()
                    .border_color(theme.border)
                    .text_sm()
                    .cursor_pointer()
                    .when(active, |d| d.bg(theme.tab_active).text_color(theme.fg))
                    .when(!active, |d| {
                        d.bg(theme.tab_inactive)
                            .text_color(theme.muted_fg)
                            .hover(|s| s.bg(theme.hover))
                    })
                    // insertion marker for a dragged tab
                    .when(insert_at == Some(ix), |d| {
                        d.border_l_2().border_color(theme.accent)
                    })
                    .when(insert_at == Some(count) && ix + 1 == count, |d| {
                        d.border_r_2().border_color(theme.accent)
                    })
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.click_count() >= 2 {
                            this.keep_open(item_id);
                        }
                        this.activate_tab(pane, ix, window, cx)
                    }))
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            this.request_close_item(item_id, window, cx)
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |_, _, _, cx| cx.emit(WorkspaceEvent::TabMenu(item_id))),
                    )
                    .on_drag(drag, move |_, _, _, cx| {
                        let title = drag_title.clone();
                        cx.new(|_| TabDragPreview::new(title))
                    })
                    .on_drag_move::<DraggedTab>(cx.listener(
                        move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                            this.tab_drag(pane, ix, key, event.bounds, event.event.position, cx)
                        },
                    ))
                    .on_drop(cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                        this.drop_tab_on_bar(pane, dragged, window, cx)
                    }))
                    .when(disk == DiskState::Changed, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .size(px(6.))
                                .rounded_full()
                                .bg(theme.git_modified),
                        )
                    })
                    .when_some(status, |d, color| {
                        d.child(div().flex_none().size(px(7.)).rounded_full().bg(color))
                    })
                    .child(
                        div()
                            .flex_1()
                            .whitespace_nowrap()
                            .when(preview, |d| d.italic())
                            .when_some(tint, |d, color| d.text_color(color))
                            .when(disk == DiskState::Deleted, |d| {
                                d.line_through().text_color(theme.git_deleted)
                            })
                            .child(title),
                    )
                    .child(slot)
            })
            .collect();

        // the free part of the bar: double click opens an empty editor, drops land at the end
        let fill = div()
            .id(("tab-fill", pane.0))
            .flex_1()
            .min_w(px(8.))
            .h_full()
            .when(insert_at == Some(count) && count == 0, |d| {
                d.border_l_2().border_color(theme.accent)
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    this.new_file_in(pane, window, cx);
                }
            }))
            .on_drag_move::<DraggedTab>(cx.listener(
                move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                    this.tab_drag(
                        pane,
                        count,
                        FILL_OWNER,
                        event.bounds,
                        event.event.position,
                        cx,
                    )
                },
            ))
            .on_drop(cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                this.drop_tab_on_bar(pane, dragged, window, cx)
            }));

        let accent = theme.accent;
        div()
            .id(("tab-bar", pane.0))
            .flex()
            .flex_none()
            .h(px(34.))
            .w_full()
            .bg(theme.panel_bg)
            .border_b_1()
            .border_color(if highlight {
                theme.accent.opacity(0.6)
            } else {
                theme.border
            })
            .drag_over::<DraggedPaths>(move |s, _, _, _| s.border_color(accent))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(accent))
            .on_drop(
                cx.listener(move |this, dragged: &DraggedPaths, window, cx| {
                    this.drop_paths_on_bar(pane, dragged.paths.clone(), window, cx)
                }),
            )
            .on_drop(
                cx.listener(move |this, dropped: &ExternalPaths, window, cx| {
                    this.drop_paths_on_bar(pane, dropped.paths().to_vec(), window, cx)
                }),
            )
            .child(
                div()
                    .id(("tabs", pane.0))
                    .flex()
                    .h_full()
                    .min_w_0()
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll_handle(pane))
                    .children(tabs),
            )
            .child(
                div()
                    .id(("new-tab", pane.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(34.))
                    .text_color(theme.muted_fg)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.hover).text_color(theme.fg))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.new_file_in(pane, window, cx)),
                    )
                    .child("+"),
            )
            .child(fill)
    }

    // files dropped on a bar open as tabs of that pane
    fn drop_paths_on_bar(
        &mut self,
        pane: PaneId,
        paths: Vec<std::path::PathBuf>,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.layout.set_active(pane);
        self.focus_active(window, cx);
        cx.emit(WorkspaceEvent::OpenPaths {
            paths,
            pane,
            zone: DropZone::Center,
        });
    }
}
