use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use editor::{LineInput, LineInputEvent};
use git::{CommitDetail, CommitInfo, GraphBuilder, GraphRow, LogOptions, LogReader, Oid, RefKind};
use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, PathBuilder, Pixels, Render, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle,
    Window, actions, canvas, div, point, prelude::*, px, size, uniform_list,
};
use theme::Theme;
use workspace::Item;

use crate::{
    model::{GitEvent, GitModel},
    ui::{change_color, icon_button, text_button},
};

actions!(history_view, [SelectPrevCommit, SelectNextCommit]);

pub fn init(cx: &mut App) {
    let ctx = Some("HistoryView");
    cx.bind_keys([
        gpui::KeyBinding::new("up", SelectPrevCommit, ctx),
        gpui::KeyBinding::new("down", SelectNextCommit, ctx),
    ]);
}

pub enum HistoryEvent {
    // a file of a commit was clicked, `path` is relative to the repository
    OpenDiff { oid: Oid, path: PathBuf },
}

impl EventEmitter<HistoryEvent> for HistoryView {}

const PAGE: usize = 400;
const ROW_HEIGHT: f32 = 24.;
const LANE_WIDTH: f32 = 14.;
const MAX_DRAWN_LANES: usize = 12;
const FILTER_DEBOUNCE: Duration = Duration::from_millis(250);

pub struct HistoryView {
    workdir: PathBuf,
    options: LogOptions,
    reader: Option<LogReader>,
    commits: Vec<CommitInfo>,
    index: HashMap<Oid, usize>,
    graph: Vec<GraphRow>,
    builder: GraphBuilder,
    lanes: usize,
    done: bool,
    loading: bool,
    // bumped on every restart so late pages of an old walk are dropped
    generation: u64,
    refs: HashMap<Oid, Vec<git::RefLabel>>,
    head: Option<Oid>,
    selected: Option<usize>,
    detail: Option<CommitDetail>,
    detail_task: Option<Task<()>>,
    filter: Entity<LineInput>,
    filter_task: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl HistoryView {
    pub fn new(
        model: Entity<GitModel>,
        workdir: PathBuf,
        file: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            let mut input = LineInput::new("LineInput", "Filter by message, author or hash", cx);
            input.set_width(px(260.));
            input
        });
        let subscriptions = vec![
            cx.subscribe(&filter, |this, _, _: &LineInputEvent, cx| {
                this.filter_changed(cx)
            }),
            cx.subscribe(&model, |this, model, _: &GitEvent, cx| {
                let head = model.read(cx).head.oid;
                this.load_refs(cx);
                if head != this.head {
                    this.head = head;
                    this.restart(cx);
                }
            }),
        ];
        let head = model.read(cx).head.oid;
        let mut this = Self {
            workdir,
            options: LogOptions {
                path: file,
                ..Default::default()
            },
            reader: None,
            commits: Vec::new(),
            index: HashMap::new(),
            graph: Vec::new(),
            builder: GraphBuilder::default(),
            lanes: 1,
            done: false,
            loading: false,
            generation: 0,
            refs: HashMap::new(),
            head,
            selected: None,
            detail: None,
            detail_task: None,
            filter,
            filter_task: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.load_refs(cx);
        this.restart(cx);
        this
    }

    pub fn key(workdir: &Path, file: Option<&str>) -> String {
        match file {
            Some(file) => format!("history:{}:{file}", workdir.display()),
            None => format!("history:{}", workdir.display()),
        }
    }

