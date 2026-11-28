use std::{collections::HashSet, path::PathBuf};

use editor::Editor;
use git::{Change, DiffMode};
use gpui::{
    AnimationExt, AnyElement, App, AppContext, ClickEvent, Context, Entity, EventEmitter,
    FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement, ParentElement, PromptLevel,
    Render, StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window,
    actions, div, prelude::*, px, rgb, svg, uniform_list,
};
use theme::Theme;

use crate::{
    model::{Entry, GitModel},
    ui::{change_color, change_letter, icon_button, text_button},
};

actions!(git_panel, [CommitStaged]);

pub fn init(cx: &mut App) {
    cx.bind_keys([gpui::KeyBinding::new(
        "cmd-enter",
        CommitStaged,
        Some("CommitBox"),
    )]);
}

pub enum GitPanelEvent {
    OpenDiff { path: PathBuf, mode: DiffMode },
    OpenFile(PathBuf),
    ShowHistory(Option<PathBuf>),
}

impl EventEmitter<GitPanelEvent> for GitPanel {}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Section {
    Conflicts,
    Staged,
    Changes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Header(Section),
    File(Section, usize),
}

const ROW_HEIGHT: f32 = 24.;

pub struct GitPanel {
    model: Entity<GitModel>,
    focus: FocusHandle,
    message: Entity<Editor>,
    amend: bool,
    // what was typed before amend replaced it with the last message
    draft: Option<String>,
    scroll: UniformListScrollHandle,
    collapsed: HashSet<Section>,
    rows: Vec<Row>,
    selected: Option<(Section, PathBuf)>,
    _subscriptions: Vec<Subscription>,
}

