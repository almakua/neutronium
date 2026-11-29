use editor::{CloseFind, LineInput, LineInputEvent};
use git::BranchInfo;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, Focusable, InteractiveElement,
    IntoElement, ParentElement, PromptLevel, Render, StatefulInteractiveElement, Styled,
    Subscription, Window, actions, div, prelude::*, px, svg,
};
use theme::Theme;

use crate::model::GitModel;

actions!(branch_picker, [PickerUp, PickerDown, PickerConfirm]);

pub fn init(cx: &mut App) {
    let ctx = Some("BranchPicker");
    cx.bind_keys([
        gpui::KeyBinding::new("up", PickerUp, ctx),
        gpui::KeyBinding::new("down", PickerDown, ctx),
        gpui::KeyBinding::new("enter", PickerConfirm, ctx),
    ]);
}

pub enum PickerEvent {
    Close,
}

impl EventEmitter<PickerEvent> for BranchPicker {}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Mode {
    Pick,
    // renaming this local branch, the input holds the new name
    Rename(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Choice {
    Create(String),
    Branch(BranchInfo),
}

// subsequence match, case insensitive
pub fn fuzzy_match(query: &str, name: &str) -> bool {
    let mut chars = name.chars().flat_map(char::to_lowercase);
    query
        .chars()
        .flat_map(char::to_lowercase)
        .all(|q| chars.any(|c| c == q))
}

// current branch first, then recent first; remote branches already present locally are hidden
pub fn visible_branches(all: &[BranchInfo], query: &str) -> Vec<BranchInfo> {
    let locals: Vec<&str> = all
        .iter()
        .filter(|b| !b.remote)
        .map(|b| b.name.as_str())
        .collect();
    let mut list: Vec<BranchInfo> = all
        .iter()
        .filter(|b| {
            let short = b.name.split_once('/').map_or(b.name.as_str(), |(_, s)| s);
            !(b.remote && locals.contains(&short))
        })
        .filter(|b| fuzzy_match(query.trim(), &b.name))
        .cloned()
        .collect();
    list.sort_by(|a, b| {
        b.current
            .cmp(&a.current)
            .then(a.remote.cmp(&b.remote))
            .then(b.time.cmp(&a.time))
            .then(a.name.cmp(&b.name))
    });
    list
}

pub struct BranchPicker {
    model: Entity<GitModel>,
    filter: Entity<LineInput>,
    branches: Vec<BranchInfo>,
    selected: usize,
    mode: Mode,
    _subscriptions: Vec<Subscription>,
}

impl BranchPicker {
    pub fn new(model: Entity<GitModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            let mut input = LineInput::new("LineInput", "Switch to or create a branch", cx);
            input.set_width(px(296.));
            input
        });
        let subscriptions = vec![cx.subscribe(&filter, |this, _, _: &LineInputEvent, cx| {
            this.selected = 0;
            cx.notify();
        })];
        window.focus(&filter.read(cx).focus_handle(cx));
        let mut this = Self {
            model,
            filter,
            branches: Vec::new(),
            selected: 0,
            mode: Mode::Pick,
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(workdir) = self.model.read(cx).workdir().map(std::path::PathBuf::from) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let branches = cx
                .background_spawn(async move {
                    git::Repo::discover(&workdir)
                        .map(|r| r.branches())
                        .unwrap_or_default()
                })
                .await;
            this.update(cx, |this, cx| {
                this.branches = branches;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn choices(&self, cx: &App) -> Vec<Choice> {
        let query = self.filter.read(cx).text();
        let query = query.trim();
        let mut out = Vec::new();
        let list = visible_branches(&self.branches, query);
        let exact = list.iter().any(|b| b.name == query);
        if !query.is_empty() && !exact && self.mode == Mode::Pick {
            out.push(Choice::Create(query.to_string()));
        }
        out.extend(list.into_iter().map(Choice::Branch));
        out
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(PickerEvent::Close);
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if let Mode::Rename(old) = self.mode.clone() {
            let new = self.filter.read(cx).text().trim().to_string();
            if !new.is_empty() && new != old {
                self.model.update(cx, |m, cx| {
                    m.run(
                        "Renaming",
                        move |dir| git::rename_branch(&dir, &old, &new),
                        cx,
                    )
                });
            }
            self.close(cx);
            return;
        }
        let choices = self.choices(cx);
        let Some(choice) = choices.get(self.selected).cloned() else {
            return;
        };
        self.choose(choice, cx);
    }

    fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        match choice {
            Choice::Create(name) => self.model.update(cx, |m, cx| {
                m.run(
                    "Creating branch",
                    move |dir| git::create_branch(&dir, &name),
                    cx,
                )
            }),
            Choice::Branch(branch) if branch.current => {}
            Choice::Branch(branch) => self.model.update(cx, |m, cx| {
                let (name, remote) = (branch.name, branch.remote);
                m.run(
                    "Checking out",
                    move |dir| git::checkout(&dir, &name, remote),
                    cx,
                )
            }),
        }
        self.close(cx);
    }

    fn start_rename(&mut self, name: String, cx: &mut Context<Self>) {
        self.filter
            .update(cx, |input, cx| input.set_text(&name, cx));
        self.mode = Mode::Rename(name);
        cx.notify();
    }

    // asks to delete, and once more to force it when git says the branch is not merged
    fn delete(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Delete branch {name}?"),
            None,
            &["Delete", "Cancel"],
            cx,
        );
        let model = self.model.clone();
        cx.spawn_in(window, async move |this, cx| {
            if !matches!(answer.await, Ok(0)) {
                return;
            }
            this.update(cx, |this, cx| this.close(cx)).ok();
            let Some(workdir) = model
                .read_with(cx, |m, _| m.workdir().map(std::path::PathBuf::from))
                .ok()
                .flatten()
            else {
                return;
            };
            let attempt = {
                let (dir, name) = (workdir.clone(), name.clone());
                cx.background_spawn(async move { git::delete_branch(&dir, &name, false) })
                    .await
            };
            match attempt {
                Ok(()) => {
                    model.update(cx, |m, cx| m.refresh(cx)).ok();
                }
                Err(err) if err.contains("not fully merged") => {
                    let Ok(force) = cx.update(|window, cx| {
                        window.prompt(
                            PromptLevel::Critical,
                            &format!("{name} is not fully merged"),
                            Some("Its commits may be lost. Delete it anyway?"),
                            &["Force Delete", "Cancel"],
                            cx,
                        )
                    }) else {
                        return;
                    };
                    if matches!(force.await, Ok(0)) {
                        model
                            .update(cx, |m, cx| {
                                m.run(
                                    "Deleting branch",
                                    move |dir| git::delete_branch(&dir, &name, true),
                                    cx,
                                )
                            })
                            .ok();
                    }
                }
                Err(err) => {
                    model.update(cx, |m, cx| m.show_error(err, cx)).ok();
                }
            }
        })
        .detach();
    }

    fn render_choice(
        &mut self,
        ix: usize,
        choice: Choice,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = ix == self.selected;
        let row = div()
            .id(("choice", ix))
            .group("choice")
            .mx_1()
            .px_2()
            .h(px(26.))
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(4.))
            .cursor_pointer()
            .text_sm()
            .when(selected, |d| d.bg(theme.accent.opacity(0.25)))
            .when(!selected, |d| d.hover(|s| s.bg(theme.hover)));
        match choice {
            Choice::Create(name) => {
                let target = name.clone();
                row.on_click(cx.listener(move |this, _, _, cx| {
                    this.choose(Choice::Create(target.clone()), cx)
                }))
                .child(
                    svg()
                        .path("icons/plus.svg")
                        .size(px(14.))
                        .text_color(theme.accent),
                )
                .child(format!("Create branch \"{name}\" from current"))
                .into_any_element()
            }
            Choice::Branch(branch) => {
                let picked = branch.clone();
                let renamed = branch.name.clone();
                let deleted = branch.name.clone();
                let editable = !branch.remote;
                let removable = !branch.remote && !branch.current;
                row.on_click(cx.listener(move |this, _, _, cx| {
                    this.choose(Choice::Branch(picked.clone()), cx)
                }))
                .child(
                    svg()
                        .path("icons/git-branch.svg")
                        .size(px(14.))
                        .flex_none()
                        .text_color(if branch.current {
                            theme.accent
                        } else {
                            theme.muted_fg
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(if branch.remote {
                            theme.muted_fg
                        } else {
                            theme.fg
                        })
                        .child(branch.name.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .invisible()
                        .group_hover("choice", |s| s.visible())
                        .when(editable, |d| {
                            d.child(crate::ui::icon_button(
                                ("rename", ix),
                                "icons/edit.svg",
                                theme,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.start_rename(renamed.clone(), cx)
                                }),
                            ))
                        })
                        .when(removable, |d| {
                            d.child(crate::ui::icon_button(
                                ("delete", ix),
                                "icons/trash.svg",
                                theme,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.delete(deleted.clone(), window, cx)
                                }),
                            ))
                        }),
                )
                .into_any_element()
            }
        }
    }
}

