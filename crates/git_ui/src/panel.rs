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
    // the title of a repository, shown when there are several
    Repo(usize),
    Header(usize, Section),
    File(usize, Section, usize),
}

const ROW_HEIGHT: f32 = 24.;

// one repository of the workspace with its own commit message and folded sections
struct Repo {
    model: Entity<GitModel>,
    message: Entity<Editor>,
    amend: bool,
    // what was typed before amend replaced it with the last message
    draft: Option<String>,
    collapsed: HashSet<Section>,
    // the repository itself is folded away
    folded: bool,
    _subscriptions: Vec<Subscription>,
}

pub struct GitPanel {
    repos: Vec<Repo>,
    // the repository the commit box and the toolbar act on
    active: usize,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    rows: Vec<Row>,
    selected: Option<(usize, Section, PathBuf)>,
}

impl GitPanel {
    pub fn new(models: Vec<Entity<GitModel>>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            repos: Vec::new(),
            active: 0,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            rows: Vec::new(),
            selected: None,
        };
        this.set_models(models, cx);
        this
    }

    // shows these repositories, keeping the commit state of the ones that stay
    pub fn set_models(&mut self, models: Vec<Entity<GitModel>>, cx: &mut Context<Self>) {
        let active = self.repos.get(self.active).map(|r| r.model.clone());
        let mut old = std::mem::take(&mut self.repos);
        for model in models {
            match old.iter().position(|r| r.model == model) {
                Some(ix) => self.repos.push(old.remove(ix)),
                None => {
                    let message = Editor::mini("Message", cx);
                    let subscriptions = vec![
                        cx.observe(&model, |this, _, cx| {
                            this.rebuild(cx);
                            cx.notify();
                        }),
                        cx.observe(&message, |_, _, cx| cx.notify()),
                    ];
                    self.repos.push(Repo {
                        model,
                        message,
                        amend: false,
                        draft: None,
                        collapsed: HashSet::new(),
                        folded: false,
                        _subscriptions: subscriptions,
                    });
                }
            }
        }
        self.active = active
            .and_then(|m| self.repos.iter().position(|r| r.model == m))
            .unwrap_or(0);
        self.selected = None;
        self.rebuild(cx);
        cx.notify();
    }

    // the repository the commit box and the toolbar act on
    pub fn model(&self) -> Option<&Entity<GitModel>> {
        self.repos.get(self.active).map(|r| &r.model)
    }

    // makes the repository holding the path the active one
    pub fn set_active_path(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let found = self.repos.iter().position(|r| {
            r.model
                .read(cx)
                .workdir()
                .is_some_and(|workdir| path.starts_with(workdir))
        });
        if let Some(ix) = found
            && ix != self.active
        {
            self.active = ix;
            self.rebuild(cx);
            cx.notify();
        }
    }

    fn repo(&self) -> Option<&Repo> {
        self.repos.get(self.active)
    }

    // puts the cursor in the commit message
    pub fn focus_message(&self, window: &mut Window, cx: &App) {
        if let Some(repo) = self.repo() {
            window.focus(&repo.message.read(cx).focus_handle(cx));
        }
    }

    fn list(&self, repo: usize, section: Section, cx: &App) -> Vec<Entry> {
        let sections = &self.repos[repo].model.read(cx).sections;
        match section {
            Section::Conflicts => sections.conflicts.clone(),
            Section::Staged => sections.staged.clone(),
            Section::Changes => sections.changes.clone(),
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let multi = self
            .repos
            .iter()
            .filter(|r| r.model.read(cx).is_repo())
            .count()
            > 1;
        for repo in &self.repos {
            let placeholder = match &repo.model.read(cx).head.branch {
                Some(branch) => format!("Message (commit on {branch})"),
                None => "Message".to_string(),
            };
            repo.message
                .update(cx, |editor, cx| editor.set_placeholder(&placeholder, cx));
        }
        let mut rows = Vec::new();
        for (ix, repo) in self.repos.iter().enumerate() {
            let model = repo.model.read(cx);
            if !model.is_repo() {
                continue;
            }
            if multi {
                rows.push(Row::Repo(ix));
                if repo.folded {
                    continue;
                }
            }
            for (section, len) in [
                (Section::Conflicts, model.sections.conflicts.len()),
                (Section::Staged, model.sections.staged.len()),
                (Section::Changes, model.sections.changes.len()),
            ] {
                if len == 0 {
                    continue;
                }
                rows.push(Row::Header(ix, section));
                if !repo.collapsed.contains(&section) {
                    rows.extend((0..len).map(|file| Row::File(ix, section, file)));
                }
            }
        }
        self.rows = rows;
        // the active repository is one that exists, the first when it is not
        let live = |ix: usize| self.repos[ix].model.read(cx).is_repo();
        if !self.repos.is_empty()
            && !live(self.active)
            && let Some(ix) = (0..self.repos.len()).find(|ix| live(*ix))
        {
            self.active = ix;
        }
    }

    fn can_commit(&self, cx: &App) -> bool {
        let Some(repo) = self.repo() else {
            return false;
        };
        let model = repo.model.read(cx);
        let has_message = !repo.message.read(cx).content(cx).trim().is_empty();
        has_message && (model.staged_count() > 0 || repo.amend) && !model.is_busy()
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        if !self.can_commit(cx) {
            return;
        }
        let active = self.active;
        let repo = &self.repos[active];
        let text = repo.message.read(cx).content(cx);
        let message = format!("{}\n", text.trim_end());
        let amend = repo.amend;
        let editor = repo.message.clone();
        let model = repo.model.clone();
        let this = cx.entity();
        model.update(cx, |model, cx| {
            model.commit(
                message,
                amend,
                move |_, cx| {
                    editor.update(cx, |e, cx| e.set_content("", cx));
                    this.update(cx, |this, _| {
                        if let Some(repo) = this.repos.get_mut(active) {
                            repo.amend = false;
                            repo.draft = None;
                        }
                    });
                },
                cx,
            )
        });
    }

    fn toggle_amend(&mut self, cx: &mut Context<Self>) {
        let active = self.active;
        let Some(repo) = self.repos.get_mut(active) else {
            return;
        };
        if repo.amend {
            repo.amend = false;
            let draft = repo.draft.take().unwrap_or_default();
            repo.message.update(cx, |e, cx| e.set_content(&draft, cx));
            cx.notify();
            return;
        }
        let Some(workdir) = repo.model.read(cx).workdir().map(PathBuf::from) else {
            return;
        };
        repo.amend = true;
        repo.draft = Some(repo.message.read(cx).content(cx));
        cx.spawn(async move |this, cx| {
            let last = cx
                .background_spawn(async move { git::last_message(&workdir) })
                .await;
            this.update(cx, |this, cx| {
                if let Some(repo) = this.repos.get(active)
                    && repo.amend
                    && let Some(last) = last
                {
                    repo.message.update(cx, |e, cx| e.set_content(&last, cx));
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

    fn stage(&mut self, repo: usize, entry: &Entry, cx: &mut Context<Self>) {
        let paths = vec![Self::rel(entry)];
        self.repos[repo].model.update(cx, |m, cx| {
            m.run("Staging", move |dir| git::stage(&dir, &paths), cx)
        });
    }

    fn unstage(&mut self, repo: usize, entry: &Entry, cx: &mut Context<Self>) {
        let paths = vec![Self::rel(entry)];
        self.repos[repo].model.update(cx, |m, cx| {
            m.run("Unstaging", move |dir| git::unstage(&dir, &paths), cx)
        });
    }

    fn stage_all(&mut self, repo: usize, cx: &mut Context<Self>) {
        self.repos[repo]
            .model
            .update(cx, |m, cx| m.run("Staging", |dir| git::stage_all(&dir), cx));
    }

    fn unstage_all(&mut self, repo: usize, cx: &mut Context<Self>) {
        self.repos[repo].model.update(cx, |m, cx| {
            m.run("Unstaging", |dir| git::unstage_all(&dir), cx)
        });
    }

    fn discard(&mut self, repo: usize, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.repos[repo].model.clone();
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
        cx.spawn(async move |_, cx| {
            if !matches!(answer.await, Ok(0)) {
                return;
            }
            model
                .update(cx, |m, cx| {
                    m.run(
                        "Discarding",
                        move |dir| git::discard(&dir, &path, untracked),
                        cx,
                    )
                })
                .ok();
        })
        .detach();
    }

    fn open_entry(
        &mut self,
        repo: usize,
        section: Section,
        entry: &Entry,
        clicks: usize,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some((repo, section, entry.path.clone()));
        if repo != self.active {
            self.active = repo;
            self.rebuild(cx);
        }
        let Some(workdir) = self.repos[repo].model.read(cx).workdir().map(PathBuf::from) else {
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
            Row::Repo(repo) => self.render_repo(ix, repo, theme, cx),
            Row::Header(repo, section) => self.render_header(ix, repo, section, theme, cx),
            Row::File(repo, section, file_ix) => {
                let entries = self.list(repo, section, cx);
                match entries.get(file_ix) {
                    Some(entry) => self.render_file(ix, repo, section, entry.clone(), theme, cx),
                    None => div().h(px(ROW_HEIGHT)).into_any_element(),
                }
            }
        }
    }

    // the title of a repository: click makes it the active one and folds it
    fn render_repo(
        &mut self,
        ix: usize,
        repo: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.repos[repo];
        let model = state.model.read(cx);
        let name = model
            .workdir()
            .and_then(|w| w.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "No repository".to_string());
        let branch = model.head.branch.clone();
        let count = model.sections.staged.len()
            + model.sections.changes.len()
            + model.sections.conflicts.len();
        let active = repo == self.active;
        let open = !state.folded;
        div()
            .id(("git-repo", ix))
            .w_full()
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .gap(px(4.))
            .px_2()
            .cursor_pointer()
            .text_xs()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(if active { theme.fg } else { theme.muted_fg })
            .when(active, |d| d.bg(theme.accent.opacity(0.12)))
            .hover(|s| s.bg(theme.hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.active == repo {
                    this.repos[repo].folded = !this.repos[repo].folded;
                }
                this.active = repo;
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
            .child(div().flex_none().child(name))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::NORMAL)
                    .text_color(theme.muted_fg)
                    .children(branch),
            )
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

    fn render_header(
        &mut self,
        ix: usize,
        repo: usize,
        section: Section,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = self.list(repo, section, cx).len();
        let title = match section {
            Section::Conflicts => "Merge Conflicts",
            Section::Staged => "Staged Changes",
            Section::Changes => "Changes",
        };
        let open = !self.repos[repo].collapsed.contains(&section);
        let action: Option<AnyElement> = match section {
            Section::Conflicts => None,
            Section::Staged => Some(
                icon_button(
                    ("unstage-all", ix),
                    "icons/minus.svg",
                    theme,
                    cx.listener(move |this, _, _, cx| this.unstage_all(repo, cx)),
                )
                .into_any_element(),
            ),
            Section::Changes => Some(
                icon_button(
                    ("stage-all", ix),
                    "icons/plus.svg",
                    theme,
                    cx.listener(move |this, _, _, cx| this.stage_all(repo, cx)),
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
                if !this.repos[repo].collapsed.remove(&section) {
                    this.repos[repo].collapsed.insert(section);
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
        repo: usize,
        section: Section,
        entry: Entry,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.selected.as_ref() == Some(&(repo, section, entry.path.clone()));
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
                            this.unstage(repo, &e, cx)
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
                            this.discard(repo, &e1, window, cx)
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
                            this.stage(repo, &e2, cx)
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
                            this.stage(repo, &e, cx)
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
                this.open_entry(repo, section, &clicked, event.click_count(), cx)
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
        let repo = &self.repos[self.active];
        let amend = repo.amend;
        let message = repo.message.clone();
        let error = repo.model.read(cx).commit_error.clone();
        let staged = repo.model.read(cx).staged_count();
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
            .border_color(theme.surface0)
            .child(
                div()
                    .key_context("CommitBox")
                    .on_action(cx.listener(|this, _: &CommitStaged, _, cx| this.commit(cx)))
                    .h(px(76.))
                    .px_2()
                    .py_1()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(theme.surface0)
                    .bg(theme.mantle)
                    .overflow_hidden()
                    .child(message),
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

    // runs a command on the model of the active repository
    fn on_model(&self, cx: &mut App, run: impl FnOnce(&mut GitModel, &mut Context<GitModel>)) {
        if let Some(model) = self.model().cloned() {
            model.update(cx, run);
        }
    }

    fn render_toolbar(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let model = self.model().map(|m| m.read(cx));
        let status = match model.map(|m| (&m.busy, &m.progress)) {
            Some((Some(label), Some(line))) => format!("{label}: {line}"),
            Some((Some(label), None)) => format!("{label}..."),
            _ => String::new(),
        };
        let busy = model.is_some_and(|m| m.is_busy());
        let title = match model
            .and_then(|m| m.workdir())
            .filter(|_| self.repos.len() > 1)
        {
            Some(workdir) => format!(
                "SOURCE CONTROL: {}",
                workdir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_uppercase())
                    .unwrap_or_default()
            ),
            None => "SOURCE CONTROL".to_string(),
        };
        let label = div()
            .id("git-status-label")
            .flex_1()
            .min_w_0()
            .truncate()
            .text_xs()
            .text_color(theme.muted_fg)
            .child(if status.is_empty() { title } else { status });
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
                cx.listener(|this, _, _, cx| this.on_model(cx, |m, cx| m.fetch(cx))),
            ))
            .child(icon_button(
                "git-pull",
                "icons/pull.svg",
                theme,
                cx.listener(|this, _, _, cx| this.on_model(cx, |m, cx| m.pull(cx))),
            ))
            .child(icon_button(
                "git-push",
                "icons/push.svg",
                theme,
                cx.listener(|this, _, _, cx| this.on_model(cx, |m, cx| m.push(cx))),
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
                cx.listener(|this, _, _, cx| this.on_model(cx, |m, cx| m.refresh(cx))),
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
        let is_repo = self.repos.iter().any(|r| r.model.read(cx).is_repo());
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
            .bg(theme.mantle)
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
        let (panel, _) = cx.add_window_view(|_, cx| GitPanel::new(vec![m], cx));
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

        panel.update(cx, |p, cx| p.stage_all(0, cx));
        settle(cx);
        assert_eq!(counts(cx).0, 2);
        assert_eq!(panel.read_with(cx, |p, _| p.rows.len()), 3);
        let entry = model.read_with(cx, |m, _| m.sections.staged[0].clone());
        panel.update(cx, |p, cx| p.unstage(0, &entry, cx));
        settle(cx);
        assert_eq!(counts(cx).0, 1);

        // commit needs a message
        assert!(!panel.read_with(cx, |p, cx| p.can_commit(cx)));
        panel.update(cx, |p, cx| {
            p.repos[0]
                .message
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
            panel.read_with(cx, |p, cx| p.repos[0].message.read(cx).content(cx)),
            ""
        );

        // amend prefills the last message, toggling back restores the draft
        panel.update(cx, |p, cx| {
            p.repos[0]
                .message
                .update(cx, |e, cx| e.set_content("draft", cx));
            p.toggle_amend(cx);
        });
        settle(cx);
        assert_eq!(
            panel.read_with(cx, |p, cx| p.repos[0].message.read(cx).content(cx)),
            "add things\n\nwith a body"
        );
        panel.update(cx, |p, cx| p.toggle_amend(cx));
        settle(cx);
        assert_eq!(
            panel.read_with(cx, |p, cx| p.repos[0].message.read(cx).content(cx)),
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
            p.stage_all(0, cx);
        });
        settle(cx);
        panel.update(cx, |p, cx| {
            p.repos[0]
                .message
                .update(cx, |e, cx| e.set_content("blocked", cx));
        });
        settle(cx);
        panel.update(cx, |p, cx| p.commit(cx));
        settle(cx);
        let error = model.read_with(cx, |m, _| m.commit_error.clone());
        assert!(error.unwrap().contains("lint failed"));
        // the message is kept for another try
        assert_eq!(
            panel.read_with(cx, |p, cx| p.repos[0].message.read(cx).content(cx)),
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

    // two repositories: a header each, and the commit box acts on the active one
    #[gpui::test]
    async fn several_repositories_group_their_changes(cx: &mut TestAppContext) {
        init_theme(cx);
        let (one, two) = (fixture("multi-one"), fixture("multi-two"));
        let models: Vec<Entity<GitModel>> = [&one, &two]
            .iter()
            .map(|dir| {
                let root = dir.to_path_buf();
                cx.new(|cx| GitModel::new(root, cx))
            })
            .collect();
        let m = models.clone();
        let (panel, _) = cx.add_window_view(|_, cx| GitPanel::new(m, cx));
        settle(cx);
        // per repository: its header, the Changes header and two files
        assert_eq!(panel.read_with(cx, |p, _| p.rows.len()), 8);
        assert!(panel.read_with(cx, |p, _| matches!(p.rows[0], Row::Repo(0))));
        assert!(panel.read_with(cx, |p, _| matches!(p.rows[4], Row::Repo(1))));

        // the file in focus picks the repository
        panel.update(cx, |p, cx| p.set_active_path(&two.join("main.rs"), cx));
        assert_eq!(panel.read_with(cx, |p, _| p.active), 1);
        panel.update(cx, |p, cx| p.stage_all(1, cx));
        settle(cx);
        assert_eq!(models[1].read_with(cx, |m, _| m.sections.staged.len()), 2);
        assert_eq!(models[0].read_with(cx, |m, _| m.sections.staged.len()), 0);
        panel.update(cx, |p, cx| {
            p.repos[1]
                .message
                .update(cx, |e, cx| e.set_content("second only", cx))
        });
        settle(cx);
        panel.update(cx, |p, cx| p.commit(cx));
        settle(cx);
        assert_eq!(
            git(&two, &["log", "-1", "--format=%s"]).trim(),
            "second only"
        );
        assert_eq!(git(&one, &["log", "-1", "--format=%s"]).trim(), "initial");

        // a folded repository hides its rows, and fewer models take rows away
        panel.update(cx, |p, cx| {
            p.repos[0].folded = true;
            p.rebuild(cx);
        });
        assert!(panel.read_with(cx, |p, _| p.rows.len() < 8));
        let first = models[0].clone();
        panel.update(cx, |p, cx| p.set_models(vec![first], cx));
        assert_eq!(panel.read_with(cx, |p, _| p.repos.len()), 1);
        let _ = std::fs::remove_dir_all(&one);
        let _ = std::fs::remove_dir_all(&two);
    }
}