impl GitPanel {
    pub fn new(model: Entity<GitModel>, cx: &mut Context<Self>) -> Self {
        let message = Editor::mini("Message", cx);
        let subscriptions = vec![
            cx.observe(&model, |this, _, cx| {
                this.rebuild(cx);
                cx.notify();
            }),
            cx.observe(&message, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            model,
            focus: cx.focus_handle(),
            message,
            amend: false,
            draft: None,
            scroll: UniformListScrollHandle::new(),
            collapsed: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            _subscriptions: subscriptions,
        };
        this.rebuild(cx);
        this
    }

    pub fn model(&self) -> &Entity<GitModel> {
        &self.model
    }

    // puts the cursor in the commit message
    pub fn focus_message(&self, window: &mut Window, cx: &App) {
        window.focus(&self.message.read(cx).focus_handle(cx));
    }

    fn list(&self, section: Section, cx: &App) -> Vec<Entry> {
        let sections = &self.model.read(cx).sections;
        match section {
            Section::Conflicts => sections.conflicts.clone(),
            Section::Staged => sections.staged.clone(),
            Section::Changes => sections.changes.clone(),
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let placeholder = match &model.head.branch {
            Some(branch) => format!("Message (commit on {branch})"),
            None => "Message".to_string(),
        };
        self.message
            .update(cx, |editor, cx| editor.set_placeholder(&placeholder, cx));
        let model = self.model.read(cx);
        let mut rows = Vec::new();
        for (section, len) in [
            (Section::Conflicts, model.sections.conflicts.len()),
            (Section::Staged, model.sections.staged.len()),
            (Section::Changes, model.sections.changes.len()),
        ] {
            if len == 0 {
                continue;
            }
            rows.push(Row::Header(section));
            if !self.collapsed.contains(&section) {
                rows.extend((0..len).map(|ix| Row::File(section, ix)));
            }
        }
        self.rows = rows;
    }

    fn can_commit(&self, cx: &App) -> bool {
        let model = self.model.read(cx);
        let has_message = !self.message.read(cx).content(cx).trim().is_empty();
        has_message && (model.staged_count() > 0 || self.amend) && !model.is_busy()
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        if !self.can_commit(cx) {
            return;
        }
        let text = self.message.read(cx).content(cx);
        let message = format!("{}\n", text.trim_end());
        let amend = self.amend;
        let editor = self.message.clone();
        let this = cx.entity();
        self.model.update(cx, |model, cx| {
            model.commit(
                message,
                amend,
                move |_, cx| {
                    editor.update(cx, |e, cx| e.set_content("", cx));
                    this.update(cx, |this, _| {
                        this.amend = false;
                        this.draft = None;
                    });
                },
                cx,
            )
        });
    }

    fn toggle_amend(&mut self, cx: &mut Context<Self>) {
        if self.amend {
            self.amend = false;
            let draft = self.draft.take().unwrap_or_default();
            self.message.update(cx, |e, cx| e.set_content(&draft, cx));
            cx.notify();
            return;
        }
        let Some(workdir) = self.model.read(cx).workdir().map(PathBuf::from) else {
            return;
        };
        self.amend = true;
        self.draft = Some(self.message.read(cx).content(cx));
        cx.spawn(async move |this, cx| {
            let last = cx
                .background_spawn(async move { git::last_message(&workdir) })
                .await;
            this.update(cx, |this, cx| {
                if this.amend
                    && let Some(last) = last
                {
                    this.message.update(cx, |e, cx| e.set_content(&last, cx));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn rel(entry: &Entry) -> String {
        entry.path.to_string_lossy().into_owned()
    }

    fn stage(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let paths = vec![Self::rel(entry)];
        self.model.update(cx, |m, cx| {
            m.run("Staging", move |dir| git::stage(&dir, &paths), cx)
        });
    }

    fn unstage(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let paths = vec![Self::rel(entry)];
        self.model.update(cx, |m, cx| {
            m.run("Unstaging", move |dir| git::unstage(&dir, &paths), cx)
        });
    }

    fn stage_all(&mut self, cx: &mut Context<Self>) {
        self.model
            .update(cx, |m, cx| m.run("Staging", |dir| git::stage_all(&dir), cx));
    }

    fn unstage_all(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |m, cx| {
            m.run("Unstaging", |dir| git::unstage_all(&dir), cx)
        });
    }

    fn discard(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        let path = Self::rel(entry);
        let untracked = entry.change == Change::Untracked;
        let message = format!("Discard changes to {}?", entry.name);
        let detail = if untracked {
            "The untracked file will be deleted and cannot be restored."
        } else {
            "Your changes to the file will be lost and cannot be restored."
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &message,
            Some(detail),
            &["Discard", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if !matches!(answer.await, Ok(0)) {
                return;
            }
            this.update(cx, |this, cx| {
                this.model.update(cx, |m, cx| {
                    m.run(
                        "Discarding",
                        move |dir| git::discard(&dir, &path, untracked),
                        cx,
                    )
                })
            })
            .ok();
        })
        .detach();
    }

    fn open_entry(
        &mut self,
        section: Section,
        entry: &Entry,
        clicks: usize,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some((section, entry.path.clone()));
        let Some(workdir) = self.model.read(cx).workdir().map(PathBuf::from) else {
            return;
        };
        let path = workdir.join(&entry.path);
        if section == Section::Conflicts || clicks >= 2 {
            if entry.change != Change::Deleted || clicks >= 2 && path.exists() {
                cx.emit(GitPanelEvent::OpenFile(path));
            }
            return;
        }
        let mode = match section {
            Section::Staged => DiffMode::Staged,
            _ => DiffMode::Unstaged,
        };
        cx.emit(GitPanelEvent::OpenDiff { path, mode });
    }

    fn render_row(&mut self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        match self.rows[ix] {
            Row::Header(section) => self.render_header(ix, section, theme, cx),
            Row::File(section, file_ix) => {
                let entries = self.list(section, cx);
                match entries.get(file_ix) {
                    Some(entry) => self.render_file(ix, section, entry.clone(), theme, cx),
                    None => div().h(px(ROW_HEIGHT)).into_any_element(),
                }
            }
        }
    }

    fn render_header(
        &mut self,
        ix: usize,
        section: Section,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = self.list(section, cx).len();
        let title = match section {
            Section::Conflicts => "Merge Conflicts",
            Section::Staged => "Staged Changes",
            Section::Changes => "Changes",
        };
        let open = !self.collapsed.contains(&section);
        let action: Option<AnyElement> = match section {
            Section::Conflicts => None,
            Section::Staged => Some(
                icon_button(
                    ("unstage-all", ix),
                    "icons/minus.svg",
                    theme,
                    cx.listener(|this, _, _, cx| this.unstage_all(cx)),
                )
                .into_any_element(),
            ),
            Section::Changes => Some(
                icon_button(
                    ("stage-all", ix),
                    "icons/plus.svg",
                    theme,
                    cx.listener(|this, _, _, cx| this.stage_all(cx)),
                )
                .into_any_element(),
            ),
        };
        div()
            .id(("git-header", ix))
            .w_full()
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .gap(px(4.))
            .px_2()
            .cursor_pointer()
            .text_xs()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.muted_fg)
            .hover(|s| s.bg(theme.hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed.remove(&section) {
                    this.collapsed.insert(section);
                }
                this.rebuild(cx);
                cx.notify();
            }))
            .child(
                svg()
                    .path(if open {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    })
                    .size(px(14.))
                    .text_color(theme.muted_fg),
            )
            .child(div().flex_1().child(title.to_uppercase()))
            .children(action)
            .child(
                div()
                    .min_w(px(18.))
                    .px_1()
                    .rounded_full()
                    .bg(theme.hover)
                    .text_center()
                    .child(count.to_string()),
            )
            .into_any_element()
    }

    fn render_file(
        &mut self,
        ix: usize,
        section: Section,
        entry: Entry,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.selected.as_ref() == Some(&(section, entry.path.clone()));
        let icon = files::file_icon(&entry.name);
        let icon_color: Hsla = rgb(icon.color).into();
        let color = change_color(theme, entry.change);
        let deleted = entry.change == Change::Deleted;

        let mut buttons: Vec<AnyElement> = Vec::new();
        match section {
            Section::Staged => {
                let e = entry.clone();
                buttons.push(
                    icon_button(
                        ("row-unstage", ix),
                        "icons/minus.svg",
                        theme,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.unstage(&e, cx)
                        }),
                    )
                    .into_any_element(),
                );
            }
            Section::Changes => {
                let (e1, e2) = (entry.clone(), entry.clone());
                buttons.push(
                    icon_button(
                        ("row-discard", ix),
                        "icons/undo.svg",
                        theme,
                        cx.listener(move |this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            this.discard(&e1, window, cx)
                        }),
                    )
                    .into_any_element(),
                );
                buttons.push(
                    icon_button(
                        ("row-stage", ix),
                        "icons/plus.svg",
                        theme,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.stage(&e2, cx)
                        }),
                    )
                    .into_any_element(),
                );
            }
            Section::Conflicts => {
                let e = entry.clone();
                buttons.push(
                    icon_button(
                        ("row-resolved", ix),
                        "icons/check.svg",
                        theme,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.stage(&e, cx)
                        }),
                    )
                    .into_any_element(),
                );
            }
        }

        let clicked = entry.clone();
        div()
            .id(("git-row", ix))
            .group("git-row")
            .w_full()
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(22.))
            .pr_2()
            .text_sm()
            .cursor_pointer()
            .when(selected, |d| d.bg(theme.accent.opacity(0.2)))
            .when(!selected, |d| d.hover(|s| s.bg(theme.hover)))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.open_entry(section, &clicked, event.click_count(), cx)
            }))
            .child(
                svg()
                    .path(icon.path)
                    .size(px(16.))
                    .flex_none()
                    .text_color(icon_color),
            )
            .child(
                div()
                    .flex_none()
                    .max_w_full()
                    .truncate()
                    .text_color(theme.fg)
                    .when(deleted, |d| d.line_through())
                    .child(entry.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_fg)
                    .child(entry.dir.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .invisible()
                    .group_hover("git-row", |s| s.visible())
                    .children(buttons),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(12.))
                    .text_xs()
                    .text_color(color)
                    .child(change_letter(entry.change)),
            )
            .into_any_element()
    }

    fn render_commit_box(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let can_commit = self.can_commit(cx);
        let amend = self.amend;
        let error = self.model.read(cx).commit_error.clone();
        let staged = self.model.read(cx).staged_count();
        let label = if amend { "Amend" } else { "Commit" };
        let hint = if staged == 0 && !amend {
            "Nothing staged"
        } else {
            ""
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .key_context("CommitBox")
                    .on_action(cx.listener(|this, _: &CommitStaged, _, cx| this.commit(cx)))
                    .h(px(76.))
                    .px_2()
                    .py_1()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg)
                    .overflow_hidden()
                    .child(self.message.clone()),
            )
            .children(error.map(|error| {
                div()
                    .max_h(px(120.))
                    .overflow_hidden()
                    .text_xs()
                    .text_color(theme.git_deleted)
                    .child(error)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("amend")
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(theme.muted_fg)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_amend(cx)))
                            .child(
                                div()
                                    .size(px(12.))
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(theme.muted_fg)
                                    .when(amend, |d| d.bg(theme.accent).border_color(theme.accent)),
                            )
                            .child("Amend"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(theme.muted_fg)
                            .child(hint),
                    )
                    .child(text_button(
                        "commit",
                        &format!("{label} (\u{2318}\u{21a9})"),
                        can_commit,
                        theme,
                        cx.listener(|this, _, _, cx| this.commit(cx)),
                    )),
            )
    }

    fn render_toolbar(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let model = self.model.read(cx);
        let status = match (&model.busy, &model.progress) {
            (Some(label), Some(line)) => format!("{label}: {line}"),
            (Some(label), None) => format!("{label}..."),
            _ => String::new(),
        };
        let busy = model.is_busy();
        let label = div()
            .id("git-status-label")
            .flex_1()
            .min_w_0()
            .truncate()
            .text_xs()
            .text_color(theme.muted_fg)
            .child(if status.is_empty() {
                "SOURCE CONTROL".to_string()
            } else {
                status
            });
        div()
            .flex_none()
            .h(px(32.))
            .flex()
            .items_center()
            .gap(px(2.))
            .pl_3()
            .pr_1()
            .border_b_1()
            .border_color(theme.border)
            .child(if busy {
                label
                    .with_animation(
                        "git-busy",
                        gpui::Animation::new(std::time::Duration::from_millis(1200))
                            .repeat()
                            .with_easing(gpui::pulsating_between(0.4, 1.0)),
                        |el, delta| el.opacity(delta),
                    )
                    .into_any_element()
            } else {
                label.into_any_element()
            })
            .child(icon_button(
                "git-fetch",
                "icons/sync.svg",
                theme,
                cx.listener(|this, _, _, cx| this.model.update(cx, |m, cx| m.fetch(cx))),
            ))
            .child(icon_button(
                "git-pull",
                "icons/pull.svg",
                theme,
                cx.listener(|this, _, _, cx| this.model.update(cx, |m, cx| m.pull(cx))),
            ))
            .child(icon_button(
                "git-push",
                "icons/push.svg",
                theme,
                cx.listener(|this, _, _, cx| this.model.update(cx, |m, cx| m.push(cx))),
            ))
            .child(icon_button(
                "git-history",
                "icons/history.svg",
                theme,
                cx.listener(|_, _, _, cx| cx.emit(GitPanelEvent::ShowHistory(None))),
            ))
            .child(icon_button(
                "git-refresh",
                "icons/refresh.svg",
                theme,
                cx.listener(|this, _, _, cx| this.model.update(cx, |m, cx| m.refresh(cx))),
            ))
    }
}

