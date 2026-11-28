use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc::Sender,
};

use editor::{
    Editor, LspEvent, LspStore, NavigateBack, NavigateForward, PickerItem, PickerSource,
    PickerSpec, ServerState, Severity, ShowDiagnostics, Target, WorkspaceSymbols,
};
use files::{FilesEvent, FilesPanel};
use git::DiffMode;
use git_ui::{
    BranchPicker, DiffView, GitEvent, GitModel, GitPanel, GitPanelEvent, HistoryEvent,
    HistoryView, PickerEvent,
};
use gpui::{
    AnimationExt, AnyView, Context, Entity, FocusHandle, Focusable, InteractiveElement, Hsla, IntoElement, MouseButton, MouseMoveEvent,
    MouseUpEvent, ParentElement, PathPromptOptions, Pixels, Render, StatefulInteractiveElement,
    Styled, Subscription, Window, WindowControlArea, div, prelude::*, px,
};
use ipc::{Mode, PathSpec, Request, Response};
use search_ui::{
    FileIndexModel, Finder, FinderEvent, GoToLine, GotoEvent, ListPicker, ListPickerEvent, Palette,
    PaletteEvent, SearchEvent, SearchPanel,
};
use terminal::{OpenPath, Terminal};
use theme::{Config, SidebarPosition, Theme};
use workspace::{
    Axis, DropZone, ItemFactory, ItemHandle, Open, PaneId, PathTints, Workspace, WorkspaceEvent,
};

use crate::{
    CommandPalette, FileHistory, FindFiles, FindInFiles, FocusFiles, FocusGit, GoToLine as GoToLineAction, IpcMessage, NewTerminal, NewTerminalTab, OpenFile,
    OpenFolder, Quit, ShowHistory, ToggleSidebar, ToggleSidebarPosition,
    state::{self, MAX_SIDEBAR, MIN_SIDEBAR},
};