impl Render for BranchPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let choices = self.choices(cx);
        let rows: Vec<AnyElement> = if self.mode == Mode::Pick {
            choices
                .into_iter()
                .enumerate()
                .map(|(ix, choice)| self.render_choice(ix, choice, &theme, cx))
                .collect()
        } else {
            vec![
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(theme.muted_fg)
                    .child("Type the new name and press enter")
                    .into_any_element(),
            ]
        };
        div()
            .id("branch-picker")
            .key_context("BranchPicker")
            .occlude()
            .w(px(320.))
            .max_h(px(380.))
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded(px(theme::metrics::MODAL_RADIUS))
            .bg(theme.mantle)
            .border_1()
            .border_color(theme.surface0)
            .shadow_md()
            .text_color(theme.fg)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close(cx)))
            .on_action(cx.listener(|this, _: &CloseFind, _, cx| this.close(cx)))
            .on_action(cx.listener(|this, _: &PickerUp, _, cx| {
                this.selected = this.selected.saturating_sub(1);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &PickerDown, _, cx| {
                let last = this.choices(cx).len().saturating_sub(1);
                this.selected = (this.selected + 1).min(last);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &PickerConfirm, _, cx| this.confirm(cx)))
            .child(self.filter.clone())
            .child(
                div()
                    .id("branch-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(name: &str, remote: bool, current: bool, time: i64) -> BranchInfo {
        BranchInfo {
            name: name.into(),
            remote,
            current,
            upstream: None,
            time,
        }
    }

    use crate::testing::{fixture, git, init_theme, settle};
    use gpui::TestAppContext;

    #[gpui::test]
    async fn create_checkout_rename_and_delete(cx: &mut TestAppContext) {
        let dir = fixture("picker");
        git(&dir, &["stash", "-q", "-u"]);
        init_theme(cx);
        let root = dir.clone();
        let model = cx.new(|cx| GitModel::new(root, cx));
        settle(cx);
        let branch = |cx: &mut TestAppContext| model.read_with(cx, |m, _| m.head.branch.clone());
        assert_eq!(branch(cx), Some("main".into()));
        {
            let m = model.clone();
            let (picker, vcx) = cx.add_window_view(|window, cx| BranchPicker::new(m, window, cx));
            let vcx = &mut vcx.clone();
            vcx.run_until_parked();
            // typing a new name offers to create it
            picker.update(vcx, |p, cx| {
                p.filter.update(cx, |f, cx| f.set_text("feature/x", cx))
            });
            vcx.run_until_parked();
            let first = picker.read_with(vcx, |p, cx| p.choices(cx).first().cloned());
            assert_eq!(first, Some(Choice::Create("feature/x".into())));
            picker.update(vcx, |p, cx| p.confirm(cx));
        }
        settle(cx);
        assert_eq!(branch(cx), Some("feature/x".into()));

        // checkout back, a second picker lists both
        git::checkout(&dir, "main", false).unwrap();
        model.update(cx, |m, cx| m.refresh(cx));
        settle(cx);
        {
            let m = model.clone();
            let (picker, vcx) = cx.add_window_view(|window, cx| BranchPicker::new(m, window, cx));
            let vcx = &mut vcx.clone();
            vcx.run_until_parked();
            let names = picker.read_with(vcx, |p, cx| {
                p.choices(cx)
                    .into_iter()
                    .filter_map(|c| match c {
                        Choice::Branch(b) => Some(b.name),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            });
            assert_eq!(names[0], "main");
            assert!(names.contains(&"feature/x".to_string()));
            picker.update(vcx, |p, cx| p.start_rename("feature/x".into(), cx));
            picker.update(vcx, |p, cx| {
                p.filter.update(cx, |f, cx| f.set_text("feature/y", cx))
            });
            picker.update(vcx, |p, cx| p.confirm(cx));
        }
        settle(cx);
        let all = git(&dir, &["branch", "--format=%(refname:short)"]);
        assert!(all.contains("feature/y") && !all.contains("feature/x"));

        // an unmerged branch is refused with git's text, then removed by force
        git(&dir, &["checkout", "-q", "feature/y"]);
        std::fs::write(dir.join("extra.txt"), "x").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "work"]);
        git(&dir, &["checkout", "-q", "main"]);
        let err = git::delete_branch(&dir, "feature/y", false).unwrap_err();
        assert!(err.contains("not fully merged"));
        git::delete_branch(&dir, "feature/y", true).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fuzzy_is_a_case_insensitive_subsequence() {
        assert!(fuzzy_match("fx", "feature/fix"));
        assert!(fuzzy_match("MAIN", "main"));
        assert!(fuzzy_match("", "anything"));
        assert!(!fuzzy_match("xf", "feature/fix"));
    }

    #[test]
    fn orders_current_then_recent_and_hides_tracked_remotes() {
        let all = vec![
            branch("old", false, false, 10),
            branch("main", false, true, 5),
            branch("new", false, false, 50),
            branch("origin/new", true, false, 50),
            branch("origin/other", true, false, 70),
        ];
        let names: Vec<String> = visible_branches(&all, "")
            .into_iter()
            .map(|b| b.name)
            .collect();
        assert_eq!(names, ["main", "new", "old", "origin/other"]);
        let names: Vec<String> = visible_branches(&all, "ot")
            .into_iter()
            .map(|b| b.name)
            .collect();
        assert_eq!(names, ["origin/other"]);
    }
}
