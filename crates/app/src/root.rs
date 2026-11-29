use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc::Sender,
    time::Duration,
};

use editor::{
    Editor, LspEvent, LspStore, NavigateBack, NavigateForward, PickerItem, PickerSource,
    PickerSpec, ServerState, Severity, ShowDiagnostics, Target, ToggleVimMode, VimCheatSheet,
    VimRequest, WorkspaceSymbols,
};
use files::{FilesEvent, FilesPanel};
use git::DiffMode;
use git_ui::{
    BranchPicker, DiffView, GitEvent, GitModel, GitPanel, GitPanelEvent, HistoryEvent, HistoryView,
    PickerEvent,
};
use gpui::{
    AnimationExt, AnyView, Context, Entity, FocusHandle, Focusable, Hsla, InteractiveElement,
    IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, PathPromptOptions,
    Pixels, Render, StatefulInteractiveElement, Styled, Subscription, Window, WindowControlArea,
    div, prelude::*, px,
};
use ipc::{Mode, PathSpec, Request, Response};
use search_ui::{
    FileIndexModel, Finder, FinderEvent, GoToLine, GotoEvent, ListPicker, ListPickerEvent, Palette,
    PaletteEvent, SearchEvent, SearchPanel, ThemePicker, ThemePickerEvent,
};
use terminal::{OpenPath, Terminal};
use theme::{Config, SidebarPosition, Theme};
use workspace::SavedItem;
use workspace::{
    Axis, DropZone, ItemFactory, ItemHandle, Open, PaneId, PathTints, Workspace, WorkspaceEvent,
};

use crate::{
    CommandPalette, FileHistory, FindFiles, FindInFiles, FocusFiles, FocusGit,
    GoToLine as GoToLineAction, IpcMessage, NewTerminal, NewTerminalTab, OpenConfigFile, OpenFile,
    OpenFolder, OpenKeymapFile, OpenSettings, Quit, SelectTheme, ShowHistory, ToggleSidebar,
    ToggleSidebarPosition, keymap, reload,
    session::{self, Session},
    settings::{SettingsEvent, SettingsView},
    state::{self, MAX_SIDEBAR, MIN_SIDEBAR},
};

mod runner;

const TITLEBAR_HEIGHT: f32 = 36.;
const STATUSBAR_HEIGHT: f32 = 24.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Files,
    Search,
    Git,
    Tests,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OverlayKind {
    Finder,
    Palette,
    Goto,
    List,
    Theme,
}

// the floating picker on top of the window, with where the focus goes back to
struct Overlay {
    kind: OverlayKind,
    view: AnyView,
    restore: Option<FocusHandle>,
    _subscription: Subscription,
}

pub struct Root {
    workspace: Entity<Workspace>,
    // the root of this window, shown in the sidebar
    folder: Option<PathBuf>,
    panel: Option<Entity<FilesPanel>>,
    _panel_subscription: Option<Subscription>,
    git: Option<Entity<GitModel>>,
    git_panel: Option<Entity<GitPanel>>,
    picker: Option<Entity<BranchPicker>>,
    sidebar_tab: SidebarTab,
    index: Option<Entity<FileIndexModel>>,
    search: Option<Entity<SearchPanel>>,
    _search_subscription: Option<Subscription>,
    overlay: Option<Overlay>,
    recent_files: Vec<PathBuf>,
    recent_commands: Vec<String>,
    _git_subscriptions: Vec<Subscription>,
    sidebar_width: Pixels,
    sidebar_visible: bool,
    sidebar_position: SidebarPosition,
    resizing: bool,
    // last file the sidebar followed, so it only moves when the focus changes files
    followed: Option<PathBuf>,
    lsp: Option<Entity<LspStore>>,
    // language server messages shown above the status bar, dismissable
    lsp_notices: Vec<(String, bool)>,
    nav_back: Vec<Target>,
    nav_forward: Vec<Target>,
    // the theme to bring back when the picker is closed without choosing
    preview_original: Option<Theme>,
    // the sidebar side of the config last seen, to notice edits of it
    config_sidebar: SidebarPosition,
    // last session written or scheduled, and the pending write
    last_session: Option<Session>,
    session_task: Option<gpui::Task<()>>,
    runner: runner::RunnerState,
    _subscriptions: Vec<Subscription>,
}

