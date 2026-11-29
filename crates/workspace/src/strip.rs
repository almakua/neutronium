use gpui::{
    AbsoluteLength, AnyElement, BoxShadow, ClickEvent, Context, Div, DragMoveEvent, Entity,
    ExternalPaths, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Window, div, point, prelude::*, px,
};
use theme::{Theme, metrics};

use crate::{
    DiskState, DraggedPaths, ItemStatus, StripTile, TileState,
    tiles::{self, Accent},
    workspace::{DraggedTab, Hint, TabDragPreview, Workspace, WorkspaceEvent},
};

// owner id of the free part of the strip in `Hint::Insert`
const FILL_OWNER: u64 = u64::MAX;

pub fn tile_accent(theme: &Theme, accent: Accent) -> Hsla {
    let accents = &theme.tile_accents;
    match accent {
        Accent::Term => accents.term,
        Accent::Rust => accents.rust,
        Accent::Config => accents.config,
        Accent::Markdown => accents.markdown,
        Accent::Log => accents.log,
        Accent::Code => accents.code,
        Accent::Git => accents.git,
        Accent::Other => accents.other,
    }
}

fn border_width(mut d: Div, width: f32) -> Div {
    let width = Some(AbsoluteLength::Pixels(px(width)));
    let widths = &mut d.style().border_widths;
    widths.top = width;
    widths.bottom = width;
    widths.left = width;
    widths.right = width;
    d
}

// the one strip of a window, above the panes: the bonded group, then the reserve
pub struct TileStrip {
    workspace: Entity<Workspace>,
    _observe: Subscription,
}

impl TileStrip {
    pub fn new(workspace: Entity<Workspace>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self {
            workspace,
            _observe: observe,
        }
    }

