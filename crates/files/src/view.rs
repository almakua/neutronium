use std::path::PathBuf;

use git::Status;
use gpui::{
    AnyElement, App, ClickEvent, Context, Corner, DragMoveEvent, ExternalPaths, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, anchored, deferred, div, prelude::*,
    px, rgb, svg, uniform_list,
};
use theme::Theme;
use workspace::{DraggedPaths, Open};

use crate::{
    icons::{Icon, file_icon, folder_icon},
    panel::{
        Activate, CancelEdit, CollapseOrParent, ConfirmEdit, DeleteSelected, EditKind,
        ExpandOrChild, FilesEvent, FilesPanel, INDENT, LeavePanel, NEW_ROW, NewFileInSelected, PAD,
        ROW_HEIGHT, RenameSelected, SelectNext, SelectPrev,
    },
    tree::{Kind, Row},
};

// what the context menu can do
#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuAction {
    NewFile,
    NewFolder,
    Rename,
    Delete,
    Duplicate,
    CopyPath,
    CopyRelativePath,
    Reveal,
    OpenTerminal,
    OpenSplit,
    History,
    RemoveFolder,
    ToggleIgnored,
}

// a workspace root being dragged to a new place
#[derive(Clone)]
pub struct DraggedRoot {
    path: PathBuf,
}

// the preview shown under the pointer while dragging a row
pub struct DragPreview {
    label: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        div()
            .px_2()
            .py_1()
            .rounded(px(4.))
            .bg(theme.mantle)
            .border_1()
            .border_color(theme.accent)
            .text_sm()
            .text_color(theme.fg)
            .child(self.label.clone())
    }
}

fn status_color(theme: &Theme, status: Status) -> Hsla {
    match status {
        Status::Modified => theme.git_modified,
        Status::Added | Status::Untracked => theme.git_added,
        Status::Deleted => theme.git_deleted,
        Status::Conflicted => theme.git_conflict,
    }
}

fn status_letter(status: Status) -> &'static str {
    match status {
        Status::Modified => "M",
        Status::Added => "A",
        Status::Untracked => "U",
        Status::Deleted => "D",
        Status::Conflicted => "!",
    }
}

fn icon_svg(icon: Icon, dim: bool) -> impl IntoElement {
    let color: Hsla = rgb(icon.color).into();
    svg()
        .path(icon.path)
        .size(px(16.))
        .flex_none()
        .text_color(if dim { color.opacity(0.5) } else { color })
}

fn header_button(
    id: &'static str,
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
        .text_color(theme.muted_fg)
        .hover(|s| s.bg(theme.hover).text_color(theme.fg))
        .on_click(on_click)
        .child(svg().path(path).size(px(14.)).text_color(theme.muted_fg))
}

impl FilesPanel {
    fn render_row(&mut self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let row: Row = self.rows[ix].clone();
        let is_new = row.path.file_name().is_some_and(|n| n == NEW_ROW);
        let editing_here = match &self.edit {
            Some(edit) => match &edit.kind {
                EditKind::Rename(path) => *path == row.path,
                EditKind::New { .. } => is_new,
            },
            None => false,
        };
        let selected = self.selected.as_ref() == Some(&row.path);
        let focused = self.has_focus;
        let status = self.status.get(&row.path).copied();
        let is_dir = row.kind == Kind::Dir;
        let drop_here = cx.has_active_drag() && self.drop_target.as_ref() == Some(&row.path);

        let tint = workspace::path_tint(&row.path, cx);
        let name_color = match status {
            _ if tint.is_some() => tint.unwrap_or(theme.fg),
            Some(status) => status_color(theme, status),
            None if row.ignored => theme.muted_fg.opacity(0.7),
            None => theme.fg,
        };
        let branch = row
            .is_root
            .then(|| self.roots.iter().find(|r| r.tree.root() == row.path))
            .flatten()
            .and_then(|r| r.branch.clone());
        let icon = if is_dir {
            folder_icon(row.expanded)
        } else {
            file_icon(&row.name)
        };

        let mut guides = Vec::new();
        for level in 0..row.depth {
            guides.push(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(PAD + INDENT * level as f32 + 8.))
                    .w(px(1.))
                    .bg(theme.surface0),
            );
        }

        let chevron = if is_dir {
            div().flex_none().size(px(14.)).child(
                svg()
                    .path(if row.expanded {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    })
                    .size(px(14.))
                    .text_color(theme.muted_fg),
            )
        } else {
            div().flex_none().size(px(14.))
        };