impl Root {
    pub fn new(
        folder: Option<PathBuf>,
        files: Vec<PathSpec>,
        factory: ItemFactory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let workspace = cx.new(|cx| Workspace::new(Rc::clone(&factory), window, cx));
        let closing = workspace.clone();
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |root, cx| root.save_session_now(cx)).ok();
            closing.update(cx, |ws, cx| ws.request_window_close(window, cx))
        });
        let saved = state::current(cx);
        let lsp = LspStore::try_global(cx);
        let mut subscriptions = vec![
            cx.observe(&workspace, |this, _, cx| {
                this.follow_active_file(cx);
                this.schedule_session(cx);
                cx.notify();
            }),
            cx.observe_global::<Config>(Self::config_changed),
            cx.observe_global::<Theme>(|this, cx| {
                this.rebuild_tints(cx);
                cx.notify();
            }),
            cx.subscribe_in(
                &workspace,
                window,
                |this, _, event: &WorkspaceEvent, window, cx| match event {
                    WorkspaceEvent::OpenPaths { paths, pane, zone } => {
                        this.open_dropped(paths, *pane, *zone, window, cx)
                    }
                    WorkspaceEvent::SplitTerminal(axis) => {
                        this.new_terminal(None, Some(*axis), window, cx)
                    }
                    WorkspaceEvent::TabMenu(item) => this.tab_menu(*item, window, cx),
                },
            ),
            // the git status may have changed while the window was in the background
            cx.observe_window_activation(window, |this, window, cx| {
                let active = window.is_window_active();
                if let Some(git) = &this.git {
                    git.update(cx, |git, cx| {
                        git.window_active = active;
                        if active {
                            git.refresh(cx);
                        }
                    });
                }
                if active && let Some(panel) = &this.panel {
                    panel.update(cx, |panel, cx| panel.refresh_status(cx));
                }
            }),
        ];

        if let Some(store) = &lsp {
            subscriptions.push(cx.subscribe_in(store, window, Self::on_lsp_event));
        }
        let bus = editor::run_bus(cx);
        subscriptions.push(cx.subscribe_in(&bus, window, Self::on_run_request));
        let vim_bus = editor::vim_bus(cx);
        subscriptions.push(cx.subscribe_in(&vim_bus, window, Self::on_vim_request));
        if let Some(hub) = reload::hub(cx) {
            subscriptions.push(cx.observe(&hub, |_, _, cx| cx.notify()));
        }
        let mut this = Self {
            workspace,
            folder: None,
            panel: None,
            _panel_subscription: None,
            git: None,
            git_panel: None,
            picker: None,
            sidebar_tab: SidebarTab::Files,
            index: None,
            search: None,
            _search_subscription: None,
            overlay: None,
            recent_files: saved.recent_files.clone(),
            recent_commands: saved.recent_commands.clone(),
            _git_subscriptions: Vec::new(),
            sidebar_width: px(saved.sidebar_width),
            sidebar_visible: saved.sidebar_visible,
            sidebar_position: state::sidebar_position(
                &saved,
                cx.try_global::<Config>()
                    .map_or(SidebarPosition::Left, |c| c.sidebar_position),
            ),
            resizing: false,
            followed: None,
            lsp,
            lsp_notices: Vec::new(),
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            preview_original: None,
            config_sidebar: cx
                .try_global::<Config>()
                .map_or(SidebarPosition::Left, |c| c.sidebar_position),
            last_session: None,
            session_task: None,
            runner: runner::RunnerState::default(),
            _subscriptions: subscriptions,
        };
        if let Some(folder) = folder {
            this.set_root(folder, window, cx);
        }
        if let Err(err) = this.open_files(&files, Mode::Tab, None, None, window, cx) {
            eprintln!("{err}");
        }
        this
    }

    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    pub fn has_origin(&self, origin: u64, cx: &gpui::App) -> bool {
        self.workspace.read(cx).has_origin(origin, cx)
    }

    // makes `folder` the root of this window and rebuilds the sidebar
    pub fn set_root(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let folder = std::fs::canonicalize(&folder).unwrap_or(folder);
        if self.folder.as_deref() == Some(folder.as_path()) {
            return;
        }
        let saved = state::current(cx);
        let width = self.sidebar_width;
        let panel = cx.new(|cx| FilesPanel::new(folder.clone(), saved.hide_ignored, width, cx));
        let subscription = cx.subscribe_in(&panel, window, Self::on_files_event);
        self.panel = Some(panel);
        self._panel_subscription = Some(subscription);
        self.set_git(folder.clone(), window, cx);
        self.index = Some(cx.new(|cx| FileIndexModel::new(folder.clone(), cx)));
        let search = cx.new(|cx| SearchPanel::new(folder.clone(), width, cx));
        self._search_subscription = Some(cx.subscribe_in(&search, window, Self::on_search_event));
        self.search = Some(search);
        self.overlay = None;
        self.folder = Some(folder.clone());
        self.setup_runner(&folder, window, cx);
        self.workspace
            .update(cx, |ws, cx| ws.set_has_root(true, cx));
        if let Some(store) = &self.lsp {
            let root = folder.clone();
            store.update(cx, |store, cx| store.set_root(root, cx));
        }
        self.followed = None;
        state::update(cx, |state| state.last_root = Some(folder.clone()));
        self.restore_session(&folder, window, cx);
        self.follow_active_file(cx);
        cx.notify();
    }

    // a model, a panel and the event wiring for the repository around the root
    fn set_git(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let model = cx.new(|cx| GitModel::new(folder, cx));
        let active = window.is_window_active();
        model.update(cx, |m, _| m.window_active = active);
        let panel = cx.new(|cx| GitPanel::new(model.clone(), cx));
        self._git_subscriptions = vec![
            cx.subscribe_in(&panel, window, Self::on_git_panel_event),
            cx.subscribe(&model, |_, _, event: &GitEvent, cx| match event {
                // open editors compare themselves against the new index
                GitEvent::Changed => editor::git_changed(cx),
            }),
            cx.observe(&model, |_, _, cx| cx.notify()),
        ];
        self.git = Some(model);
        self.git_panel = Some(panel);
        self.picker = None;
    }

    fn on_git_panel_event(
        &mut self,
        _: &Entity<GitPanel>,
        event: &GitPanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            GitPanelEvent::OpenDiff { path, mode } => {
                self.open_diff(path.clone(), *mode, window, cx)
            }
            GitPanelEvent::OpenFile(path) => {
                self.open_path(path, Open::Tab, None, true, window, cx)
            }
            GitPanelEvent::ShowHistory(file) => self.open_history(file.clone(), window, cx),
        }
    }

    fn open_diff(
        &mut self,
        path: PathBuf,
        mode: DiffMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = DiffView::key(&path, mode);
        if self
            .workspace
            .update(cx, |ws, cx| ws.focus_key(&key, window, cx))
        {
            return;
        }
        let Some(model) = self.git.clone() else {
            return;
        };
        let view = cx.new(|cx| DiffView::new(model, path, mode, cx));
        self.workspace.update(cx, |ws, cx| {
            ws.open_item(Box::new(view), Open::Tab, true, window, cx)
        });
    }

    // the history of the repository, or of one file (absolute path)
    fn open_history(&mut self, file: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workdir) = self
            .git
            .as_ref()
            .and_then(|m| m.read(cx).workdir().map(Path::to_path_buf))
        else {
            return;
        };
        let rel = file.and_then(|f| {
            f.strip_prefix(&workdir)
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        });
        let key = HistoryView::key(rel.as_deref());
        if self
            .workspace
            .update(cx, |ws, cx| ws.focus_key(&key, window, cx))
        {
            return;
        }
        if let Some(view) = self.history_view(rel, window, cx) {
            self.workspace.update(cx, |ws, cx| {
                ws.open_item(Box::new(view), Open::Tab, true, window, cx)
            });
        }
    }

    // a history view wired to open diffs, `rel` is the file relative to the repository
    fn history_view(
        &mut self,
        rel: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<HistoryView>> {
        let model = self.git.clone()?;
        // a session restore comes before the model has read the repository
        let workdir = match model.read(cx).workdir() {
            Some(workdir) => workdir.to_path_buf(),
            None => git::find_repo_root(self.folder.as_deref()?)?,
        };
        let root = workdir.clone();
        let view = cx.new(|cx| HistoryView::new(model, workdir, rel, cx));
        cx.subscribe_in(
            &view,
            window,
            move |this, _, event: &HistoryEvent, window, cx| match event {
                HistoryEvent::OpenDiff { oid, path } => {
                    this.open_diff(root.join(path), DiffMode::Commit(*oid), window, cx)
                }
            },
        )
        .detach();
        Some(view)
    }

    fn show_history(&mut self, _: &ShowHistory, window: &mut Window, cx: &mut Context<Self>) {
        self.open_history(None, window, cx);
    }

    // history of the file in the focused editor
    fn file_history(&mut self, _: &FileHistory, window: &mut Window, cx: &mut Context<Self>) {
        let path = self
            .workspace
            .read(cx)
            .active_item()
            .and_then(|item| item.path(cx));
        if path.is_some() {
            self.open_history(path, window, cx);
        }
    }

    fn focus_git(&mut self, _: &FocusGit, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = true;
        state::update(cx, |state| state.sidebar_visible = true);
        self.sidebar_tab = SidebarTab::Git;
        self.schedule_session(cx);
        if let Some(panel) = &self.git_panel {
            panel.read(cx).focus_message(window, cx);
        }
        cx.notify();
    }

    fn toggle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.take().is_some() {
            cx.notify();
            return;
        }
        let Some(model) = self.git.clone() else {
            return;
        };
        let picker = cx.new(|cx| BranchPicker::new(model, window, cx));
        cx.subscribe_in(&picker, window, |this, _, _: &PickerEvent, window, cx| {
            this.picker = None;
            let item = this
                .workspace
                .read(cx)
                .active_item()
                .map(|i| i.focus_handle(cx));
            if let Some(handle) = item {
                window.focus(&handle);
            }
            cx.notify();
        })
        .detach();
        self.picker = Some(picker);
        cx.notify();
    }

    fn on_files_event(
        &mut self,
        _: &Entity<FilesPanel>,
        event: &FilesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FilesEvent::Open { path, how } => {
                // a preview leaves the focus in the tree so the arrow keys keep browsing
                self.open_path(path, *how, None, *how != Open::Preview, window, cx)
            }
            FilesEvent::OpenTerminal(dir) => {
                self.new_terminal(Some(dir.clone()), Some(Axis::Horizontal), window, cx)
            }
            FilesEvent::GitChanged => {
                if let Some(git) = &self.git {
                    git.update(cx, |git, cx| git.refresh(cx));
                }
            }
            FilesEvent::History(path) => self.open_history(Some(path.clone()), window, cx),
            FilesEvent::PathsChanged(paths) => {
                self.paths_changed_for_tasks(paths, cx);
                if let Some(store) = &self.lsp {
                    store.update(cx, |store, _| store.paths_changed(paths));
                }
                if let Some(index) = &self.index {
                    index.update(cx, |index, cx| index.paths_changed(paths, cx));
                }
            }
            FilesEvent::HideIgnoredChanged(hide) => {
                state::update(cx, |state| state.hide_ignored = *hide)
            }
            FilesEvent::Leave => {
                let item = self
                    .workspace
                    .read(cx)
                    .active_item()
                    .map(|i| i.focus_handle(cx));
                if let Some(handle) = item {
                    window.focus(&handle);
                }
            }
        }
    }

    // opens a file: focuses the tab showing it, else a new tab or split in the target pane
    // `at` is a 1 based line, column and the length in chars to select there
    fn open_path(
        &mut self,
        path: &Path,
        how: Open,
        at: Option<(usize, usize, usize)>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let keep = how != Open::Preview;
        if how != Open::Split
            && self.workspace.update(cx, |ws, cx| {
                ws.focus_path(&canonical, keep, focus, window, cx)
            })
        {
            if let Some((line, col, len)) = at {
                let item = self
                    .workspace
                    .read(cx)
                    .active_item()
                    .map(|i| i.boxed_clone());
                if let Some(item) = item {
                    item.go_to(line, col, len, true, cx);
                }
            }
            return;
        }
        match Editor::open(path, cx) {
            Ok(editor) => {
                if let Some((line, col, len)) = at {
                    editor.update(cx, |e, cx| e.select_at(line, col, len, true, cx));
                }
                let item: Box<dyn ItemHandle> = Box::new(editor);
                self.workspace
                    .update(cx, |ws, cx| ws.open_item(item, how, focus, window, cx));
            }
            Err(err) => eprintln!("cannot open {}: {err}", path.display()),
        }
    }

    // files dropped on a pane: the first lands where it was dropped, the rest join it as tabs
    fn open_dropped(
        &mut self,
        paths: &[PathBuf],
        pane: PaneId,
        zone: DropZone,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut first = true;
        for path in paths.iter().filter(|p| p.is_file()) {
            match Editor::open(path, cx) {
                Ok(editor) => {
                    self.workspace.update(cx, |ws, cx| {
                        let item: Box<dyn ItemHandle> = Box::new(editor);
                        if first {
                            ws.place_item(pane, zone, item, window, cx)
                        } else {
                            let active = ws.active_pane();
                            ws.place_item(active, DropZone::Center, item, window, cx)
                        }
                    });
                    first = false;
                }
                Err(err) => eprintln!("cannot open {}: {err}", path.display()),
            }
        }
    }

    // reveals the focused editor's file in the tree when it changed
    fn follow_active_file(&mut self, cx: &mut Context<Self>) {
        let active = self
            .workspace
            .read(cx)
            .active_item()
            .and_then(|item| item.path(cx));
        if active == self.followed {
            return;
        }
        self.followed = active.clone();
        if let Some(path) = &active {
            state::push_recent(&mut self.recent_files, path.clone());
            let recent = self.recent_files.clone();
            state::update(cx, |state| state.recent_files = recent);
        }
        let follow = cx
            .try_global::<Config>()
            .is_none_or(|config| config.follow_active_file);
        if let (true, Some(path), Some(panel)) = (follow, active, &self.panel) {
            panel.update(cx, |panel, cx| panel.reveal(&path, cx));
        }
    }

    // config and themes

    // a reload changed the config: the sidebar side follows an edit of it
    fn config_changed(&mut self, cx: &mut Context<Self>) {
        let side = cx.global::<Config>().sidebar_position;
        if side != self.config_sidebar {
            self.config_sidebar = side;
            self.sidebar_position = side;
            state::update(cx, |state| state.sidebar_position = None);
        }
        self.schedule_session(cx);
        cx.notify();
    }

    fn end_theme_preview(&mut self, restore: bool, cx: &mut Context<Self>) {
        if let Some(original) = self.preview_original.take()
            && restore
        {
            cx.set_global(original);
            cx.refresh_windows();
        }
    }

    fn select_theme(&mut self, _: &SelectTheme, window: &mut Window, cx: &mut Context<Self>) {
        let Some(restore) = self.begin_overlay(OverlayKind::Theme, window, cx) else {
            return;
        };
        self.preview_original = Some(cx.global::<Theme>().clone());
        let current = cx.global::<Config>().theme.clone();
        let picker = cx.new(|cx| ThemePicker::new(&current, window, cx));
        let subscription = cx.subscribe_in(
            &picker,
            window,
            |this, _, event: &ThemePickerEvent, window, cx| match event {
                ThemePickerEvent::Preview(name) => {
                    cx.set_global(Theme::by_name(name));
                    cx.refresh_windows();
                }
                ThemePickerEvent::Accept(name) => {
                    // the choice is saved, which loads the same theme through a reload
                    this.preview_original = None;
                    this.close_overlay(window, cx);
                    let setting = theme::Setting::Str(name.clone());
                    if let Err(err) = reload::set_setting(&["theme"], &setting, cx) {
                        this.lsp_notices
                            .push((format!("Cannot save the theme: {err}"), true));
                        cx.notify();
                    }
                }
                ThemePickerEvent::Dismiss => this.close_overlay(window, cx),
            },
        );
        self.show_overlay(OverlayKind::Theme, picker.into(), subscription, restore, cx);
    }

    fn open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .workspace
            .update(cx, |ws, cx| ws.focus_key("settings", window, cx))
        {
            return;
        }
        let view = cx.new(SettingsView::new);
        cx.subscribe_in(
            &view,
            window,
            |this, _, event: &SettingsEvent, window, cx| match event {
                SettingsEvent::OpenConfigFile => this.open_config_file(&OpenConfigFile, window, cx),
                SettingsEvent::SidebarPosition(side) => {
                    this.sidebar_position = *side;
                    state::update(cx, |state| state.sidebar_position = None);
                    cx.notify();
                }
            },
        )
        .detach();
        self.workspace.update(cx, |ws, cx| {
            ws.open_item(Box::new(view), Open::Tab, true, window, cx)
        });
    }

    // opens a file of the config folder, creating it with `content` when missing
    fn open_config_path(
        &mut self,
        path: Option<PathBuf>,
        content: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = path else { return };
        match reload::create_with(&path, content) {
            Ok(()) => self.open_path(&path, Open::Tab, None, true, window, cx),
            Err(err) => {
                self.lsp_notices
                    .push((format!("Cannot create {}: {err}", path.display()), true));
                cx.notify();
            }
        }
    }

    fn open_keymap_file(
        &mut self,
        _: &OpenKeymapFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_config_path(keymap::path(), keymap::TEMPLATE, window, cx);
    }

    fn open_config_file(
        &mut self,
        _: &OpenConfigFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_config_path(Config::path(), "", window, cx);
    }

    // problems of the config files, one row each
    fn config_notice_rows(
        &self,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> Vec<impl IntoElement + use<>> {
        let Some(hub) = reload::hub(cx) else {
            return Vec::new();
        };
        let problems: Vec<String> = hub.read(cx).problems().map(str::to_string).collect();
        problems
            .into_iter()
            .enumerate()
            .map(|(ix, text)| {
                let hub = hub.clone();
                div()
                    .flex_none()
                    .w_full()
                    .max_h(px(80.))
                    .flex()
                    .items_start()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .bg(theme.panel_bg)
                    .border_t_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.diag_warning)
                    .child(div().flex_1().min_w_0().overflow_hidden().child(text))
                    .child(
                        div()
                            .id(("dismiss-config-notice", ix))
                            .cursor_pointer()
                            .text_color(theme.muted_fg)
                            .hover(|s| s.text_color(theme.fg))
                            .on_click(move |_, _, cx| hub.update(cx, |hub, cx| hub.dismiss(ix, cx)))
                            .child("\u{2715}"),
                    )
            })
            .collect()
    }

    // sessions

    fn sidebar_tab_name(&self) -> &'static str {
        match self.sidebar_tab {
            SidebarTab::Files => "files",
            SidebarTab::Search => "search",
            SidebarTab::Git => "git",
            SidebarTab::Tests => "tests",
        }
    }

    fn session_enabled(&self, cx: &gpui::App) -> bool {
        self.folder.is_some()
            && cx
                .try_global::<Config>()
                .is_none_or(|config| config.restore_session)
    }

    fn current_session(&self, cx: &gpui::App) -> Session {
        let layout = self.workspace.read(cx).snapshot(cx);
        let width: f32 = self.sidebar_width.into();
        Session::new(layout, self.sidebar_visible, width, self.sidebar_tab_name())
    }

    // writes the session a second after the last change, nothing happens when it is unchanged
    fn schedule_session(&mut self, cx: &mut Context<Self>) {
        if !self.session_enabled(cx) || self.session_task.is_some() {
            return;
        }
        let session = self.current_session(cx);
        if self.last_session.as_ref() == Some(&session) {
            return;
        }
        self.session_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            this.update(cx, |this, cx| this.save_session_now(cx)).ok();
        }));
    }

    pub fn save_session_now(&mut self, cx: &mut Context<Self>) {
        self.session_task = None;
        let Some(folder) = self.folder.clone().filter(|_| self.session_enabled(cx)) else {
            return;
        };
        let session = self.current_session(cx);
        if self.last_session.as_ref() != Some(&session) {
            session::save(&folder, &session);
            self.last_session = Some(session);
        }
    }

    // brings back the panes and tabs saved for this folder into a blank window
    fn restore_session(&mut self, folder: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if !self.session_enabled(cx) || !self.workspace.read(cx).is_blank() {
            return;
        }
        let Some(saved) = session::load(folder) else {
            return;
        };
        self.sidebar_visible = saved.sidebar_visible;
        self.sidebar_width = px(saved.sidebar_width.clamp(MIN_SIDEBAR, MAX_SIDEBAR));
        self.sidebar_tab = match saved.sidebar_tab.as_str() {
            "search" => SidebarTab::Search,
            "git" => SidebarTab::Git,
            "tests" => SidebarTab::Tests,
            _ => SidebarTab::Files,
        };
        let items: Vec<Vec<Option<Box<dyn ItemHandle>>>> = saved
            .layout
            .items()
            .map(|items| {
                items
                    .iter()
                    .map(|item| self.make_saved(item, window, cx))
                    .collect()
            })
            .collect();
        self.workspace
            .update(cx, |ws, cx| ws.restore(&saved.layout, items, window, cx));
        self.last_session = Some(self.current_session(cx));
    }

    // the tab a saved item stands for, none when its file or repository is gone
    fn make_saved(
        &mut self,
        item: &SavedItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Box<dyn ItemHandle>> {
        match item {
            SavedItem::Editor {
                path,
                line,
                col,
                top,
            } => {
                if !path.is_file() {
                    return None;
                }
                let editor = Editor::open(path, cx).ok()?;
                let (line, col, top) = (*line, *col, *top);
                editor.update(cx, |e, cx| e.restore_view(line, col, top, cx));
                Some(Box::new(editor))
            }
            SavedItem::Terminal { cwd } => {
                let terminal = self.spawn_terminal(Some(cwd.clone()), window, cx)?;
                Some(Box::new(terminal))
            }
            SavedItem::Diff { path, mode } => {
                let mode = DiffView::mode_from_text(mode)?;
                let model = self.git.clone()?;
                let path = path.clone();
                let view = cx.new(|cx| DiffView::new(model, path, mode, cx));
                Some(Box::new(view))
            }
            SavedItem::History { file } => {
                let view = self.history_view(file.clone(), window, cx)?;
                Some(Box::new(view))
            }
        }
    }

    // language servers

    fn on_lsp_event(
        &mut self,
        _: &Entity<LspStore>,
        event: &LspEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            LspEvent::Notice { text, error } => {
                let entry = (text.clone(), *error);
                if !self.lsp_notices.contains(&entry) {
                    self.lsp_notices.push(entry);
                    if self.lsp_notices.len() > 3 {
                        self.lsp_notices.remove(0);
                    }
                }
                cx.notify();
            }
            LspEvent::Navigate { from, to } => {
                if let Some(from) = from {
                    self.nav_back.push(from.clone());
                    if self.nav_back.len() > 100 {
                        self.nav_back.remove(0);
                    }
                    self.nav_forward.clear();
                }
                self.jump_to(to, window, cx);
            }
            LspEvent::ShowPicker(spec) => self.show_list_picker(spec.clone(), window, cx),
            LspEvent::DiagnosticsChanged => {
                self.rebuild_tints(cx);
                cx.notify();
            }
            LspEvent::StatusChanged => cx.notify(),
            LspEvent::InlayRefresh => {}
        }
    }

    fn jump_to(&mut self, target: &Target, window: &mut Window, cx: &mut Context<Self>) {
        let at = Some((target.line, target.col, target.len));
        self.open_path(&target.path, Open::Tab, at, true, window, cx);
        self.focus_active_item(window, cx);
    }

    // the file and position of the focused editor
    fn current_target(&self, cx: &gpui::App) -> Option<Target> {
        let item = self.workspace.read(cx).active_item()?;
        let path = item.path(cx)?;
        let (line, col) = item.cursor_position(cx)?;
        Some(Target {
            path,
            line,
            col,
            len: 0,
        })
    }

    fn navigate_history(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current_target(cx);
        let (from, to) = if back {
            (&mut self.nav_back, &mut self.nav_forward)
        } else {
            (&mut self.nav_forward, &mut self.nav_back)
        };
        let Some(target) = from.pop() else { return };
        if let Some(current) = current {
            to.push(current);
        }
        self.jump_to(&target, window, cx);
    }

    fn rebuild_tints(&mut self, cx: &mut Context<Self>) {
        let Some(store) = &self.lsp else { return };
        let theme = cx.global::<Theme>().clone();
        let map = editor::severity_by_path(store.read(cx), self.folder.as_deref());
        let tints = map
            .into_iter()
            .filter_map(|(path, severity)| {
                let color = match severity {
                    Severity::Error => theme.diag_error,
                    Severity::Warning => theme.diag_warning,
                    _ => return None,
                };
                Some((path, color))
            })
            .collect();
        cx.set_global(PathTints(tints));
    }

    fn show_list_picker(&mut self, spec: PickerSpec, window: &mut Window, cx: &mut Context<Self>) {
        let restore = match self.overlay.take() {
            Some(open) => {
                self.end_theme_preview(true, cx);
                open.restore
            }
            None => window.focused(cx),
        };
        let picker = cx.new(|cx| ListPicker::new(spec, window, cx));
        let subscription = cx.subscribe_in(
            &picker,
            window,
            |this, _, event: &ListPickerEvent, window, cx| match event {
                ListPickerEvent::Dismiss => this.close_overlay(window, cx),
                ListPickerEvent::Accept(run) => {
                    let run = run.clone();
                    this.close_overlay(window, cx);
                    run(cx);
                }
            },
        );
        self.show_overlay(OverlayKind::List, picker.into(), subscription, restore, cx);
    }

    fn workspace_symbols(
        &mut self,
        _: &WorkspaceSymbols,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let near = self
            .workspace
            .read(cx)
            .active_item()
            .and_then(|item| item.path(cx));
        let from = self.current_target(cx);
        match editor::workspace_symbols(near, from, cx) {
            Some(spec) => self.show_list_picker(spec, window, cx),
            None => self
                .lsp_notices
                .push(("No language server is running".into(), false)),
        }
        cx.notify();
    }

    // every diagnostic of the workspace, errors first
    fn show_diagnostics(
        &mut self,
        _: &ShowDiagnostics,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.lsp.clone() else {
            return;
        };
        let folder = self.folder.clone();
        let from = self.current_target(cx);
        let items: Vec<PickerItem> = store
            .read(cx)
            .all_diagnostics()
            .into_iter()
            .map(|(path, diag)| {
                let rel = match folder.as_deref().and_then(|r| path.strip_prefix(r).ok()) {
                    Some(rel) => rel.display().to_string(),
                    None => path.display().to_string(),
                };
                let line = diag.range.start.line as usize + 1;
                let col = diag.range.start.character as usize + 1;
                let target = Target {
                    path,
                    line,
                    col,
                    len: 0,
                };
                let hint = match Severity::from_lsp(diag.severity) {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                    Severity::Info => "info",
                    Severity::Hint => "hint",
                };
                let store = store.clone();
                let from = from.clone();
                PickerItem {
                    label: format!("{rel}:{line}"),
                    detail: Some(diag.message.lines().next().unwrap_or_default().to_string()),
                    hint: Some(hint.to_string()),
                    accept: std::rc::Rc::new(move |cx: &mut gpui::App| {
                        let (from, target) = (from.clone(), target.clone());
                        store.update(cx, |s, cx| s.navigate(from, target, cx));
                    }),
                }
            })
            .collect();
        if items.is_empty() {
            self.lsp_notices
                .push(("No problems in the workspace".into(), false));
            cx.notify();
            return;
        }
        let spec = PickerSpec {
            placeholder: "Problems in the workspace".into(),
            source: PickerSource::Static(items),
        };
        self.show_list_picker(spec, window, cx);
    }

    // overlays

    fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(overlay) = self.overlay.take() else {
            return;
        };
        self.end_theme_preview(true, cx);
        let handle = overlay.restore.or_else(|| {
            self.workspace
                .read(cx)
                .active_item()
                .map(|i| i.focus_handle(cx))
        });
        if let Some(handle) = handle {
            window.focus(&handle);
        }
        cx.notify();
    }

    // pressing the shortcut of the open overlay closes it, otherwise this returns the
    // element to give the focus back to once the new overlay is done
    fn begin_overlay(
        &mut self,
        kind: OverlayKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Option<FocusHandle>> {
        match self.overlay.take() {
            Some(open) if open.kind == kind => {
                self.overlay = Some(open);
                self.close_overlay(window, cx);
                None
            }
            Some(open) => {
                self.end_theme_preview(true, cx);
                Some(open.restore)
            }
            None => Some(window.focused(cx)),
        }
    }

    fn show_overlay(
        &mut self,
        kind: OverlayKind,
        view: AnyView,
        subscription: Subscription,
        restore: Option<FocusHandle>,
        cx: &mut Context<Self>,
    ) {
        self.overlay = Some(Overlay {
            kind,
            view,
            restore,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn find_files(&mut self, _: &FindFiles, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index.clone() else {
            return;
        };
        let Some(restore) = self.begin_overlay(OverlayKind::Finder, window, cx) else {
            return;
        };
        let recent = self.recent_files.clone();
        let finder = cx.new(|cx| Finder::new(index, recent, window, cx));
        let subscription = cx.subscribe_in(
            &finder,
            window,
            |this, _, event: &FinderEvent, window, cx| match event {
                FinderEvent::Dismiss => this.close_overlay(window, cx),
                FinderEvent::Open {
                    path,
                    line,
                    col,
                    split,
                } => {
                    let at = line.map(|l| (l, col.unwrap_or(1), 0));
                    let how = if *split { Open::Split } else { Open::Tab };
                    let path = path.clone();
                    this.close_overlay(window, cx);
                    this.open_path(&path, how, at, true, window, cx);
                }
            },
        );
        self.show_overlay(
            OverlayKind::Finder,
            finder.into(),
            subscription,
            restore,
            cx,
        );
    }

    fn command_palette(&mut self, _: &CommandPalette, window: &mut Window, cx: &mut Context<Self>) {
        let Some(restore) = self.begin_overlay(OverlayKind::Palette, window, cx) else {
            return;
        };
        let recent = self.recent_commands.clone();
        let palette = cx.new(|cx| Palette::new(recent, window, cx));
        let subscription = cx.subscribe_in(
            &palette,
            window,
            |this, _, event: &PaletteEvent, window, cx| match event {
                PaletteEvent::Dismiss => this.close_overlay(window, cx),
                PaletteEvent::Run(name) => {
                    let name = *name;
                    this.close_overlay(window, cx);
                    state::push_recent(&mut this.recent_commands, name.to_string());
                    let recent = this.recent_commands.clone();
                    state::update(cx, |state| state.recent_commands = recent);
                    // the action runs where the focus was before the palette opened
                    if let Ok(action) = cx.build_action(name, None) {
                        window.dispatch_action(action, cx);
                    }
                }
            },
        );
        self.show_overlay(
            OverlayKind::Palette,
            palette.into(),
            subscription,
            restore,
            cx,
        );
    }

    fn go_to_line(&mut self, _: &GoToLineAction, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.workspace.read(cx).active_item();
        let (Some(lines), Some((current, _))) = (
            item.and_then(|i| i.line_count(cx)),
            item.and_then(|i| i.cursor_position(cx)),
        ) else {
            return;
        };
        let Some(restore) = self.begin_overlay(OverlayKind::Goto, window, cx) else {
            return;
        };
        let goto = cx.new(|cx| GoToLine::new(lines, current, window, cx));
        let subscription = cx.subscribe_in(
            &goto,
            window,
            |this, _, event: &GotoEvent, window, cx| match event {
                GotoEvent::Dismiss => this.close_overlay(window, cx),
                GotoEvent::Go { line, col } => {
                    let (line, col) = (*line, *col);
                    this.close_overlay(window, cx);
                    let item = this
                        .workspace
                        .read(cx)
                        .active_item()
                        .map(|i| i.boxed_clone());
                    if let Some(item) = item {
                        item.go_to(line, col, 0, true, cx);
                    }
                }
            },
        );
        self.show_overlay(OverlayKind::Goto, goto.into(), subscription, restore, cx);
    }

    // shows the Search tab, filled with the selection of the focused editor
    fn find_in_files(&mut self, _: &FindInFiles, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.search.clone() else {
            return;
        };
        if self.overlay.is_some() {
            self.close_overlay(window, cx);
        }
        let selected = self
            .workspace
            .read(cx)
            .active_item()
            .and_then(|i| i.selected_text(cx));
        self.sidebar_visible = true;
        state::update(cx, |state| state.sidebar_visible = true);
        self.sidebar_tab = SidebarTab::Search;
        self.schedule_session(cx);
        search.update(cx, |panel, cx| panel.focus_query(selected, window, cx));
        cx.notify();
    }

    fn on_search_event(
        &mut self,
        _: &Entity<SearchPanel>,
        event: &SearchEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SearchEvent::Open {
                path,
                line,
                col,
                len,
            } => {
                self.open_path(path, Open::Tab, Some((*line, *col, *len)), true, window, cx);
                self.focus_active_item(window, cx);
            }
            SearchEvent::Leave => self.focus_active_item(window, cx),
        }
    }

    fn focus_active_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let item = self
            .workspace
            .read(cx)
            .active_item()
            .map(|i| i.focus_handle(cx));
        if let Some(handle) = item {
            window.focus(&handle);
        }
    }

    fn toggle_sidebar(&mut self, _: &ToggleSidebar, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = !self.sidebar_visible;
        let visible = self.sidebar_visible;
        state::update(cx, |state| state.sidebar_visible = visible);
        self.schedule_session(cx);
        if !visible {
            let item = self
                .workspace
                .read(cx)
                .active_item()
                .map(|i| i.focus_handle(cx));
            if let Some(handle) = item {
                window.focus(&handle);
            }
        }
        cx.notify();
    }

    // shows the sidebar, reveals the active file and moves the focus there
    fn focus_files(&mut self, _: &FocusFiles, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sidebar_visible {
            self.sidebar_visible = true;
            state::update(cx, |state| state.sidebar_visible = true);
        }
        self.sidebar_tab = SidebarTab::Files;
        self.schedule_session(cx);
        let active = self
            .workspace
            .read(cx)
            .active_item()
            .and_then(|item| item.path(cx));
        if let Some(panel) = &self.panel {
            if let Some(path) = active {
                panel.update(cx, |panel, cx| panel.reveal(&path, cx));
            }
            let handle = panel.read(cx).focus_handle(cx);
            window.focus(&handle);
        }
        cx.notify();
    }

    fn open_folder(&mut self, _: &OpenFolder, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                this.update_in(cx, |this, window, cx| this.set_root(path, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn toggle_sidebar_position(
        &mut self,
        _: &ToggleSidebarPosition,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_position = self.sidebar_position.toggled();
        let position = self.sidebar_position;
        state::update(cx, |state| state.sidebar_position = Some(position));
        cx.notify();
    }

    fn resize_sidebar(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        if self.resizing {
            self.sidebar_width = sidebar_width_at(
                event.position.x,
                window.viewport_size().width,
                self.sidebar_position,
            );
            cx.notify();
        }
    }

    fn end_resize(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.resizing) {
            let width: f32 = self.sidebar_width.into();
            state::update(cx, |state| state.sidebar_width = width);
            self.schedule_session(cx);
        }
    }

    // opens the files as editors: split mode puts them next to the origin terminal, else they
    // follow the target pane rule
    // `wait` is answered once every editor opened here is gone
    fn open_files(
        &mut self,
        files: &[PathSpec],
        mode: Mode,
        origin: Option<u64>,
        wait: Option<Sender<Response>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let anchored = mode == Mode::Split
            && origin.is_some_and(|id| {
                self.workspace
                    .update(cx, |ws, cx| ws.focus_origin(id, window, cx))
            });
        let mut errors = Vec::new();
        let mut editors = Vec::new();
        for spec in files {
            let path = Path::new(&spec.path);
            if path.is_dir() {
                continue;
            }
            // a file that is already open just gets focus, unless the caller waits on it
            if !anchored && wait.is_none() {
                let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
                let shown = self.workspace.update(cx, |ws, cx| {
                    ws.focus_path(&canonical, true, true, window, cx)
                });
                if shown {
                    let item = self
                        .workspace
                        .read(cx)
                        .active_item()
                        .map(|i| i.boxed_clone());
                    if let (Some(item), Some(line)) = (item, spec.line) {
                        item.go_to(line, spec.col.unwrap_or(1), 0, true, cx);
                    }
                    continue;
                }
            }
            let editor = match Editor::open(path, cx) {
                Ok(editor) => editor,
                Err(err) => {
                    errors.push(format!("cannot open {}: {err}", path.display()));
                    continue;
                }
            };
            if let Some(line) = spec.line {
                editor.update(cx, |e, cx| e.go_to(line, spec.col.unwrap_or(1), cx));
            }
            let item: Box<dyn ItemHandle> = Box::new(editor.clone());
            let first = editors.is_empty();
            self.workspace.update(cx, |ws, cx| {
                if !anchored {
                    ws.open_item(item, Open::Tab, true, window, cx)
                } else if first {
                    ws.split_item(item, Axis::Horizontal, window, cx)
                } else {
                    ws.split_item(item, Axis::Vertical, window, cx)
                }
            });
            editors.push(editor);
        }
        if !errors.is_empty() {
            return Err(errors.join("\n"));
        }
        if let Some(reply) = wait {
            if editors.is_empty() {
                let _ = reply.send(Response::ok());
            }
            let remaining = Rc::new(Cell::new(editors.len()));
            for editor in &editors {
                let (remaining, reply) = (remaining.clone(), reply.clone());
                cx.observe_release(editor, move |_, _, _| {
                    remaining.set(remaining.get() - 1);
                    if remaining.get() == 0 {
                        let _ = reply.send(Response::ok());
                    }
                })
                .detach();
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn focus_origin_for_test(&mut self, origin: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace
            .update(cx, |ws, cx| ws.focus_origin(origin, window, cx));
    }

    // a request from `neu` or from a second instance
    pub fn handle_ipc(&mut self, message: IpcMessage, window: &mut Window, cx: &mut Context<Self>) {
        let Request::Open {
            paths,
            mode,
            origin,
            wait,
        } = message.request;
        window.activate_window();
        cx.activate(true);
        let dir = paths.iter().find(|p| Path::new(&p.path).is_dir());
        if let Some(dir) = dir {
            self.set_root(PathBuf::from(&dir.path), window, cx);
        } else if self.folder.is_none()
            && let Some(root) = paths
                .first()
                .and_then(|p| state::root_for_file(Path::new(&p.path)))
        {
            self.set_root(root, window, cx);
        }
        let origin = origin.and_then(|id| id.parse().ok());
        let reply = message.reply;
        let waiter = wait.then(|| reply.clone());
        match self.open_files(&paths, mode, origin, waiter, window, cx) {
            Err(err) => {
                let _ = reply.send(Response::error(err));
            }
            Ok(()) if !wait => {
                let _ = reply.send(Response::ok());
            }
            Ok(()) => {}
        }
    }

    // makes file links of a terminal open in this window
    fn watch_terminal(
        &mut self,
        terminal: &Entity<Terminal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(terminal, window, |this, _, event: &OpenPath, window, cx| {
            let spec = PathSpec {
                path: event.path.to_string_lossy().into_owned(),
                line: event.line,
                col: event.col,
            };
            if let Err(err) = this.open_files(&[spec], Mode::Tab, None, None, window, cx) {
                eprintln!("{err}");
            }
        })
        .detach();
    }

    // a shell in `cwd` whose file links open in this window
    fn spawn_terminal(
        &mut self,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Terminal>> {
        let terminal = match Terminal::spawn(cwd, cx) {
            Ok(terminal) => terminal,
            Err(err) => {
                eprintln!("cannot start the terminal: {err}");
                return None;
            }
        };
        self.watch_terminal(&terminal, window, cx);
        Some(terminal)
    }

    // a terminal in a split of the active pane (right or below), or as a tab of it
    fn new_terminal(
        &mut self,
        cwd: Option<PathBuf>,
        split: Option<Axis>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = cwd
            .or_else(|| {
                self.workspace
                    .read(cx)
                    .active_item()
                    .and_then(|item| item.working_dir(cx))
            })
            .or_else(|| self.folder.clone());
        let Some(terminal) = self.spawn_terminal(cwd, window, cx) else {
            return;
        };
        let item: Box<dyn ItemHandle> = Box::new(terminal);
        self.workspace.update(cx, |ws, cx| match split {
            Some(axis) => ws.split_item(item, axis, window, cx),
            None => ws.add_tab(item, window, cx),
        });
    }

    fn open_dialog(&mut self, _: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                cx.update(|window, cx| {
                    for path in paths {
                        match Editor::open(&path, cx) {
                            Ok(editor) => workspace.update(cx, |ws, cx| {
                                ws.open_item(Box::new(editor), Open::Tab, true, window, cx)
                            }),
                            Err(err) => eprintln!("cannot open {}: {err}", path.display()),
                        }
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn titlebar(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement {
        let title = self
            .folder
            .as_ref()
            .and_then(|f| f.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .or_else(|| {
                self.workspace
                    .read(cx)
                    .active_item()
                    .map(|item| item.title(cx).to_string())
            })
            .unwrap_or_else(|| "Neutronium".into());
        let branch = self
            .git
            .as_ref()
            .and_then(|git| git.read(cx).head.branch.clone());
        div()
            .flex_none()
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.tab_inactive)
            .border_b_1()
            .border_color(theme.border)
            .text_sm()
            .text_color(theme.muted_fg)
            .window_control_area(WindowControlArea::Drag)
            // the fillers are the empty area, so the title and branch ignore double clicks
            .child(filler("titlebar-left"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(title)
                    .children(branch.map(|b| div().text_xs().opacity(0.7).child(b))),
            )
            .child(filler("titlebar-right"))
    }

    fn sidebar(&mut self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let width = self.sidebar_width;
        let git_panel = self
            .git_panel
            .clone()
            .filter(|_| self.sidebar_tab == SidebarTab::Git);
        let search = self
            .search
            .clone()
            .filter(|_| self.sidebar_tab == SidebarTab::Search);
        let tests = self
            .tests_panel()
            .filter(|_| self.sidebar_tab == SidebarTab::Tests);
        let body = match (&self.panel, git_panel) {
            _ if search.is_some() => {
                let search = search.unwrap();
                search.update(cx, |panel, _| panel.set_width(width));
                div().size_full().child(search).into_any_element()
            }
            _ if tests.is_some() => div().size_full().child(tests.unwrap()).into_any_element(),
            (_, Some(git_panel)) => div().size_full().child(git_panel).into_any_element(),
            (Some(panel), None) => {
                panel.update(cx, |panel, _| panel.set_width(width));
                div().size_full().child(panel.clone()).into_any_element()
            }
            (None, None) => div()
                .size_full()
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .text_xs()
                .text_color(theme.muted_fg)
                .child("No folder open")
                .child(
                    div()
                        .id("open-folder")
                        .px_2()
                        .py_1()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .text_color(theme.fg)
                        .hover(|s| s.bg(theme.hover))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_folder(&OpenFolder, window, cx)
                        }))
                        .child("Open Folder (cmd+shift+o)"),
                )
                .into_any_element(),
        };
        let right = self.sidebar_position == SidebarPosition::Right;
        div()
            .relative()
            .flex_none()
            .w(width)
            .h_full()
            .when(right, |d| d.border_l_1())
            .when(!right, |d| d.border_r_1())
            .border_color(theme.border)
            .flex()
            .flex_col()
            .child(self.sidebar_tabs(theme, cx))
            .child(div().flex_1().min_h_0().child(body))
            .child(
                div()
                    .id("sidebar-resize")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .when(right, |d| d.left_0())
                    .when(!right, |d| d.right_0())
                    .w(px(4.))
                    .cursor_col_resize()
                    .hover(|s| s.bg(theme.accent.opacity(0.5)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.resizing = true),
                    ),
            )
    }

    fn sidebar_tabs(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let changes = self.git.as_ref().map_or(0, |g| {
            let sections = &g.read(cx).sections;
            sections.staged.len() + sections.changes.len() + sections.conflicts.len()
        });
        let tab = |id: &'static str,
                   icon: &'static str,
                   which: SidebarTab,
                   badge: usize,
                   cx: &mut Context<Self>| {
            let active = self.sidebar_tab == which;
            div()
                .id(id)
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(active, |d| d.bg(theme.hover))
                .hover(|s| s.bg(theme.hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sidebar_tab = which;
                    this.schedule_session(cx);
                    cx.notify();
                }))
                .child(gpui::svg().path(icon).size(px(16.)).text_color(if active {
                    theme.fg
                } else {
                    theme.muted_fg
                }))
                .when(badge > 0, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(2.))
                            .right(px(1.))
                            .min_w(px(12.))
                            .px(px(2.))
                            .rounded_full()
                            .bg(theme.accent)
                            .text_color(theme.bg)
                            .text_size(px(8.))
                            .text_center()
                            .child(badge.min(99).to_string()),
                    )
                })
        };
        div()
            .flex_none()
            .h(px(32.))
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .border_b_1()
            .border_color(theme.border)
            .child(tab(
                "tab-files",
                "icons/files.svg",
                SidebarTab::Files,
                0,
                cx,
            ))
            .child(tab(
                "tab-search",
                "icons/search.svg",
                SidebarTab::Search,
                0,
                cx,
            ))
            .child(tab(
                "tab-git",
                "icons/git-branch.svg",
                SidebarTab::Git,
                changes,
                cx,
            ))
            .child(tab(
                "tab-tests",
                "icons/flask.svg",
                SidebarTab::Tests,
                self.failed_tests(),
                cx,
            ))
            .child(div().flex_1())
            .child(
                div()
                    .id("sidebar-position")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(26.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.hover))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_sidebar_position(&ToggleSidebarPosition, window, cx)
                    }))
                    .child(
                        gpui::svg()
                            .path(if self.sidebar_position == SidebarPosition::Left {
                                "icons/panel-right.svg"
                            } else {
                                "icons/panel-left.svg"
                            })
                            .size(px(16.))
                            .text_color(theme.muted_fg),
                    ),
            )
    }

    fn git_status_items(
        &self,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let model = self.git.as_ref()?.read(cx);
        if !model.is_repo() {
            return None;
        }
        let head = &model.head;
        let name = match (&head.branch, head.oid) {
            (Some(branch), _) => branch.clone(),
            (None, Some(oid)) => format!("detached {}", &oid.to_string()[..7]),
            (None, None) => "no commits".to_string(),
        };
        let counters = match (head.ahead, head.behind) {
            (0, 0) => String::new(),
            (a, 0) => format!(" \u{2191}{a}"),
            (0, b) => format!(" \u{2193}{b}"),
            (a, b) => format!(" \u{2191}{a} \u{2193}{b}"),
        };
        let busy = model.busy.clone();
        let muted: Hsla = theme.muted_fg;
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("branch-button")
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_1()
                        .rounded(px(3.))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.hover).text_color(theme.fg))
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_picker(window, cx)))
                        .child(
                            gpui::svg()
                                .path("icons/git-branch.svg")
                                .size(px(12.))
                                .text_color(muted),
                        )
                        .child(format!("{name}{counters}")),
                )
                .child(
                    div()
                        .id("sync-button")
                        .flex()
                        .items_center()
                        .px_1()
                        .rounded(px(3.))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(git) = &this.git {
                                git.update(cx, |git, cx| git.sync(cx));
                            }
                        }))
                        .child(
                            gpui::svg()
                                .path("icons/sync.svg")
                                .size(px(12.))
                                .text_color(muted),
                        ),
                )
                .children(busy.map(|label| format!("{label}..."))),
        )
    }

    // notices of language servers, one row each
    fn lsp_notice_rows(&self, theme: &Theme, cx: &Context<Self>) -> Vec<impl IntoElement + use<>> {
        self.lsp_notices
            .iter()
            .enumerate()
            .map(|(ix, (text, error))| {
                div()
                    .flex_none()
                    .w_full()
                    .max_h(px(80.))
                    .flex()
                    .items_start()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .bg(theme.panel_bg)
                    .border_t_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(if *error { theme.diag_error } else { theme.fg })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(text.clone()),
                    )
                    .child(
                        div()
                            .id(("dismiss-lsp-notice", ix))
                            .cursor_pointer()
                            .text_color(theme.muted_fg)
                            .hover(|s| s.text_color(theme.fg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if ix < this.lsp_notices.len() {
                                    this.lsp_notices.remove(ix);
                                }
                                cx.notify();
                            }))
                            .child("\u{2715}"),
                    )
            })
            .collect()
    }

    // server activity and problem counts, left side of the status bar
    fn lsp_status_items(
        &self,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let store = self.lsp.as_ref()?.read(cx);
        let servers = store.status();
        if servers.is_empty() {
            return None;
        }
        let (errors, warnings) = store.counts();
        let muted: Hsla = theme.muted_fg;
        let starting = servers
            .iter()
            .find(|s| s.state == ServerState::Starting)
            .map(|s| (s.name.clone(), "starting".to_string()));
        let busy = servers
            .iter()
            .find_map(|s| s.busy.clone().map(|b| (s.name.clone(), b)))
            .or(starting);
        let down: Vec<String> = servers
            .iter()
            .filter(|s| matches!(s.state, ServerState::Restarting(_) | ServerState::Failed))
            .map(|s| {
                let what = if s.state == ServerState::Failed {
                    "stopped"
                } else {
                    "restarting"
                };
                format!("{} {what}", s.name)
            })
            .collect();
        let spinner = |id: &'static str| {
            gpui::svg()
                .path("icons/sync.svg")
                .size(px(12.))
                .text_color(muted)
                .with_animation(
                    id,
                    gpui::Animation::new(std::time::Duration::from_millis(1000)).repeat(),
                    |svg, delta| {
                        svg.with_transformation(gpui::Transformation::rotate(gpui::percentage(
                            delta,
                        )))
                    },
                )
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("lsp-problems")
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_1()
                        .rounded(px(3.))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.hover))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.show_diagnostics(&ShowDiagnostics, window, cx)
                        }))
                        .child(
                            div()
                                .text_color(if errors > 0 { theme.diag_error } else { muted })
                                .child(format!("\u{25cf} {errors}")),
                        )
                        .child(
                            div()
                                .text_color(if warnings > 0 {
                                    theme.diag_warning
                                } else {
                                    muted
                                })
                                .child(format!("\u{25b2} {warnings}")),
                        ),
                )
                .children(busy.map(|(name, label)| {
                    let mut text = format!("{name}: {label}");
                    if text.chars().count() > 48 {
                        text = text.chars().take(47).collect::<String>() + "\u{2026}";
                    }
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(spinner("lsp-busy"))
                        .child(text)
                }))
                .children(
                    (!down.is_empty())
                        .then(|| div().text_color(theme.diag_warning).child(down.join(", "))),
                ),
        )
    }

    fn notice_bar(&self, theme: &Theme, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let notice = self.git.as_ref()?.read(cx).notice.clone()?;
        Some(
            div()
                .flex_none()
                .w_full()
                .max_h(px(120.))
                .flex()
                .items_start()
                .gap_2()
                .px_3()
                .py_1()
                .bg(theme.panel_bg)
                .border_t_1()
                .border_color(theme.border)
                .text_xs()
                .text_color(if notice.error {
                    theme.git_deleted
                } else {
                    theme.fg
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(notice.text),
                )
                .child(
                    div()
                        .id("dismiss-notice")
                        .cursor_pointer()
                        .text_color(theme.muted_fg)
                        .hover(|s| s.text_color(theme.fg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(git) = &this.git {
                                git.update(cx, |git, cx| git.dismiss_notice(cx));
                            }
                        }))
                        .child("\u{2715}"),
                ),
        )
    }

    // what vim asked of the application: files, panes, tabs and messages
    fn on_vim_request(
        &mut self,
        _: &Entity<editor::VimBus>,
        request: &VimRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !window.is_window_active() {
            return;
        }
        match request.clone() {
            VimRequest::Open(path) => {
                if path.exists() {
                    self.open_path(&path, Open::Tab, None, true, window, cx);
                } else {
                    self.notice(format!("{} does not exist", path.display()), true, cx);
                }
            }
            VimRequest::SaveAll => self.workspace.update(cx, |ws, cx| ws.save_all(window, cx)),
            VimRequest::Close { force: true } => self
                .workspace
                .update(cx, |ws, cx| ws.close_active_forced(window, cx)),
            VimRequest::Close { force: false } => {
                window.dispatch_action(Box::new(workspace::CloseTab), cx)
            }
            VimRequest::QuitAll => window.dispatch_action(Box::new(Quit), cx),
            VimRequest::SplitRight => window.dispatch_action(Box::new(workspace::SplitRight), cx),
            VimRequest::SplitDown => window.dispatch_action(Box::new(workspace::SplitDown), cx),
            VimRequest::NextTab => window.dispatch_action(Box::new(workspace::NextTab), cx),
            VimRequest::PrevTab => window.dispatch_action(Box::new(workspace::PrevTab), cx),
            VimRequest::FocusPane(dir) => match dir {
                'h' => window.dispatch_action(Box::new(workspace::FocusPaneLeft), cx),
                'j' => window.dispatch_action(Box::new(workspace::FocusPaneDown), cx),
                'k' => window.dispatch_action(Box::new(workspace::FocusPaneUp), cx),
                _ => window.dispatch_action(Box::new(workspace::FocusPaneRight), cx),
            },
            VimRequest::Message(text) => self.notice(text, false, cx),
        }
    }

    fn toggle_vim_mode(&mut self, _: &ToggleVimMode, _: &mut Window, cx: &mut Context<Self>) {
        let on = cx.try_global::<Config>().is_some_and(|c| c.vim_mode);
        if let Err(err) = reload::set_setting(&["vim_mode"], &theme::Setting::Bool(!on), cx) {
            self.notice(err, true, cx);
        }
    }

    // the cheat sheet opens as an untitled tab
    fn vim_cheat_sheet(&mut self, _: &VimCheatSheet, window: &mut Window, cx: &mut Context<Self>) {
        let editor = Editor::empty(cx);
        editor.update(cx, |e, cx| e.set_content(editor::vim_cheat_sheet(), cx));
        editor.update(cx, |e, cx| e.go_to(1, 1, cx));
        let item: Box<dyn ItemHandle> = Box::new(editor);
        self.workspace
            .update(cx, |ws, cx| ws.open_item(item, Open::Tab, true, window, cx));
    }

    fn statusbar(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement {
        let item = self.workspace.read(cx).active_item();
        let mode = item.and_then(|i| i.mode_text(cx));
        let path = item.map_or(String::new(), |i| {
            i.path(cx)
                .map_or("untitled".to_string(), |p| p.display().to_string())
        });
        let position = item
            .and_then(|i| i.cursor_position(cx))
            .map(|(line, col)| format!("{line}:{col}"))
            .unwrap_or_default();
        div()
            .flex_none()
            .h(px(STATUSBAR_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .bg(theme.panel_bg)
            .border_t_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_fg)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .children(mode.map(|text| {
                        div()
                            .text_color(theme.accent)
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(text)
                    }))
                    .children(self.git_status_items(theme, cx))
                    .children(self.lsp_status_items(theme, cx))
                    .child(path),
            )
            .child(position)
    }
}