    fn with_workspace(
        &self,
        window: &mut Window,
        cx: &mut gpui::App,
        run: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>),
    ) {
        self.workspace.update(cx, |ws, cx| run(ws, window, cx));
    }

    fn tile(
        &self,
        tile: &StripTile,
        reserve_ix: Option<usize>,
        insert_at: Option<usize>,
        reserve_len: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = tile_accent(theme, tile.accent);
        let key = tile.item.as_u64();
        let id = key as usize;
        let item = tile.item;
        let active = tile.state == TileState::Active;
        let text = if active { theme.crust } else { accent };

        let dot = if tile.running {
            Some(None)
        } else if tile.disk == DiskState::Changed {
            Some(Some(theme.git_modified))
        } else if let Some(status) = tile.status {
            Some(Some(match status {
                ItemStatus::Running => theme.task_running,
                ItemStatus::Success => theme.task_success,
                ItemStatus::Failed(_) => theme.task_failed,
            }))
        } else if tile.dirty {
            Some(None)
        } else {
            None
        };
        let label = if tile.running { "run" } else { &tile.kind };
        let kind = div()
            .flex()
            .group_hover("tile", |s| s.invisible())
            .child(label.to_string())
            .children(dot.map(|color| {
                div()
                    .when_some(color, |d, c| d.text_color(c))
                    .child(" \u{25cf}")
            }));
        // the close button takes the place of the kind label while hovering
        let close = div()
            .id(("close", id))
            .absolute()
            .top(px(3.))
            .right(px(4.))
            .size(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .invisible()
            .group_hover("tile", |s| s.visible())
            .hover(|s| s.bg(theme.crust.opacity(0.35)))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.with_workspace(window, cx, |ws, window, cx| {
                    ws.request_close_item(item, window, cx)
                });
            }))
            .child("\u{d7}");

        let name_color = match (tile.disk, tile.tint) {
            (DiskState::Deleted, _) => Some(theme.git_deleted),
            (_, Some(tint)) if !active => Some(tint),
            _ => None,
        };
        let name = div()
            .truncate()
            .when(tile.preview, |d| d.italic())
            .when(tile.disk == DiskState::Deleted, |d| d.line_through())
            .when_some(name_color, |d, c| d.text_color(c))
            .child(tile.name.clone());

        let ring = vec![
            BoxShadow {
                color: theme::ring_alpha(theme.focus),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(3.),
            },
            BoxShadow {
                color: theme::halo_alpha(theme.focus),
                offset: point(px(0.), px(0.)),
                blur_radius: px(20.),
                spread_radius: px(0.),
            },
        ];
        let body = border_width(div(), 1.5)
            .id(("tile", id))
            .group("tile")
            .relative()
            .flex_none()
            .w(px(metrics::TILE_W))
            .h(px(metrics::TILE_H))
            .px(px(7.))
            .py(px(5.))
            .flex()
            .flex_col()
            .justify_between()
            .rounded(px(metrics::TILE_RADIUS))
            .text_size(px(11.))
            .line_height(px(13.))
            .text_color(text)
            .cursor_pointer()
            .border_color(match tile.state {
                TileState::Reserve => theme::with_alpha(accent, 0.6),
                _ => accent,
            })
            .bg(if active {
                accent
            } else {
                theme::with_alpha(accent, 0.12)
            })
            .when(active, |d| d.shadow(ring))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(tile.number.to_string())
                    .child(kind),
            )
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(20.))
                    .font(theme::fonts::display_font())
                    .child(tile.symbol.clone()),
            )
            .child(name)
            .child(close);

        let click_tile = tile.clone();
        let drag_name: gpui::SharedString = tile.name.clone().into();
        let body = body
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let tile = click_tile.clone();
                let cmd = event.modifiers().platform;
                let double = event.click_count() >= 2;
                this.with_workspace(window, cx, |ws, window, cx| {
                    if double {
                        ws.keep_open(tile.item);
                    }
                    ws.click_tile(&tile, cmd, window, cx)
                });
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    this.with_workspace(window, cx, |ws, window, cx| {
                        ws.request_close_item(item, window, cx)
                    })
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    this.workspace
                        .update(cx, |_, cx| cx.emit(WorkspaceEvent::TabMenu(item)))
                }),
            )
            .on_drag(DraggedTab { item }, move |_, _, _, cx| {
                let name = drag_name.clone();
                cx.new(|_| TabDragPreview::new(name))
            });
        let body = match reserve_ix {
            Some(rix) => body
                .on_drag_move::<DraggedTab>(cx.listener(
                    move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                        this.workspace.update(cx, |ws, cx| {
                            ws.reserve_drag(rix, key, event.bounds, event.event.position, cx)
                        })
                    },
                ))
                .on_drop(cx.listener(move |this, dragged: &DraggedTab, _, cx| {
                    this.workspace
                        .update(cx, |ws, cx| ws.drop_tab_on_strip(dragged, cx))
                })),
            None => body,
        };

        // marker where a dragged tile would land in the reserve
        let marker = |left: bool| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(2.))
                .bg(theme.focus)
                .when(left, |d| d.left(px(-8.)))
                .when(!left, |d| d.right(px(-8.)))
        };
        div()
            .relative()
            .flex_none()
            .child(body)
            .when(reserve_ix.is_some() && insert_at == reserve_ix, |d| {
                d.child(marker(true))
            })
            .when(
                reserve_ix.is_some_and(|r| r + 1 == reserve_len) && insert_at == Some(reserve_len),
                |d| d.child(marker(false)),
            )
            .into_any_element()
    }
}

// two lavender lines, the double bond between two bonded tiles
fn bond(theme: &Theme) -> impl IntoElement {
    div()
        .flex_none()
        .w(px(16.))
        .h(px(8.))
        .flex()
        .flex_col()
        .justify_between()
        .child(div().h(px(2.)).bg(theme.bond))
        .child(div().h(px(2.)).bg(theme.bond))
}