        let label = if editing_here {
            let input = self.edit.as_ref().map(|e| e.input.clone());
            // room left of the input: panel width minus indent, chevron, icon and gaps
            let room = self.width - px(PAD * 2. + INDENT * row.depth as f32 + 14. + 16. + 8.);
            if let Some(input) = &input {
                input.update(cx, |input, _| input.set_width(room.max(px(60.))));
            }
            div()
                .key_context("FilesEdit")
                .flex_1()
                .min_w_0()
                .children(input)
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(name_color)
                .when(row.is_root, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                .child(row.name.clone())
                .into_any_element()
        };
        let pill = branch.map(|branch| {
            div()
                .flex_none()
                .max_w(px(90.))
                .truncate()
                .px_1()
                .rounded_full()
                .bg(theme.hover)
                .text_xs()
                .text_color(theme.muted_fg)
                .child(branch)
        });

        let badge = status.filter(|_| !editing_here).map(|status| {
            let color = status_color(theme, status);
            if is_dir {
                div()
                    .flex_none()
                    .size(px(6.))
                    .rounded_full()
                    .bg(color)
                    .into_any_element()
            } else {
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(color)
                    .child(status_letter(status))
                    .into_any_element()
            }
        });

        let path = row.path.clone();
        let kind = row.kind;
        let drag_name: SharedString = row.name.clone().into();
        let mut el = div()
            .id(("file-row", ix))
            .relative()
            .w_full()
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .gap(px(4.))
            .pl(px(PAD + INDENT * row.depth as f32))
            .pr_2()
            .text_sm()
            .when(selected && focused, |d| d.bg(theme.accent.opacity(0.25)))
            .when(selected && !focused, |d| d.bg(theme.hover))
            .when(drop_here, |d| d.bg(theme.accent.opacity(0.3)))
            .when(!selected && !drop_here, |d| d.hover(|s| s.bg(theme.hover)))
            .children(guides)
            .child(chevron)
            .child(icon_svg(icon, row.ignored))
            .child(label)
            .children(pill)
            .children(badge);
        if !is_new {
            let click_path = path.clone();
            let middle_path = path.clone();
            let menu_path = path.clone();
            let drag_path = path.clone();
            el = el
                .cursor_pointer()
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.row_clicked(&click_path, kind, event.click_count(), window, cx)
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |_, _, _, cx| {
                        if kind == Kind::File {
                            cx.emit(FilesEvent::Open {
                                path: middle_path.clone(),
                                how: Open::Split,
                            });
                        }
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_menu(event.position, menu_path.clone(), kind, window, cx)
                    }),
                )
                .when(!row.is_root, |d| {
                    d.on_drag(
                        DraggedPaths {
                            paths: vec![drag_path],
                        },
                        move |_, _, _, cx| {
                            let label = drag_name.clone();
                            cx.new(|_| DragPreview { label })
                        },
                    )
                });
            if row.is_root {
                // a root row is dragged to reorder roots instead of being dropped as a file
                let (root_path, root_name) = (path.clone(), row.name.clone());
                let target = path.clone();
                el = el
                    .on_drag(
                        DraggedRoot {
                            path: root_path.clone(),
                        },
                        move |_, _, _, cx| {
                            let label: SharedString = root_name.clone().into();
                            cx.new(|_| DragPreview { label })
                        },
                    )
                    .drag_over::<DraggedRoot>(|s, _, _, _| s.border_t_2())
                    .on_drop(cx.listener(move |this, dragged: &DraggedRoot, _, cx| {
                        this.move_root(&dragged.path, &target, cx)
                    }));
            }
        }
        el.into_any_element()
    }

    fn menu_items(
        &self,
        kind: Kind,
        is_root: bool,
        ignored_hidden: bool,
    ) -> Vec<(&'static str, MenuAction, bool)> {
        let mut items = vec![
            ("New File", MenuAction::NewFile, false),
            ("New Folder", MenuAction::NewFolder, !is_root),
        ];
        if !is_root {
            items.push(("Rename", MenuAction::Rename, false));
            items.push(("Delete", MenuAction::Delete, false));
            items.push(("Duplicate", MenuAction::Duplicate, true));
        }
        items.push(("Copy Path", MenuAction::CopyPath, false));
        if !is_root {
            items.push(("Copy Relative Path", MenuAction::CopyRelativePath, false));
        }
        items.push(("Reveal in Finder", MenuAction::Reveal, true));
        items.push((
            "Open in Terminal",
            MenuAction::OpenTerminal,
            kind == Kind::File,
        ));
        if kind == Kind::File {
            items.push(("Open in Split Right", MenuAction::OpenSplit, false));
            items.push(("File History", MenuAction::History, false));
        }
        if is_root {
            items.push((
                if ignored_hidden {
                    "Show Ignored Files"
                } else {
                    "Hide Ignored Files"
                },
                MenuAction::ToggleIgnored,
                false,
            ));
            items.push((
                "Remove Folder from Workspace",
                MenuAction::RemoveFolder,
                false,
            ));
        }
        items
    }

    fn run_menu(
        &mut self,
        action: MenuAction,
        path: PathBuf,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        let dir = self.dir_for(&path, kind);
        match action {
            MenuAction::NewFile => self.start_new(dir, Kind::File, window, cx),
            MenuAction::NewFolder => self.start_new(dir, Kind::Dir, window, cx),
            MenuAction::Rename => self.start_rename(path, window, cx),
            MenuAction::Delete => self.delete(path, window, cx),
            MenuAction::Duplicate => self.duplicate(path, cx),
            MenuAction::CopyPath => self.copy_path(&path, false, cx),
            MenuAction::CopyRelativePath => self.copy_path(&path, true, cx),
            MenuAction::Reveal => cx.reveal_path(&path),
            MenuAction::OpenTerminal => cx.emit(FilesEvent::OpenTerminal(dir)),
            MenuAction::OpenSplit => cx.emit(FilesEvent::Open {
                path,
                how: Open::Split,
            }),
            MenuAction::History => cx.emit(FilesEvent::History(path)),
            MenuAction::RemoveFolder => cx.emit(FilesEvent::RemoveRoot(path)),
            MenuAction::ToggleIgnored => self.toggle_root_ignored(&path, cx),
        }
        cx.notify();
    }

    fn render_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let is_root = self.is_root(&menu.path);
        let ignored_hidden = self.root_hides_ignored(&menu.path);
        let mut list = div()
            .id("files-menu")
            .occlude()
            .min_w(px(190.))
            .py_1()
            .rounded(px(10.))
            .bg(theme.mantle)
            .border_1()
            .border_color(theme.surface0)
            .shadow_md()
            .text_sm()
            .text_color(theme.fg)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }));
        for (ix, (label, action, separator)) in self
            .menu_items(menu.kind, is_root, ignored_hidden)
            .into_iter()
            .enumerate()
        {
            let (path, kind) = (menu.path.clone(), menu.kind);
            list = list.child(
                div()
                    .id(("menu-item", ix))
                    .mx_1()
                    .px_2()
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.accent.opacity(0.25)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_menu(action, path.clone(), kind, window, cx)
                    }))
                    .child(label),
            );
            if separator {
                list = list.child(div().my_1().h(px(1.)).bg(theme.surface0));
            }
        }
        Some(
            deferred(
                anchored()
                    .position(menu.position)
                    .anchor(Corner::TopLeft)
                    .snap_to_window()
                    .child(list),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn render_header(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let roots = self.roots();
        let name = match roots.as_slice() {
            [root] => roots::folder_name(root),
            _ => "Explorer".to_string(),
        };
        let hidden = self.hide_ignored();
        let new_file_dir = roots.first().cloned().unwrap_or_default();
        let new_dir_dir = new_file_dir.clone();
        div()
            .flex_none()
            .h(px(32.))
            .flex()
            .items_center()
            .gap(px(2.))
            .pl_3()
            .pr_1()
            .border_b_1()
            .border_color(theme.surface0)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.muted_fg)
                    .child(name.to_uppercase()),
            )
            .child(header_button(
                "new-file",
                "icons/new-file.svg",
                theme,
                cx.listener(move |this, _, window, cx| {
                    let dir = this.selected_dir().unwrap_or_else(|| new_file_dir.clone());
                    this.start_new(dir, Kind::File, window, cx)
                }),
            ))
            .child(header_button(
                "new-folder",
                "icons/new-folder.svg",
                theme,
                cx.listener(move |this, _, window, cx| {
                    let dir = this.selected_dir().unwrap_or_else(|| new_dir_dir.clone());
                    this.start_new(dir, Kind::Dir, window, cx)
                }),
            ))
            .child(header_button(
                "add-folder",
                "icons/plus.svg",
                theme,
                cx.listener(|_, _, _, cx| cx.emit(FilesEvent::AddFolder)),
            ))
            .child(header_button(
                "collapse",
                "icons/collapse-all.svg",
                theme,
                cx.listener(|this, _, _, cx| this.collapse_all(cx)),
            ))
            .child(header_button(
                "refresh",
                "icons/refresh.svg",
                theme,
                cx.listener(|this, _, _, cx| this.refresh(cx)),
            ))
            .child(header_button(
                "hide-ignored",
                if hidden {
                    "icons/eye-off.svg"
                } else {
                    "icons/eye.svg"
                },
                theme,
                cx.listener(|this, _, _, cx| this.toggle_hide_ignored(cx)),
            ))
    }

    // the selected folder, or the folder of the selected file
    pub(crate) fn selected_dir(&self) -> Option<PathBuf> {
        let ix = self.selected_index()?;
        let row = &self.rows[ix];
        Some(self.dir_for(&row.path, row.kind))
    }
}