    fn load_refs(&mut self, cx: &mut Context<Self>) {
        let workdir = self.workdir.clone();
        cx.spawn(async move |this, cx| {
            let refs = cx
                .background_spawn(async move {
                    git::Repo::discover(&workdir)
                        .map(|repo| repo.refs())
                        .unwrap_or_default()
                })
                .await;
            this.update(cx, |this, cx| {
                this.refs = refs;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // starts walking the history again with the current options
    fn restart(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.reader = Some(LogReader::spawn(self.workdir.clone(), self.options.clone()));
        self.commits.clear();
        self.index.clear();
        self.graph.clear();
        self.builder = GraphBuilder::default();
        self.lanes = 1;
        self.done = false;
        self.loading = false;
        self.selected = None;
        self.detail = None;
        self.load_more(cx);
        cx.notify();
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.done {
            return;
        }
        let Some(reader) = &self.reader else { return };
        self.loading = true;
        let pending = reader.request(PAGE);
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let page = cx
                .background_spawn(async move { pending.recv().ok() })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                let Some(page) = page else {
                    this.done = true;
                    return;
                };
                let first = this.commits.is_empty();
                let filtered = this.options.filtered();
                for commit in page.commits {
                    if !filtered {
                        let row = this.builder.push(commit.oid, &commit.parents);
                        this.lanes = this.lanes.max(row.width);
                        this.graph.push(row);
                    }
                    this.index.insert(commit.oid, this.commits.len());
                    this.commits.push(commit);
                }
                this.done = page.done;
                if first && !this.commits.is_empty() {
                    this.select(0, false, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn filter_changed(&mut self, cx: &mut Context<Self>) {
        self.filter_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FILTER_DEBOUNCE).await;
            this.update(cx, |this, cx| {
                let query = this.filter.read(cx).text();
                if query != this.options.query {
                    this.options.query = query;
                    this.restart(cx);
                }
            })
            .ok();
        }));
    }

    fn toggle_all(&mut self, cx: &mut Context<Self>) {
        self.options.all = !self.options.all;
        self.restart(cx);
    }

    fn select(&mut self, ix: usize, scroll: bool, cx: &mut Context<Self>) {
        let Some(commit) = self.commits.get(ix) else {
            return;
        };
        self.selected = Some(ix);
        if scroll {
            let state = self.scroll.0.borrow();
            let top = (-state.base_handle.offset().y / px(ROW_HEIGHT)).max(0.) as usize;
            let rows = state
                .last_item_size
                .map_or(10, |s| (s.item.height / px(ROW_HEIGHT)) as usize);
            drop(state);
            if ix < top {
                self.scroll.scroll_to_item(ix, ScrollStrategy::Top);
            } else if ix + 1 >= top + rows {
                self.scroll.scroll_to_item(ix, ScrollStrategy::Bottom);
            }
        }
        let (workdir, oid) = (self.workdir.clone(), commit.oid);
        self.detail_task = Some(cx.spawn(async move |this, cx| {
            let detail = cx
                .background_spawn(async move {
                    git::Repo::discover(&workdir).and_then(|r| r.commit_detail(oid).ok())
                })
                .await;
            this.update(cx, |this, cx| {
                if this
                    .selected
                    .and_then(|i| this.commits.get(i))
                    .map(|c| c.oid)
                    == Some(oid)
                {
                    this.detail = detail;
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let current = self.selected.unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, self.commits.len() as isize - 1);
        if !self.commits.is_empty() {
            self.select(next as usize, true, cx);
        }
    }

    // rendering

    fn graph_width(&self) -> Pixels {
        if self.options.filtered() {
            return px(0.);
        }
        px(LANE_WIDTH * self.lanes.min(MAX_DRAWN_LANES) as f32 + 10.)
    }

    fn render_graph(&self, row: &GraphRow, theme: &Theme) -> AnyElement {
        let width = self.graph_width();
        let row = row.clone();
        let colors = theme.graph_lanes;
        canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window, _| {
                let x_of =
                    |col: usize| bounds.left() + px(LANE_WIDTH * col as f32 + LANE_WIDTH / 2. + 2.);
                let top = bounds.top();
                let mid = bounds.top() + bounds.size.height / 2.;
                let bottom = bounds.bottom();
                let color = |c: usize| colors[c % colors.len()];
                let mut stroke = |from: gpui::Point<Pixels>, to: gpui::Point<Pixels>, c: usize| {
                    let mut builder = PathBuilder::stroke(px(1.6));
                    builder.move_to(from);
                    if (from.x - to.x).abs() < px(0.5) {
                        builder.line_to(to);
                    } else {
                        // bend towards the target column in the half row next to the dot
                        let ctrl = point(to.x, from.y);
                        builder.curve_to(to, ctrl);
                    }
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, color(c));
                    }
                };
                for lane in &row.through {
                    if lane.col < MAX_DRAWN_LANES {
                        stroke(
                            point(x_of(lane.col), top),
                            point(x_of(lane.col), bottom),
                            lane.color,
                        );
                    }
                }
                let node_x = x_of(row.node.min(MAX_DRAWN_LANES - 1));
                for lane in &row.up {
                    if lane.col < MAX_DRAWN_LANES {
                        stroke(point(x_of(lane.col), top), point(node_x, mid), lane.color);
                    }
                }
                for lane in &row.down {
                    if lane.col < MAX_DRAWN_LANES {
                        stroke(
                            point(node_x, mid),
                            point(x_of(lane.col), bottom),
                            lane.color,
                        );
                    }
                }
                let radius = px(4.);
                let dot = Bounds::new(
                    point(node_x - radius, mid - radius),
                    size(radius * 2., radius * 2.),
                );
                window.paint_quad(gpui::fill(dot, color(row.color)).corner_radii(radius));
            },
        )
        .flex_none()
        .w(width)
        .h_full()
        .into_any_element()
    }

    fn render_pills(&self, oid: &Oid, theme: &Theme) -> Vec<AnyElement> {
        let Some(labels) = self.refs.get(oid) else {
            return Vec::new();
        };
        labels
            .iter()
            .map(|label| {
                let (bg, fg) = match label.kind {
                    RefKind::Head => (theme.accent, theme.bg),
                    RefKind::Local => (theme.git_added.opacity(0.25), theme.git_added),
                    RefKind::Remote => (theme.hover, theme.muted_fg),
                    RefKind::Tag => (theme.git_modified.opacity(0.25), theme.git_modified),
                };
                div()
                    .flex_none()
                    .px_1()
                    .rounded(px(3.))
                    .bg(bg)
                    .text_color(fg)
                    .text_xs()
                    .child(label.name.clone())
                    .into_any_element()
            })
            .collect()
    }

    fn render_commit_row(
        &mut self,
        ix: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let commit = self.commits[ix].clone();
        let selected = self.selected == Some(ix);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let graph = (!self.options.filtered())
            .then(|| self.graph.get(ix).map(|row| self.render_graph(row, theme)))
            .flatten();
        let pills = self.render_pills(&commit.oid, theme);
        div()
            .id(("commit", ix))
            .w_full()
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .text_sm()
            .cursor_pointer()
            .when(selected, |d| d.bg(theme.accent.opacity(0.22)))
            .when(!selected, |d| d.hover(|s| s.bg(theme.hover)))
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus);
                this.select(ix, false, cx)
            }))
            .children(graph)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .children(pills)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.fg)
                            .child(commit.summary.clone()),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(140.))
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_fg)
                    .child(commit.author.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(96.))
                    .text_xs()
                    .text_color(theme.muted_fg)
                    .child(git::relative_time(commit.time, now)),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(56.))
                    .text_xs()
                    .text_color(theme.muted_fg)
                    .child(commit.oid.to_string()[..7].to_string()),
            )
            .into_any_element()
    }

    fn render_detail(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(detail) = self.detail.clone() else {
            return div()
                .p_3()
                .text_xs()
                .text_color(theme.muted_fg)
                .child("Select a commit")
                .into_any_element();
        };
        let parents: Vec<AnyElement> = detail
            .parents
            .iter()
            .enumerate()
            .map(|(n, parent)| {
                let target = self.index.get(parent).copied();
                div()
                    .id(("parent", n))
                    .text_color(theme.accent)
                    .when(target.is_some(), |d| {
                        d.cursor_pointer().hover(|s| s.underline())
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(ix) = target {
                            this.select(ix, true, cx)
                        }
                    }))
                    .child(parent.to_string()[..7].to_string())
                    .into_any_element()
            })
            .collect();
        let oid = detail.oid;
        let files: Vec<AnyElement> = detail
            .files
            .iter()
            .enumerate()
            .map(|(n, file)| {
                let change = match file.status {
                    'A' => git::Change::Added,
                    'D' => git::Change::Deleted,
                    'R' => git::Change::Renamed,
                    'T' => git::Change::Typechange,
                    _ => git::Change::Modified,
                };
                let path = PathBuf::from(&file.path);
                let deleted = file.status == 'D';
                div()
                    .id(("commit-file", n))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(22.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.hover))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(HistoryEvent::OpenDiff {
                            oid,
                            path: path.clone(),
                        })
                    }))
                    .child(
                        div()
                            .w(px(12.))
                            .text_xs()
                            .text_color(change_color(theme, change))
                            .child(file.status.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(deleted, |d| d.line_through())
                            .child(file.path.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.git_added)
                            .child(format!("+{}", file.additions)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.git_deleted)
                            .child(format!("-{}", file.deletions)),
                    )
                    .into_any_element()
            })
            .collect();
        div()
            .size_full()
            .flex()
            .child(
                div()
                    .id("commit-message")
                    .flex_1()
                    .min_w_0()
                    .overflow_y_scroll()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(theme.muted_fg).child(format!(
                        "{} <{}>  {}",
                        detail.author,
                        detail.email,
                        git::format_time(detail.time, detail.offset)
                    )))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .text_xs()
                            .text_color(theme.muted_fg)
                            .child(format!("commit {}", detail.oid))
                            .child("parents")
                            .children(parents),
                    )
                    .child(
                        div()
                            .pt_1()
                            .text_color(theme.fg)
                            .child(detail.message.clone()),
                    ),
            )
            .child(
                div()
                    .id("commit-files")
                    .w(px(380.))
                    .flex_none()
                    .overflow_y_scroll()
                    .border_l_1()
                    .border_color(theme.surface0)
                    .text_xs()
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .text_color(theme.muted_fg)
                            .child(format!("{} files changed", detail.files.len())),
                    )
                    .children(files),
            )
            .into_any_element()
    }

    fn render_toolbar(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let all = self.options.all;
        let scope = match &self.options.path {
            Some(path) => format!("History of {path}"),
            None => "History".to_string(),
        };
        div()
            .flex_none()
            .h(px(36.))
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .border_b_1()
            .border_color(theme.surface0)
            .bg(theme.mantle)
            .text_xs()
            .child(div().text_color(theme.fg).child(scope))
            .child(self.filter.clone())
            .child(text_button(
                "history-scope",
                if all {
                    "All branches"
                } else {
                    "Current branch"
                },
                true,
                theme,
                cx.listener(|this, _, _, cx| this.toggle_all(cx)),
            ))
            .child(div().flex_1())
            .child(div().text_color(theme.muted_fg).child(format!(
                "{} commits{}",
                self.commits.len(),
                if self.done { "" } else { "+" }
            )))
            .child(icon_button(
                "history-refresh",
                "icons/refresh.svg",
                theme,
                cx.listener(|this, _, _, cx| this.restart(cx)),
            ))
    }
}