impl Focusable for GitPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for GitPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let is_repo = self.model.read(cx).is_repo();
        let empty = self.rows.is_empty();
        let rows = self.rows.len();
        let list = cx.processor(|this: &mut Self, range: std::ops::Range<usize>, _, cx| {
            let theme = cx.global::<Theme>().clone();
            range
                .map(|ix| this.render_row(ix, &theme, cx))
                .collect::<Vec<_>>()
        });
        let body = if !is_repo {
            div()
                .p_3()
                .text_xs()
                .text_color(theme.muted_fg)
                .child("No git repository in this folder")
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.render_commit_box(&theme, cx))
                .child(if empty {
                    div()
                        .p_3()
                        .text_xs()
                        .text_color(theme.muted_fg)
                        .child("No changes")
                        .into_any_element()
                } else {
                    uniform_list("git-rows", rows, list)
                        .flex_1()
                        .track_scroll(self.scroll.clone())
                        .into_any_element()
                })
                .into_any_element()
        };
        div()
            .key_context("GitPanel")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.panel_bg)
            .text_color(theme.fg)
            .child(self.render_toolbar(&theme, cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{fixture, git, init_theme, settle};
    use gpui::TestAppContext;

    fn open(
        dir: &std::path::Path,
        cx: &mut TestAppContext,
    ) -> (Entity<GitModel>, Entity<GitPanel>) {
        init_theme(cx);
        let root = dir.to_path_buf();
        let model = cx.new(|cx| GitModel::new(root, cx));
        let m = model.clone();
        let (panel, _) = cx.add_window_view(|_, cx| GitPanel::new(m, cx));
        settle(cx);
        (model, panel)
    }

    #[gpui::test]
    async fn sections_stage_unstage_and_commit(cx: &mut TestAppContext) {
        let dir = fixture("panel");
        let (model, panel) = open(&dir, cx);
        let counts = |cx: &mut TestAppContext| {
            model.read_with(cx, |m, _| {
                (
                    m.sections.staged.len(),
                    m.sections.changes.len(),
                    m.head.branch.clone(),
                )
            })
        };
        assert_eq!(counts(cx), (0, 2, Some("main".into())));
        // header plus two rows
        assert_eq!(panel.read_with(cx, |p, _| p.rows.len()), 3);

        panel.update(cx, |p, cx| p.stage_all(cx));
        settle(cx);
        assert_eq!(counts(cx).0, 2);
        assert_eq!(panel.read_with(cx, |p, _| p.rows.len()), 3);
        let entry = model.read_with(cx, |m, _| m.sections.staged[0].clone());
        panel.update(cx, |p, cx| p.unstage(&entry, cx));
        settle(cx);
        assert_eq!(counts(cx).0, 1);

        // commit needs a message
        assert!(!panel.read_with(cx, |p, cx| p.can_commit(cx)));
        panel.update(cx, |p, cx| {
            p.message
                .update(cx, |e, cx| e.set_content("add things\n\nwith a body", cx));
        });
        settle(cx);
        assert!(panel.read_with(cx, |p, cx| p.can_commit(cx)));
        panel.update(cx, |p, cx| p.commit(cx));
        settle(cx);
        assert_eq!(
            git(&dir, &["log", "-1", "--format=%B"]).trim(),
            "add things\n\nwith a body"
        );
        assert_eq!(counts(cx).0, 0);
        assert_eq!(
            panel.read_with(cx, |p, cx| p.message.read(cx).content(cx)),
            ""
        );

        // amend prefills the last message, toggling back restores the draft
        panel.update(cx, |p, cx| {
            p.message.update(cx, |e, cx| e.set_content("draft", cx));
            p.toggle_amend(cx);
        });
        settle(cx);
        assert_eq!(
            panel.read_with(cx, |p, cx| p.message.read(cx).content(cx)),
            "add things\n\nwith a body"
        );
        panel.update(cx, |p, cx| p.toggle_amend(cx));
        settle(cx);
        assert_eq!(
            panel.read_with(cx, |p, cx| p.message.read(cx).content(cx)),
            "draft"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn hook_failure_is_shown_in_the_commit_box(cx: &mut TestAppContext) {
        let dir = fixture("hook");
        let hooks = dir.join(".git/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("pre-commit");
        std::fs::write(&hook, "#!/bin/sh\necho 'lint failed' >&2\nexit 1\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let (model, panel) = open(&dir, cx);
        panel.update(cx, |p, cx| {
            p.stage_all(cx);
        });
        settle(cx);
        panel.update(cx, |p, cx| {
            p.message.update(cx, |e, cx| e.set_content("blocked", cx));
        });
        settle(cx);
        panel.update(cx, |p, cx| p.commit(cx));
        settle(cx);
        let error = model.read_with(cx, |m, _| m.commit_error.clone());
        assert!(error.unwrap().contains("lint failed"));
        // the message is kept for another try
        assert_eq!(
            panel.read_with(cx, |p, cx| p.message.read(cx).content(cx)),
            "blocked"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn untracked_discard_and_not_a_repo(cx: &mut TestAppContext) {
        let dir = fixture("discard");
        let (model, panel) = open(&dir, cx);
        let fresh = model
            .read_with(cx, |m, _| {
                m.sections
                    .changes
                    .iter()
                    .find(|e| e.name == "fresh.txt")
                    .cloned()
            })
            .unwrap();
        assert_eq!(fresh.change, Change::Untracked);
        model.update(cx, |m, cx| {
            m.run(
                "Discarding",
                |dir| git::discard(&dir, "fresh.txt", true),
                cx,
            )
        });
        settle(cx);
        assert!(!dir.join("fresh.txt").exists());
        assert_eq!(model.read_with(cx, |m, _| m.sections.changes.len()), 1);
        let _ = panel;

        let plain = std::env::temp_dir().join(format!("neu-gitui-plain-{}", std::process::id()));
        std::fs::create_dir_all(&plain).unwrap();
        if git::find_repo_root(&plain).is_none() {
            let (model, _) = open(&plain, cx);
            assert!(!model.read_with(cx, |m, _| m.is_repo()));
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&plain);
    }
}