impl Render for TileStrip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let ws = self.workspace.read(cx);
        let tiles = ws.strip(cx);
        let insert_at = match ws.hint {
            Some(Hint::Insert { ix, .. }) if cx.has_active_drag() => Some(ix),
            _ => None,
        };
        let bonded = tiles
            .iter()
            .filter(|t| t.state != TileState::Reserve)
            .count();
        let reserve_len = tiles.len() - bonded;
        let counts = tiles::counter_parts(bonded, reserve_len);
        let focused = tiles
            .iter()
            .find(|t| t.state == TileState::Active)
            .map(|t| {
                let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
                if t.location.as_os_str().is_empty() {
                    t.name.clone()
                } else {
                    roots::abbreviate_home(&t.location, home.as_deref())
                }
            });

        let mut group = Vec::new();
        let mut reserve = Vec::new();
        for tile in &tiles {
            if tile.state == TileState::Reserve {
                let rix = reserve.len();
                reserve.push(self.tile(tile, Some(rix), insert_at, reserve_len, &theme, cx));
            } else {
                if !group.is_empty() {
                    group.push(bond(&theme).into_any_element());
                }
                group.push(self.tile(tile, None, insert_at, reserve_len, &theme, cx));
            }
        }
        let group = (!group.is_empty()).then(|| {
            border_width(div(), 1.)
                .flex_none()
                .flex()
                .items_center()
                .p(px(5.))
                .border_dashed()
                .border_color(theme.surface2)
                .rounded(px(12.))
                .bg(theme.crust)
                .children(group)
        });

        let new_tile = border_width(div(), 1.5)
            .id("new-tile")
            .flex_none()
            .size(px(metrics::TILE_H))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .border_dashed()
            .border_color(theme.surface2)
            .rounded(px(metrics::TILE_RADIUS))
            .text_size(px(11.))
            .text_color(theme.subtle_fg)
            .cursor_pointer()
            .hover(|s| s.border_color(theme.subtle_fg))
            .on_click(cx.listener(|this, _, window, cx| {
                this.with_workspace(window, cx, |ws, window, cx| ws.new_file(window, cx))
            }))
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(20.))
                    .font(theme::fonts::display_font())
                    .child("+"),
            )
            .child("cmd t");

        // the free part: double click opens an empty editor, drops land at the end
        let fill = div()
            .id("strip-fill")
            .flex_1()
            .min_w(px(8.))
            .h_full()
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    this.with_workspace(window, cx, |ws, window, cx| ws.new_file(window, cx));
                }
            }))
            .on_drag_move::<DraggedTab>(cx.listener(
                move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                    this.workspace.update(cx, |ws, cx| {
                        ws.reserve_drag(
                            reserve_len,
                            FILL_OWNER,
                            event.bounds,
                            event.event.position,
                            cx,
                        )
                    })
                },
            ))
            .on_drop(cx.listener(|this, dragged: &DraggedTab, _, cx| {
                this.workspace
                    .update(cx, |ws, cx| ws.drop_tab_on_strip(dragged, cx))
            }));

        let counter = div()
            .flex_none()
            .max_w(px(320.))
            .ml(px(16.))
            .flex()
            .flex_col()
            .items_end()
            .text_size(px(11.5))
            .line_height(px(18.))
            .child(
                div()
                    .flex()
                    .text_color(theme::mix(theme.subtle_fg, theme.fg, 0.35))
                    .child(div().text_color(theme.bond).child(counts.0))
                    .child(counts.1),
            )
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_color(theme.subtle_fg)
                    .children(focused),
            );

        let focus = theme.focus;
        div()
            .id("tile-strip")
            .flex_none()
            .w_full()
            .h(px(metrics::TABSTRIP_H))
            .px(px(16.))
            .flex()
            .items_center()
            .bg(theme.mantle)
            .border_t_1()
            .border_b_1()
            .border_color(theme.surface0)
            .text_color(theme.fg)
            .drag_over::<DraggedPaths>(move |s, _, _, _| s.border_color(focus))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(focus))
            .on_drop(cx.listener(|this, dragged: &DraggedPaths, _, cx| {
                let paths = dragged.paths.clone();
                this.workspace
                    .update(cx, |_, cx| cx.emit(WorkspaceEvent::OpenReserve(paths)))
            }))
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                let paths = dropped.paths().to_vec();
                this.workspace
                    .update(cx, |_, cx| cx.emit(WorkspaceEvent::OpenReserve(paths)))
            }))
            .child(
                div()
                    .id("tiles")
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .h_full()
                    .min_w_0()
                    .overflow_x_scroll()
                    .children(group)
                    .children(reserve),
            )
            .child(div().flex_none().ml(px(14.)).child(new_tile))
            .child(fill)
            .child(counter)
    }
}