const TITLEBAR_HEIGHT: f32 = 36.;
const STATUSBAR_HEIGHT: f32 = 24.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Files,
    Search,
    Git,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OverlayKind {
    Finder,
    Palette,
    Goto,
    List,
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
        window.on_window_should_close(cx, move |window, cx| {
            closing.update(cx, |ws, cx| ws.request_window_close(window, cx))
        });
        let saved = state::current(cx);
        let lsp = LspStore::try_global(cx);
        let mut subscriptions = vec![
            cx.observe(&workspace, |this, _, cx| {
                this.follow_active_file(cx);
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
        if let Some(store) = &self.lsp {
            let root = folder.clone();
            store.update(cx, |store, cx| store.set_root(root, cx));
        }
        self.followed = None;
        state::update(cx, |state| state.last_root = Some(folder));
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
            GitPanelEvent::OpenDiff { path, mode } => self.open_diff(path.clone(), *mode, window, cx),
            GitPanelEvent::OpenFile(path) => self.open_path(path, Open::Tab, None, true, window, cx),
            GitPanelEvent::ShowHistory(file) => self.open_history(file.clone(), window, cx),
        }
    }

    fn open_diff(&mut self, path: PathBuf, mode: DiffMode, window: &mut Window, cx: &mut Context<Self>) {
        let key = DiffView::key(&path, mode);
        if self
            .workspace
            .update(cx, |ws, cx| ws.focus_key(&key, window, cx))
        {
            return;
        }
        let Some(model) = self.git.clone() else { return };
        let view = cx.new(|cx| DiffView::new(model, path, mode, cx));
        self.workspace
            .update(cx, |ws, cx| ws.open_item(Box::new(view), Open::Tab, true, window, cx));
    }

    // the history of the repository, or of one file (absolute path)
    fn open_history(&mut self, file: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.git.clone() else { return };
        let Some(workdir) = model.read(cx).workdir().map(Path::to_path_buf) else {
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
        self.workspace
            .update(cx, |ws, cx| ws.open_item(Box::new(view), Open::Tab, true, window, cx));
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
        let Some(model) = self.git.clone() else { return };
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
            && self
                .workspace
                .update(cx, |ws, cx| ws.focus_path(&canonical, keep, focus, window, cx))
        {
            if let Some((line, col, len)) = at {
                let item = self.workspace.read(cx).active_item().map(|i| i.boxed_clone());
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
        Some(Target { path, line, col, len: 0 })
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
            Some(open) => open.restore,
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

    fn workspace_symbols(&mut self, _: &WorkspaceSymbols, window: &mut Window, cx: &mut Context<Self>) {
        let near = self
            .workspace
            .read(cx)
            .active_item()
            .and_then(|item| item.path(cx));
        let from = self.current_target(cx);
        match editor::workspace_symbols(near, from, cx) {
            Some(spec) => self.show_list_picker(spec, window, cx),
            None => self.lsp_notices.push(("No language server is running".into(), false)),
        }
        cx.notify();
    }

    // every diagnostic of the workspace, errors first
    fn show_diagnostics(&mut self, _: &ShowDiagnostics, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = self.lsp.clone() else { return };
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
                let target = Target { path, line, col, len: 0 };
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
            self.lsp_notices.push(("No problems in the workspace".into(), false));
            cx.notify();
            return;
        }
        let spec = PickerSpec { placeholder: "Problems in the workspace".into(), source: PickerSource::Static(items) };
        self.show_list_picker(spec, window, cx);
    }

    // overlays

    fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(overlay) = self.overlay.take() else {
            return;
        };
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
            Some(open) => Some(open.restore),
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
        self.show_overlay(OverlayKind::Finder, finder.into(), subscription, restore, cx);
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
        self.show_overlay(OverlayKind::Palette, palette.into(), subscription, restore, cx);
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
                    let item = this.workspace.read(cx).active_item().map(|i| i.boxed_clone());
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
            SearchEvent::Open { path, line, col, len } => {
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
                let shown = self
                    .workspace
                    .update(cx, |ws, cx| ws.focus_path(&canonical, true, true, window, cx));
                if shown {
                    let item = self.workspace.read(cx).active_item().map(|i| i.boxed_clone());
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
        let terminal = match Terminal::spawn(cwd, cx) {
            Ok(terminal) => terminal,
            Err(err) => {
                eprintln!("cannot start the terminal: {err}");
                return;
            }
        };
        cx.subscribe_in(
            &terminal,
            window,
            |this, _, event: &OpenPath, window, cx| {
                let spec = PathSpec {
                    path: event.path.to_string_lossy().into_owned(),
                    line: event.line,
                    col: event.col,
                };
                if let Err(err) = this.open_files(&[spec], Mode::Tab, None, None, window, cx) {
                    eprintln!("{err}");
                }
            },
        )
        .detach();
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
            .gap_2()
            .child(title)
            .children(branch.map(|b| div().text_xs().opacity(0.7).child(b)))
    }

    fn sidebar(&mut self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let width = self.sidebar_width;
        let git_panel = self.git_panel.clone().filter(|_| self.sidebar_tab == SidebarTab::Git);
        let search = self.search.clone().filter(|_| self.sidebar_tab == SidebarTab::Search);
        let body = match (&self.panel, git_panel) {
            _ if search.is_some() => {
                let search = search.unwrap();
                search.update(cx, |panel, _| panel.set_width(width));
                div().size_full().child(search).into_any_element()
            }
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
        let changes = self
            .git
            .as_ref()
            .map_or(0, |g| {
                let sections = &g.read(cx).sections;
                sections.staged.len() + sections.changes.len() + sections.conflicts.len()
            });
        let tab = |id: &'static str, icon: &'static str, which: SidebarTab, badge: usize, cx: &mut Context<Self>| {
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
            .child(tab("tab-files", "icons/files.svg", SidebarTab::Files, 0, cx))
            .child(tab("tab-search", "icons/search.svg", SidebarTab::Search, 0, cx))
            .child(tab("tab-git", "icons/git-branch.svg", SidebarTab::Git, changes, cx))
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

    fn git_status_items(&self, theme: &Theme, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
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
                        .child(gpui::svg().path("icons/git-branch.svg").size(px(12.)).text_color(muted))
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
                        .child(gpui::svg().path("icons/sync.svg").size(px(12.)).text_color(muted)),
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
                    .child(div().flex_1().min_w_0().overflow_hidden().child(text.clone()))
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
    fn lsp_status_items(&self, theme: &Theme, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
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
                let what = if s.state == ServerState::Failed { "stopped" } else { "restarting" };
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
                    |svg, delta| svg.with_transformation(gpui::Transformation::rotate(gpui::percentage(delta))),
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
                                .text_color(if warnings > 0 { theme.diag_warning } else { muted })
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
                .children((!down.is_empty()).then(|| {
                    div().text_color(theme.diag_warning).child(down.join(", "))
                })),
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
                .text_color(if notice.error { theme.git_deleted } else { theme.fg })
                .child(div().flex_1().min_w_0().overflow_hidden().child(notice.text))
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

    fn statusbar(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement {
        let item = self.workspace.read(cx).active_item();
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

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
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
            .on_action(cx.listener(Self::workspace_symbols))
            .on_action(cx.listener(Self::show_diagnostics))
            .on_action(cx.listener(|this, _: &NavigateBack, window, cx| {
                this.navigate_history(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NavigateForward, window, cx| {
                this.navigate_history(false, window, cx)
            }))
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                    this.resize_sidebar(event, window, cx)
                }),
            )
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
            r.open_files(&[spec(&dir.join("a.rs"))], Mode::Tab, None, None, w, cx).unwrap()
        });
        root.update_in(vcx, |r, w, cx| r.new_terminal(None, Some(Axis::Horizontal), w, cx));
        let ids = panes(vcx);
        assert_eq!(ids.len(), 2);
        assert_eq!(titles(vcx, ids[0]), ["a.rs"]);
        assert_eq!(titles(vcx, ids[1]).len(), 1);
        let origin = ws.read_with(vcx, |ws, cx| ws.active_item().unwrap().origin_id(cx)).unwrap();

        // `neu b.rs` and the explorer both add a tab to the editor pane
        root.update_in(vcx, |r, w, cx| {
            r.open_files(&[spec(&dir.join("b.rs"))], Mode::Tab, Some(origin), None, w, cx).unwrap()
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
        root.update_in(vcx, |r, w, cx| r.open_path(&dir.join("d.rs"), Open::Tab, None, true, w, cx));
        assert_eq!(titles(vcx, ids[0]).len(), 3);
        assert_eq!(ws.read_with(vcx, |ws, _| ws.preview_ix(ids[0])), None);

        // `neu -s` splits right of the origin terminal
        root.update_in(vcx, |r, w, cx| {
            r.open_files(&[spec(&dir.join("c.rs"))], Mode::Split, Some(origin), None, w, cx).unwrap()
        });
        let ids = panes(vcx);
        assert_eq!(ids.len(), 3);
        assert_eq!(titles(vcx, ids[2]), ["c.rs"]);
        assert_eq!(titles(vcx, ids[0]).len(), 3);

        let _ = fs::remove_dir_all(&dir);
    }
}