impl Render for FilesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        self.has_focus = self.focus.contains_focused(window, cx);
        let list = uniform_list(
            "files-rows",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let theme = cx.global::<Theme>().clone();
                range
                    .map(|ix| this.render_row(ix, &theme, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .track_scroll(self.scroll.clone());

        let root_target = cx.has_active_drag()
            && !self.multi()
            && self.drop_target.as_deref() == self.roots.first().map(|r| r.tree.root());
        let header = self.render_header(&theme, cx);
        let menu = self.render_menu(&theme, cx);
        let error = self.error.clone();

        div()
            .key_context("FilesPanel")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.mantle)
            .text_color(theme.fg)
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.on_select_prev(cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.on_select_next(cx)))
            .on_action(
                cx.listener(|this, _: &CollapseOrParent, _, cx| this.on_collapse_or_parent(cx)),
            )
            .on_action(cx.listener(|this, _: &ExpandOrChild, _, cx| this.on_expand_or_child(cx)))
            .on_action(cx.listener(|this, _: &Activate, _, cx| this.on_activate(cx)))
            .on_action(cx.listener(|this, _: &RenameSelected, window, cx| {
                if this.edit.is_none()
                    && let Some(ix) = this.selected_index()
                    && !this.rows[ix].is_root
                {
                    let path = this.rows[ix].path.clone();
                    this.start_rename(path, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteSelected, window, cx| {
                if this.edit.is_none()
                    && let Some(ix) = this.selected_index()
                    && !this.rows[ix].is_root
                {
                    let path = this.rows[ix].path.clone();
                    this.delete(path, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NewFileInSelected, window, cx| {
                if this.edit.is_none() {
                    let dir = this.selected_dir().unwrap_or_else(|| this.first_root());
                    this.start_new(dir, Kind::File, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &LeavePanel, _, cx| {
                this.menu = None;
                cx.emit(FilesEvent::Leave);
                cx.notify();
            }))
            .on_action(
                cx.listener(|this, _: &ConfirmEdit, window, cx| this.confirm_edit(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CancelEdit, window, cx| {
                this.cancel_edit(window, cx);
                window.focus(&this.focus);
            }))
            .on_key_down(cx.listener(|this, event, _, cx| this.type_ahead(event, cx)))
            .child(header)
            .child(
                div()
                    .id("files-body")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .on_drag_move::<DraggedPaths>(cx.listener(
                        |this, event: &DragMoveEvent<DraggedPaths>, _, cx| {
                            this.drag_over(event.event.position, event.bounds.origin.y, cx)
                        },
                    ))
                    .on_drag_move::<ExternalPaths>(cx.listener(
                        |this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                            this.drag_over(event.event.position, event.bounds.origin.y, cx)
                        },
                    ))
                    .on_drop(cx.listener(|this, dragged: &DraggedPaths, window, cx| {
                        this.dropped(dragged.paths.clone(), window.modifiers().alt, cx)
                    }))
                    .on_drop(cx.listener(|this, dropped: &ExternalPaths, window, cx| {
                        this.dropped_external(dropped.paths().to_vec(), window, cx)
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            // empty space below the rows opens the menu of the first root
                            let root = this.first_root();
                            this.open_menu(event.position, root, Kind::Dir, window, cx)
                        }),
                    )
                    .child(list)
                    .when(root_target, |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .border_1()
                                .border_color(theme.accent),
                        )
                    }),
            )
            .children(error.map(|message| {
                div()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(theme.surface0)
                    .text_xs()
                    .text_color(theme.git_deleted)
                    .child(message)
            }))
            .children(menu)
    }
}