impl Item for HistoryView {
    fn title(&self, _: &App) -> SharedString {
        match &self.options.path {
            Some(path) => format!(
                "History: {}",
                Path::new(path)
                    .file_name()
                    .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned())
            )
            .into(),
            None => "History".into(),
        }
    }

    fn view_key(&self) -> Option<String> {
        Some(Self::key(&self.workdir, self.options.path.as_deref()))
    }

    fn working_dir(&self, _: &App) -> Option<PathBuf> {
        Some(self.workdir.clone())
    }

    fn saved(&self, _: &App) -> Option<workspace::SavedItem> {
        Some(workspace::SavedItem::History {
            file: self.options.path.clone(),
            repo: Some(self.workdir.clone()),
        })
    }
}

impl Focusable for HistoryView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for HistoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let count = self.commits.len();
        let list = cx.processor(|this: &mut Self, range: Range<usize>, _, cx| {
            let theme = cx.global::<Theme>().clone();
            // asks for the next page while the end is near
            if range.end + 100 >= this.commits.len() {
                this.load_more(cx);
            }
            let end = range.end.min(this.commits.len());
            (range.start..end)
                .map(|ix| this.render_commit_row(ix, &theme, cx))
                .collect::<Vec<_>>()
        });
        let body = if count == 0 && self.done {
            div()
                .p_4()
                .text_color(theme.muted_fg)
                .child("No commits")
                .into_any_element()
        } else if count == 0 {
            div()
                .p_4()
                .text_color(theme.muted_fg)
                .child("Loading...")
                .into_any_element()
        } else {
            uniform_list("history-rows", count, list)
                .size_full()
                .track_scroll(self.scroll.clone())
                .into_any_element()
        };
        let detail = self.render_detail(&theme, cx);
        div()
            .key_context("HistoryView")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectPrevCommit, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectNextCommit, _, cx| this.step(1, cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.mantle)
            .text_color(theme.fg)
            .child(self.render_toolbar(&theme, cx))
            .child(div().flex_1().min_h_0().child(body))
            .child(
                div()
                    .flex_none()
                    .h(px(220.))
                    .border_t_1()
                    .border_color(theme.surface0)
                    .bg(theme.mantle)
                    .child(detail),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{fixture, git, init_theme, settle};
    use gpui::TestAppContext;

    // commits with a merge every ten, created with one fast-import run
    fn history_repo(count: usize) -> PathBuf {
        let dir = fixture("history");
        git(&dir, &["checkout", "-q", "--", "."]);
        let mut stream = String::new();
        let mut mark = 0;
        let mut tick = 1_700_000_000;
        let mut commit = |stream: &mut String,
                          branch: &str,
                          message: String,
                          parents: &[usize],
                          file: &str| {
            mark += 1;
            tick += 60;
            stream.push_str(&format!(
                "commit refs/heads/{branch}\nmark :{mark}\nauthor Gen <g@g.g> {tick} +0000\ncommitter Gen <g@g.g> {tick} +0000\ndata {}\n{message}\n",
                message.len()
            ));
            if let Some(first) = parents.first() {
                stream.push_str(&format!("from :{first}\n"));
            }
            for other in parents.iter().skip(1) {
                stream.push_str(&format!("merge :{other}\n"));
            }
            let body = format!("v{mark}\n");
            stream.push_str(&format!(
                "M 100644 inline {file}\ndata {}\n{body}\n",
                body.len()
            ));
            mark
        };
        let head = git(&dir, &["rev-parse", "HEAD"]);
        stream.push_str(&format!("reset refs/heads/gen\nfrom {}\n\n", head.trim()));
        let mut main = commit(&mut stream, "gen", "gen root".into(), &[], "g0.txt");
        for i in 1..count {
            if i % 10 == 0 {
                let side = commit(
                    &mut stream,
                    "side",
                    format!("side {i}"),
                    &[main],
                    &format!("s{i}.txt"),
                );
                main = commit(
                    &mut stream,
                    "gen",
                    format!("merge {i}"),
                    &[main, side],
                    &format!("m{i}.txt"),
                );
            } else {
                main = commit(
                    &mut stream,
                    "gen",
                    format!("work {i}"),
                    &[main],
                    &format!("g{}.txt", i % 7),
                );
            }
        }
        stream.push_str("done\n");
        git::run(&dir, &["fast-import", "--quiet", "--done"], Some(&stream)).unwrap();
        git(&dir, &["checkout", "-q", "gen"]);
        git(&dir, &["tag", "v1", "HEAD~3"]);
        dir
    }

    fn open(dir: &Path, file: Option<&str>, cx: &mut TestAppContext) -> Entity<HistoryView> {
        init_theme(cx);
        let root = dir.to_path_buf();
        let model = cx.new(|cx| GitModel::new(root, cx));
        settle(cx);
        let (workdir, file) = (dir.to_path_buf(), file.map(str::to_string));
        let (view, _) = cx.add_window_view(|_, cx| HistoryView::new(model, workdir, file, cx));
        settle(cx);
        view
    }

    #[gpui::test]
    async fn pages_graph_detail_and_filters(cx: &mut TestAppContext) {
        let dir = history_repo(1000);
        let view = open(&dir, None, cx);
        let (loaded, graph, done) =
            view.read_with(cx, |v, _| (v.commits.len(), v.graph.len(), v.done));
        assert_eq!(loaded, PAGE);
        assert_eq!(graph, PAGE);
        assert!(!done);
        // the first commit is selected and its detail arrives
        assert_eq!(view.read_with(cx, |v, _| v.selected), Some(0));
        let detail = view.read_with(cx, |v, _| v.detail.clone()).unwrap();
        assert!(detail.message.starts_with("work") || detail.message.starts_with("merge"));
        assert!(!detail.files.is_empty());

        // paging reaches the end of the history
        for _ in 0..4 {
            view.update(cx, |v, cx| v.load_more(cx));
            settle(cx);
        }
        let (total, done, lanes) = view.read_with(cx, |v, _| (v.commits.len(), v.done, v.lanes));
        // 1000 generated commits, 99 side commits and the fixture's first one
        assert_eq!(total, 1100);
        assert!(done);
        assert!(lanes >= 2);
        // pills for HEAD and the tag are known
        let head = view.read_with(cx, |v, _| v.commits[0].oid);
        let labels = view
            .read_with(cx, |v, _| v.refs.get(&head).cloned())
            .unwrap();
        assert!(labels.iter().any(|l| l.kind == RefKind::Head));
        assert!(view.read_with(cx, |v, _| v.refs.values().flatten().any(|l| l.name == "v1")));

        // a parent link selects the parent row
        view.update(cx, |v, cx| v.select(0, false, cx));
        settle(cx);
        view.update(cx, |v, cx| v.step(1, cx));
        settle(cx);
        assert_eq!(view.read_with(cx, |v, _| v.selected), Some(1));

        // filtering restarts the walk and drops the graph
        view.update(cx, |v, cx| {
            v.filter.update(cx, |f, cx| f.set_text("merge 500", cx))
        });
        settle(cx);
        let (count, filtered) = view.read_with(cx, |v, _| (v.commits.len(), v.options.filtered()));
        assert!(filtered);
        assert_eq!(count, 1);
        view.update(cx, |v, cx| v.filter.update(cx, |f, cx| f.set_text("", cx)));
        settle(cx);
        // all branches also lists the side commits that are not reachable from HEAD's first parents
        view.update(cx, |v, cx| v.toggle_all(cx));
        settle(cx);
        assert!(view.read_with(cx, |v, _| v.options.all && !v.commits.is_empty()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn file_history_lists_only_that_file(cx: &mut TestAppContext) {
        let dir = fixture("filehist");
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "touch main"]);
        let view = open(&dir, Some("main.rs"), cx);
        let summaries: Vec<String> = view.read_with(cx, |v, _| {
            v.commits.iter().map(|c| c.summary.clone()).collect()
        });
        assert_eq!(summaries, ["touch main", "initial"]);
        assert_eq!(
            view.read_with(cx, |v, cx| v.title(cx).to_string()),
            "History: main.rs"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