// width of a sidebar whose inner edge is dragged to `x`
fn sidebar_width_at(x: Pixels, window: Pixels, position: SidebarPosition) -> Pixels {
    let width = match position {
        SidebarPosition::Left => x,
        SidebarPosition::Right => window - x,
    };
    width.clamp(px(MIN_SIDEBAR), px(MAX_SIDEBAR))
}

// empty titlebar area, a double click does what the macOS setting says (zoom or minimize)
fn filler(id: &'static str) -> impl IntoElement {
    div().id(id).h_full().flex_1().on_click(|event, window, _| {
        if event.click_count() == 2 {
            window.titlebar_double_click();
        }
    })
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let ui_font = cx
            .try_global::<Config>()
            .and_then(|c| c.ui_font_family.clone())
            .filter(|f| !f.is_empty());
        let sidebar = self.sidebar_visible.then(|| self.sidebar(&theme, cx));
        let on_right = self.sidebar_position == SidebarPosition::Right;
        let (sidebar_left, sidebar_right) = match sidebar {
            Some(s) if on_right => (None, Some(s)),
            other => (other, None),
        };
        let picker = self.picker.clone().map(|picker| {
            div()
                .absolute()
                .left(px(8.))
                .bottom(px(STATUSBAR_HEIGHT + 4.))
                .child(picker)
        });
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .text_color(theme.fg)
            .when_some(ui_font, |d, family| d.font_family(family))
            .map(theme::fonts::inherit_symbols)
            .on_action(cx.listener(Self::open_dialog))
            .on_action(cx.listener(Self::open_folder))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_sidebar_position))
            .on_action(cx.listener(Self::focus_files))
            .on_action(cx.listener(Self::focus_git))
            .on_action(cx.listener(Self::show_history))
            .on_action(cx.listener(Self::find_files))
            .on_action(cx.listener(Self::find_in_files))
            .on_action(cx.listener(Self::command_palette))
            .on_action(cx.listener(Self::go_to_line))
            .on_action(cx.listener(Self::file_history))
            .on_action(cx.listener(Self::select_theme))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::open_keymap_file))
            .on_action(cx.listener(Self::open_config_file))
            .on_action(cx.listener(Self::workspace_symbols))
            .on_action(cx.listener(Self::show_diagnostics))
            .on_action(cx.listener(Self::run_task_picker))
            .on_action(cx.listener(Self::rerun_task))
            .on_action(cx.listener(Self::stop_task))
            .on_action(cx.listener(Self::run_test_at_cursor))
            .on_action(cx.listener(Self::run_tests_in_file))
            .on_action(cx.listener(Self::run_all_tests))
            .on_action(cx.listener(Self::rerun_tests))
            .on_action(cx.listener(Self::show_tests))
            .on_action(cx.listener(Self::toggle_vim_mode))
            .on_action(cx.listener(Self::vim_cheat_sheet))
            .on_action(cx.listener(|this, _: &NavigateBack, window, cx| {
                this.navigate_history(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NavigateForward, window, cx| {
                this.navigate_history(false, window, cx)
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                this.resize_sidebar(event, window, cx)
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_resize(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_resize(cx)),
            )
            .on_action(cx.listener(|this, _: &NewTerminal, window, cx| {
                this.new_terminal(None, Some(Axis::Horizontal), window, cx)
            }))
            .on_action(cx.listener(|this, _: &NewTerminalTab, window, cx| {
                this.new_terminal(None, None, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Quit, window, cx| {
                this.workspace
                    .update(cx, |ws, cx| ws.request_quit(window, cx))
            }))
            .child(self.titlebar(&theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .children(sidebar_left)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.workspace.clone()),
                    )
                    .children(sidebar_right),
            )
            .children(self.notice_bar(&theme, cx))
            .children(self.lsp_notice_rows(&theme, cx))
            .children(self.config_notice_rows(&theme, cx))
            .child(self.statusbar(&theme, cx))
            .children(picker)
            .children(self.overlay.as_ref().map(|o| o.view.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_mirrors_for_the_right_side() {
        let window = px(1000.);
        let left = sidebar_width_at(px(300.), window, SidebarPosition::Left);
        assert_eq!(left, px(300.));
        let right = sidebar_width_at(px(700.), window, SidebarPosition::Right);
        assert_eq!(right, px(300.));
        let clamped = sidebar_width_at(px(990.), window, SidebarPosition::Right);
        assert_eq!(clamped, px(MIN_SIDEBAR));
    }

    use gpui::TestAppContext;
    use std::fs;

    fn spec(path: &Path) -> PathSpec {
        PathSpec {
            path: path.to_string_lossy().into_owned(),
            line: None,
            col: None,
        }
    }

    // drives the whole window like the user does: editor, terminal, `neu`, explorer clicks
    #[gpui::test]
    async fn editor_terminal_and_neu_routing(cx: &mut TestAppContext) {
        let _guard = reload::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("neu-root-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        for name in ["a.rs", "b.rs", "c.rs", "d.rs"] {
            fs::write(dir.join(name), "x\n").unwrap();
        }
        let dir = fs::canonicalize(&dir).unwrap();
        // terminals write their shell integration under HOME
        unsafe { std::env::set_var("HOME", dir.join("home")) };
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            editor::init(cx);
            files::init(cx);
            git_ui::init(cx);
            search_ui::init(cx);
            terminal::init(cx);
        });
        let factory: ItemFactory = Rc::new(|_, cx| Box::new(Editor::empty(cx)));
        let root_dir = dir.clone();
        let (root, vcx) = cx.add_window_view(|window, cx| {
            Root::new(Some(root_dir), Vec::new(), factory, window, cx)
        });
        let ws = root.read_with(vcx, |r, _| r.workspace.clone());
        let titles = |vcx: &mut gpui::VisualTestContext, pane: PaneId| {
            ws.read_with(vcx, |ws, cx| ws.pane_titles(pane, cx))
        };
        let panes = |vcx: &mut gpui::VisualTestContext| ws.read_with(vcx, |ws, _| ws.pane_ids());

        // an editor, then ctrl+` gives editor left and terminal right
        root.update_in(vcx, |r, w, cx| {
            r.open_files(&[spec(&dir.join("a.rs"))], Mode::Tab, None, None, w, cx)
                .unwrap()
        });
        root.update_in(vcx, |r, w, cx| {
            r.new_terminal(None, Some(Axis::Horizontal), w, cx)
        });
        let ids = panes(vcx);
        assert_eq!(ids.len(), 2);
        assert_eq!(titles(vcx, ids[0]), ["a.rs"]);
        assert_eq!(titles(vcx, ids[1]).len(), 1);
        let origin = ws
            .read_with(vcx, |ws, cx| ws.active_item().unwrap().origin_id(cx))
            .unwrap();

        // `neu b.rs` and the explorer both add a tab to the editor pane
        root.update_in(vcx, |r, w, cx| {
            r.open_files(
                &[spec(&dir.join("b.rs"))],
                Mode::Tab,
                Some(origin),
                None,
                w,
                cx,
            )
            .unwrap()
        });
        assert_eq!(titles(vcx, ids[0]), ["a.rs", "b.rs"]);
        root.update_in(vcx, |r, w, cx| r.focus_origin_for_test(origin, w, cx));
        root.update_in(vcx, |r, w, cx| {
            r.open_path(&dir.join("c.rs"), Open::Preview, None, false, w, cx)
        });
        root.update_in(vcx, |r, w, cx| {
            r.open_path(&dir.join("d.rs"), Open::Preview, None, false, w, cx)
        });
        assert_eq!(titles(vcx, ids[0]), ["a.rs", "b.rs", "d.rs"]);
        assert_eq!(ws.read_with(vcx, |ws, _| ws.preview_ix(ids[0])), Some(2));
        // an open file is only activated, and keeping it ends the preview
        root.update_in(vcx, |r, w, cx| {
            r.open_path(&dir.join("d.rs"), Open::Tab, None, true, w, cx)
        });
        assert_eq!(titles(vcx, ids[0]).len(), 3);
        assert_eq!(ws.read_with(vcx, |ws, _| ws.preview_ix(ids[0])), None);

        // `neu -s` splits right of the origin terminal
        root.update_in(vcx, |r, w, cx| {
            r.open_files(
                &[spec(&dir.join("c.rs"))],
                Mode::Split,
                Some(origin),
                None,
                w,
                cx,
            )
            .unwrap()
        });
        let ids = panes(vcx);
        assert_eq!(ids.len(), 3);
        assert_eq!(titles(vcx, ids[2]), ["c.rs"]);
        assert_eq!(titles(vcx, ids[0]).len(), 3);

        let _ = fs::remove_dir_all(&dir);
    }

    // a window without a root coexists with a rooted one and `neu` still finds the right window
    #[gpui::test]
    async fn a_rootless_window_does_not_break_routing(cx: &mut TestAppContext) {
        let _guard = reload::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("neu-rootless-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        fs::write(dir.join("a.rs"), "x\n").unwrap();
        let dir = fs::canonicalize(&dir).unwrap();
        unsafe { std::env::set_var("HOME", dir.join("home")) };
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            editor::init(cx);
            files::init(cx);
            git_ui::init(cx);
            search_ui::init(cx);
            terminal::init(cx);
        });
        let factory: ItemFactory = Rc::new(|_, cx| Box::new(Editor::empty(cx)));
        let mut second = cx.clone();
        let root_dir = dir.clone();
        let make = factory.clone();
        let (rooted, vcx) = cx
            .add_window_view(|window, cx| Root::new(Some(root_dir), Vec::new(), make, window, cx));
        let make = factory.clone();
        let (bare, bcx) =
            second.add_window_view(|window, cx| Root::new(None, Vec::new(), make, window, cx));
        assert!(bare.read_with(bcx, |r, cx| r.folder().is_none() && !r.session_enabled(cx)));

        // a terminal in the rooted window gives `neu` an origin to route by
        rooted.update_in(vcx, |r, w, cx| {
            r.new_terminal(None, Some(Axis::Horizontal), w, cx)
        });
        let origin = rooted
            .read_with(vcx, |r, cx| {
                r.workspace
                    .read(cx)
                    .active_item()
                    .and_then(|i| i.origin_id(cx))
            })
            .unwrap();
        let (reply, answer) = std::sync::mpsc::channel();
        let message = crate::IpcMessage {
            request: Request::Open {
                paths: vec![spec(&dir.join("a.rs"))],
                mode: Mode::Tab,
                origin: Some(origin.to_string()),
                wait: false,
            },
            reply,
        };
        bcx.update(|_, cx| crate::route(message, &factory, cx));
        assert!(answer.recv().unwrap().ok);
        let titles = |r: &Root, cx: &gpui::App| {
            let ws = r.workspace.read(cx);
            ws.pane_ids()
                .into_iter()
                .flat_map(|p| ws.pane_titles(p, cx))
                .collect::<Vec<_>>()
        };
        assert!(rooted.read_with(vcx, |r, cx| titles(r, cx).contains(&"a.rs".to_string())));
        assert!(bare.read_with(bcx, |r, cx| titles(r, cx).is_empty()));
        let _ = fs::remove_dir_all(&dir);
    }

    // panes, tabs, cursors and terminal folders come back in a new window on the same root
    #[gpui::test]
    async fn a_session_restores_panes_tabs_and_cursors(cx: &mut TestAppContext) {
        let _guard = reload::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("neu-session-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        fs::create_dir_all(dir.join("sub")).unwrap();
        let text: String = (1..=200).map(|n| format!("line {n}\n")).collect();
        for name in ["a.rs", "b.rs"] {
            fs::write(dir.join(name), &text).unwrap();
        }
        fs::write(dir.join("gone.rs"), "x\n").unwrap();
        let dir = fs::canonicalize(&dir).unwrap();
        unsafe { std::env::set_var("HOME", dir.join("home")) };
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            cx.set_global(Config::default());
            editor::init(cx);
            files::init(cx);
            git_ui::init(cx);
            search_ui::init(cx);
            terminal::init(cx);
        });
        let factory: ItemFactory = Rc::new(|_, cx| Box::new(Editor::empty(cx)));
        let root_dir = dir.clone();
        let make = factory.clone();
        let (root, vcx) = cx.add_window_view(move |window, cx| {
            Root::new(Some(root_dir), Vec::new(), make, window, cx)
        });
        let ws = root.read_with(vcx, |r, _| r.workspace.clone());
        let at = |line, col| Some((line, col, 0));
        root.update_in(vcx, |r, w, cx| {
            r.open_path(&dir.join("a.rs"), Open::Tab, at(42, 3), true, w, cx);
            r.open_path(&dir.join("gone.rs"), Open::Tab, None, true, w, cx);
            r.open_path(&dir.join("b.rs"), Open::Preview, at(7, 1), true, w, cx);
            r.new_terminal(Some(dir.join("sub")), Some(Axis::Horizontal), w, cx);
            r.sidebar_tab = SidebarTab::Git;
            r.save_session_now(cx);
        });
        let saved = ws.read_with(vcx, |ws, cx| ws.snapshot(cx));
        assert_eq!(saved.panes.len(), 2);
        fs::remove_file(dir.join("gone.rs")).unwrap();

        // the same root in a fresh window: gone.rs is skipped, the rest is back
        let root_dir = dir.clone();
        let (again, vcx) = cx.add_window_view(move |window, cx| {
            Root::new(Some(root_dir), Vec::new(), factory, window, cx)
        });
        let ws = again.read_with(vcx, |r, _| r.workspace.clone());
        let panes = ws.read_with(vcx, |ws, _| ws.pane_ids());
        assert_eq!(panes.len(), 2);
        let titles = |vcx: &mut gpui::VisualTestContext, pane| {
            ws.read_with(vcx, |ws, cx| ws.pane_titles(pane, cx))
        };
        assert_eq!(titles(vcx, panes[0]), ["a.rs", "b.rs"]);
        assert_eq!(titles(vcx, panes[1]).len(), 1);
        assert_eq!(ws.read_with(vcx, |ws, _| ws.preview_ix(panes[0])), Some(1));
        let (cursor, terminal_dir) = ws.read_with(vcx, |ws, cx| {
            (
                ws.pane_item(panes[0], 0).unwrap().cursor_position(cx),
                ws.pane_item(panes[1], 0).unwrap().working_dir(cx),
            )
        });
        assert_eq!(cursor, Some((42, 3)));
        assert_eq!(terminal_dir, Some(dir.join("sub")));
        assert!(again.read_with(vcx, |r, _| r.sidebar_tab == SidebarTab::Git));

        // restore_session = false leaves a new window blank
        cx.update(|cx| {
            cx.set_global(Config {
                restore_session: false,
                ..Config::default()
            })
        });
        let root_dir = dir.clone();
        let factory: ItemFactory = Rc::new(|_, cx| Box::new(Editor::empty(cx)));
        let (off, vcx) = cx.add_window_view(move |window, cx| {
            Root::new(Some(root_dir), Vec::new(), factory, window, cx)
        });
        let ws = off.read_with(vcx, |r, _| r.workspace.clone());
        assert_eq!(ws.read_with(vcx, |ws, _| ws.pane_ids().len()), 1);
        assert!(ws.read_with(vcx, |ws, _| ws.is_blank()));
        let _ = fs::remove_dir_all(&dir);
    }

    // moving in the theme picker previews, escape restores, enter saves to config.toml
    #[gpui::test]
    async fn the_theme_picker_previews_restores_and_persists(cx: &mut TestAppContext) {
        let _guard = reload::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("neu-themepick-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let config_dir = dir.join("home/.config/neutronium");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(
            config_dir.join("config.toml"),
            "# keep me\nfont_size = 14.0\n",
        )
        .unwrap();
        let dir = fs::canonicalize(&dir).unwrap();
        unsafe { std::env::set_var("HOME", dir.join("home")) };
        cx.update(|cx| {
            cx.set_global(Theme::catppuccin_mocha());
            cx.set_global(Config::load());
            editor::init(cx);
            files::init(cx);
            git_ui::init(cx);
            search_ui::init(cx);
            terminal::init(cx);
        });
        let factory: ItemFactory = Rc::new(|_, cx| Box::new(Editor::empty(cx)));
        let (root, vcx) = cx.add_window_view(move |window, cx| {
            Root::new(Some(dir.clone()), Vec::new(), factory, window, cx)
        });
        let bg = |vcx: &mut gpui::VisualTestContext| vcx.update(|_, cx| cx.global::<Theme>().bg);
        let mocha = bg(vcx);

        root.update_in(vcx, |r, w, cx| r.select_theme(&SelectTheme, w, cx));
        vcx.simulate_keystrokes("down");
        // the next theme in the list is Catppuccin Macchiato
        assert_eq!(bg(vcx), Theme::by_name("catppuccin-macchiato").bg);
        vcx.simulate_keystrokes("escape");
        assert_eq!(bg(vcx), mocha);
        assert!(root.read_with(vcx, |r, _| r.overlay.is_none()));

        root.update_in(vcx, |r, w, cx| r.select_theme(&SelectTheme, w, cx));
        vcx.simulate_keystrokes("down down enter");
        assert_eq!(bg(vcx), Theme::by_name("catppuccin-frappe").bg);
        let text = fs::read_to_string(config_dir.join("config.toml")).unwrap();
        assert!(text.starts_with("# keep me\n"), "{text}");
        assert!(text.contains("theme = \"catppuccin-frappe\""), "{text}");
        assert!(text.contains("font_size = 14.0"), "{text}");
        assert_eq!(
            cx.update(|cx| cx.global::<Config>().theme.clone()),
            "catppuccin-frappe"
        );
        let _ = fs::remove_dir_all(
            config_dir
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap(),
        );
    }
}
