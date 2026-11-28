use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use editor::{Buffer, LineInput, LineInputEvent};
use futures::StreamExt;
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Pixels,
    Point, PromptLevel, ScrollStrategy, SharedString, Subscription, Task, UniformListScrollHandle,
    Window, actions, px,
};
use workspace::Open;

use crate::{
    ops::{self, MoveError},
    reader::read_dir,
    status::{StatusMap, propagate},
    tree::{Kind, Row, Tree},
    watcher::{self, Watcher},
};

pub const ROW_HEIGHT: f32 = 24.;
pub const INDENT: f32 = 14.;
pub const PAD: f32 = 8.;
pub(crate) const NEW_ROW: &str = "\u{0}new";

actions!(
    files,
    [
        SelectPrev,
        SelectNext,
        CollapseOrParent,
        ExpandOrChild,
        Activate,
        RenameSelected,
        DeleteSelected,
        NewFileInSelected,
        LeavePanel,
        ConfirmEdit,
        CancelEdit
    ]
);

pub fn init(cx: &mut App) {
    use gpui::KeyBinding;
    let panel = Some("FilesPanel");
    let edit = Some("FilesEdit");
    cx.bind_keys([
        KeyBinding::new("up", SelectPrev, panel),
        KeyBinding::new("down", SelectNext, panel),
        KeyBinding::new("left", CollapseOrParent, panel),
        KeyBinding::new("right", ExpandOrChild, panel),
        KeyBinding::new("enter", Activate, panel),
        KeyBinding::new("f2", RenameSelected, panel),
        KeyBinding::new("cmd-backspace", DeleteSelected, panel),
        KeyBinding::new("cmd-n", NewFileInSelected, panel),
        KeyBinding::new("escape", LeavePanel, panel),
        KeyBinding::new("enter", ConfirmEdit, edit),
        KeyBinding::new("escape", CancelEdit, edit),
    ]);
}

pub enum FilesEvent {
    Open { path: PathBuf, how: Open },
    OpenTerminal(PathBuf),
    HideIgnoredChanged(bool),
    // something in the repository changed, so its status should be read again
    GitChanged,
    // paths the watcher saw change outside `.git` and the ignored ones, for file indexes
    PathsChanged(Vec<PathBuf>),
    // show the history of this file
    History(PathBuf),
    // escape pressed, give the focus back to the editors
    Leave,
}

impl EventEmitter<FilesEvent> for FilesPanel {}

pub(crate) enum EditKind {
    Rename(PathBuf),
    New { dir: PathBuf, kind: Kind },
}

pub(crate) struct Edit {
    pub kind: EditKind,
    pub input: Entity<LineInput>,
    _subscriptions: Vec<Subscription>,
}

pub(crate) struct Menu {
    pub position: Point<Pixels>,
    pub path: PathBuf,
    pub kind: Kind,
}

pub struct FilesPanel {
    pub(crate) tree: Tree,
    // repository top for gitignore rules, the root itself outside a repository
    top: PathBuf,
    pub(crate) rows: Vec<Row>,
    pub(crate) selected: Option<PathBuf>,
    pub(crate) focus: FocusHandle,
    pub(crate) scroll: UniformListScrollHandle,
    loading: HashMap<PathBuf, bool>,
    pub(crate) status: Arc<StatusMap>,
    status_running: bool,
    status_again: bool,
    pub(crate) edit: Option<Edit>,
    pub(crate) error: Option<SharedString>,
    pub(crate) menu: Option<Menu>,
    pub(crate) drop_target: Option<PathBuf>,
    hover_expand: Option<Task<()>>,
    typeahead: String,
    typeahead_at: Instant,
    pending_reveal: Option<PathBuf>,
    pub(crate) width: Pixels,
    // refreshed every render, rows read it to pick the selection style
    pub(crate) has_focus: bool,
    _watcher: Option<Watcher>,
    _watch_task: Option<Task<()>>,
}

impl FilesPanel {
    pub fn new(root: PathBuf, hide_ignored: bool, width: Pixels, cx: &mut Context<Self>) -> Self {
        let top = git::find_repo_root(&root).unwrap_or_else(|| root.clone());
        let mut tree = Tree::new(root.clone());
        tree.set_hide_ignored(hide_ignored);
        let mut this = Self {
            tree,
            top,
            rows: Vec::new(),
            selected: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            loading: HashMap::new(),
            status: Arc::default(),
            status_running: false,
            status_again: false,
            edit: None,
            error: None,
            menu: None,
            drop_target: None,
            hover_expand: None,
            typeahead: String::new(),
            typeahead_at: Instant::now(),
            pending_reveal: None,
            width,
            has_focus: false,
            _watcher: None,
            _watch_task: None,
        };
        this.load_dir(root.clone(), cx);
        this.refresh_status(cx);
        this.start_watching(&root, cx);
        this
    }

    pub fn root(&self) -> &Path {
        self.tree.root()
    }

    pub fn hide_ignored(&self) -> bool {
        self.tree.hide_ignored()
    }

    pub fn set_width(&mut self, width: Pixels) {
        self.width = width;
    }

    // loading

    fn load_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if let Some(again) = self.loading.get_mut(&dir) {
            *again = true;
            return;
        }
        self.loading.insert(dir.clone(), false);
        let top = self.top.clone();
        let parent_ignored = self.tree.is_ignored(&dir);
        cx.spawn(async move |this, cx| {
            let (read_top, read_dir_path) = (top, dir.clone());
            let result = cx
                .background_spawn(async move {
                    read_dir(&read_top, &read_dir_path, parent_ignored, true)
                })
                .await;
            this.update(cx, |this, cx| this.finish_load(dir, result.ok(), cx))
                .ok();
        })
        .detach();
    }

    fn finish_load(
        &mut self,
        dir: PathBuf,
        entries: Option<Vec<crate::tree::RawEntry>>,
        cx: &mut Context<Self>,
    ) {
        let again = self.loading.remove(&dir).unwrap_or(false);
        if self.tree.contains(&dir) || dir == self.tree.root() {
            self.tree.set_children(&dir, entries.unwrap_or_default());
        }
        // a reveal reaches deeper as each level shows up
        if let Some(path) = self.pending_reveal.clone() {
            self.tree.expand_to(&path);
        }
        self.rebuild_rows();
        for next in self.tree.unloaded_expanded() {
            self.load_dir(next, cx);
        }
        if again {
            self.load_dir(dir, cx);
        }
        self.try_reveal();
        cx.notify();
    }

    pub(crate) fn rebuild_rows(&mut self) {
        let mut rows = self.tree.rows();
        if let Some(Edit {
            kind: EditKind::New { dir, kind },
            ..
        }) = &self.edit
        {
            let slot = if dir == self.tree.root() {
                Some((0, 0))
            } else {
                rows.iter()
                    .position(|r| r.path == *dir)
                    .map(|ix| (ix + 1, rows[ix].depth + 1))
            };
            if let Some((ix, depth)) = slot {
                rows.insert(
                    ix,
                    Row {
                        path: dir.join(NEW_ROW),
                        name: String::new(),
                        depth,
                        kind: *kind,
                        expanded: false,
                        ignored: false,
                        loading: false,
                    },
                );
            }
        }
        self.rows = rows;
    }

    // reloads every known directory and the git status
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        for dir in self.tree.loaded_dirs() {
            self.load_dir(dir, cx);
        }
        self.refresh_status(cx);
    }

    pub fn refresh_status(&mut self, cx: &mut Context<Self>) {
        if self.status_running {
            self.status_again = true;
            return;
        }
        self.status_running = true;
        let root = self.tree.root().to_path_buf();
        cx.spawn(async move |this, cx| {
            loop {
                let scan_root = root.clone();
                let map = cx
                    .background_spawn(async move {
                        git::read_status(&scan_root)
                            .map(|repo| propagate(&repo, &scan_root))
                            .unwrap_or_default()
                    })
                    .await;
                // keep runs apart when files change in bursts
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let again = this.update(cx, |this, cx| {
                    this.status = Arc::new(map);
                    cx.notify();
                    std::mem::take(&mut this.status_again)
                });
                if !matches!(again, Ok(true)) {
                    this.update(cx, |this, _| this.status_running = false).ok();
                    break;
                }
            }
        })
        .detach();
    }

    // watcher

    fn start_watching(&mut self, root: &Path, cx: &mut Context<Self>) {
        let (watcher, mut rx) = match watcher::watch(root) {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("cannot watch {}: {err}", root.display());
                return;
            }
        };
        self._watcher = Some(watcher);
        self._watch_task = Some(cx.spawn(async move |this, cx| {
            while let Some(first) = rx.next().await {
                let mut paths: HashSet<PathBuf> = first.into_iter().collect();
                let started = Instant::now();
                // wait for the burst to settle, but never starve the refresh
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let mut more = false;
                    while let Ok(next) = rx.try_recv() {
                        paths.extend(next);
                        more = true;
                    }
                    if !more || started.elapsed() > Duration::from_secs(1) {
                        break;
                    }
                }
                if this
                    .update(cx, |this, cx| this.on_fs_changed(paths, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn on_fs_changed(&mut self, paths: HashSet<PathBuf>, cx: &mut Context<Self>) {
        let changed: Vec<PathBuf> = paths.into_iter().collect();
        Buffer::sync_with_disk(&changed, cx);

        let mut reload = HashSet::new();
        let mut reload_all = false;
        let mut status = false;
        for path in &changed {
            if !watcher::is_relevant_git_path(path) {
                continue;
            }
            if path.file_name().is_some_and(|n| n == ".gitignore") {
                reload_all = true;
            }
            if !self.tree.is_ignored(path) {
                status = true;
            }
            if let Some(parent) = path.parent()
                && self.tree.is_loaded(parent)
            {
                reload.insert(parent.to_path_buf());
            }
        }
        if reload_all {
            reload.extend(self.tree.loaded_dirs());
        }
        for dir in reload {
            self.load_dir(dir, cx);
        }
        if status {
            self.refresh_status(cx);
            cx.emit(FilesEvent::GitChanged);
        }
        let visible: Vec<PathBuf> = changed
            .into_iter()
            .filter(|p| !p.components().any(|c| c.as_os_str() == ".git"))
            .filter(|p| !self.tree.is_ignored(p))
            .collect();
        if !visible.is_empty() {
            cx.emit(FilesEvent::PathsChanged(visible));
        }
    }

    // selection and reveal

    pub(crate) fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.rows.iter().position(|r| r.path == *selected)
    }

    pub(crate) fn select(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(ix) = self.rows.iter().position(|r| r.path == path) {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Top);
        }
        self.selected = Some(path);
        cx.notify();
    }

    // expands the ancestors of a file, selects it and scrolls it into view
    pub fn reveal(&mut self, path: &Path, cx: &mut Context<Self>) {
        if !path.starts_with(self.tree.root()) || path == self.tree.root() {
            return;
        }
        let dirs = self.tree.expand_to(path);
        for dir in dirs {
            if !self.tree.is_loaded(&dir) {
                self.load_dir(dir, cx);
            }
        }
        self.selected = Some(path.to_path_buf());
        self.pending_reveal = Some(path.to_path_buf());
        self.rebuild_rows();
        self.try_reveal();
        cx.notify();
    }

    fn try_reveal(&mut self) {
        let Some(path) = self.pending_reveal.clone() else {
            return;
        };
        if let Some(ix) = self.rows.iter().position(|r| r.path == path) {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
            self.pending_reveal = None;
        } else if self.loading.is_empty() && self.tree.unloaded_expanded().is_empty() {
            // hidden or gone, nothing more to wait for
            self.pending_reveal = None;
        }
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let ix = match self.selected_index() {
            Some(ix) => (ix as isize + delta).clamp(0, self.rows.len() as isize - 1) as usize,
            None => 0,
        };
        let path = self.rows[ix].path.clone();
        self.select(path, cx);
    }

    pub(crate) fn toggle_dir(&mut self, path: &Path, cx: &mut Context<Self>) {
        let expand = !self.tree.is_expanded(path);
        self.set_expanded(path, expand, cx);
    }

    pub(crate) fn set_expanded(&mut self, path: &Path, expand: bool, cx: &mut Context<Self>) {
        self.tree.set_expanded(path, expand);
        if expand {
            self.load_dir(path.to_path_buf(), cx);
        }
        self.rebuild_rows();
        cx.notify();
    }

    pub(crate) fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.tree.collapse_all();
        self.rebuild_rows();
        cx.notify();
    }

    pub(crate) fn toggle_hide_ignored(&mut self, cx: &mut Context<Self>) {
        let hide = !self.tree.hide_ignored();
        self.tree.set_hide_ignored(hide);
        self.rebuild_rows();
        cx.emit(FilesEvent::HideIgnoredChanged(hide));
        cx.notify();
    }

    // keyboard

    pub(crate) fn on_select_prev(&mut self, cx: &mut Context<Self>) {
        if self.edit.is_none() {
            self.move_selection(-1, cx);
        }
    }

    pub(crate) fn on_select_next(&mut self, cx: &mut Context<Self>) {
        if self.edit.is_none() {
            self.move_selection(1, cx);
        }
    }

    pub(crate) fn on_collapse_or_parent(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.selected_index().filter(|_| self.edit.is_none()) else {
            return;
        };
        let row = self.rows[ix].clone();
        if row.kind == Kind::Dir && row.expanded {
            self.set_expanded(&row.path, false, cx);
        } else if let Some(parent) = row.path.parent()
            && parent != self.tree.root()
        {
            self.select(parent.to_path_buf(), cx);
        }
    }

    pub(crate) fn on_expand_or_child(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.selected_index().filter(|_| self.edit.is_none()) else {
            return;
        };
        let row = self.rows[ix].clone();
        if row.kind != Kind::Dir {
            return;
        }
        if !row.expanded {
            self.set_expanded(&row.path, true, cx);
        } else if let Some(child) = self.rows.get(ix + 1).filter(|c| c.depth > row.depth) {
            let path = child.path.clone();
            self.select(path, cx);
        }
    }

    pub(crate) fn on_activate(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.selected_index().filter(|_| self.edit.is_none()) else {
            return;
        };
        let row = self.rows[ix].clone();
        match row.kind {
            Kind::Dir => self.toggle_dir(&row.path, cx),
            Kind::File => cx.emit(FilesEvent::Open {
                path: row.path,
                how: Open::Tab,
            }),
        }
    }

    // typing a name jumps to the first entry starting with it
    pub(crate) fn type_ahead(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if self.edit.is_some()
            || key.modifiers.platform
            || key.modifiers.control
            || key.modifiers.alt
        {
            return;
        }
        let Some(text) = key
            .key_char
            .as_deref()
            .filter(|t| !t.is_empty() && t.chars().all(|c| !c.is_control()))
        else {
            return;
        };
        if self.typeahead_at.elapsed() > Duration::from_millis(800) {
            self.typeahead.clear();
        }
        self.typeahead.push_str(&text.to_lowercase());
        self.typeahead_at = Instant::now();
        let hit = self
            .rows
            .iter()
            .find(|r| r.name.to_lowercase().starts_with(&self.typeahead))
            .map(|r| r.path.clone());
        if let Some(path) = hit {
            self.select(path, cx);
        }
    }

    // mouse

    pub(crate) fn row_clicked(
        &mut self,
        path: &Path,
        kind: Kind,
        clicks: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        self.cancel_edit(window, cx);
        window.focus(&self.focus);
        self.selected = Some(path.to_path_buf());
        match kind {
            // the second click of a double click must not toggle back
            Kind::Dir if clicks < 2 => self.toggle_dir(path, cx),
            // a single click previews, a double click keeps the tab
            Kind::File => cx.emit(FilesEvent::Open {
                path: path.to_path_buf(),
                how: if clicks >= 2 {
                    Open::Tab
                } else {
                    Open::Preview
                },
            }),
            Kind::Dir => {}
        }
        cx.notify();
    }

    pub(crate) fn open_menu(
        &mut self,
        position: Point<Pixels>,
        path: PathBuf,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_edit(window, cx);
        window.focus(&self.focus);
        if path != self.tree.root() {
            self.selected = Some(path.clone());
        }
        self.menu = Some(Menu {
            position,
            path,
            kind,
        });
        cx.notify();
    }

    // folder a new entry or a drop lands in for this path
    pub(crate) fn dir_for(&self, path: &Path, kind: Kind) -> PathBuf {
        if kind == Kind::Dir {
            path.to_path_buf()
        } else {
            path.parent().unwrap_or(self.tree.root()).to_path_buf()
        }
    }

    // drag and drop

    pub(crate) fn drag_over(
        &mut self,
        position: Point<Pixels>,
        top: Pixels,
        cx: &mut Context<Self>,
    ) {
        let offset = self.scroll.0.borrow().base_handle.offset().y;
        let rel = position.y - top - offset;
        let hit = (rel >= px(0.)).then(|| (rel / px(ROW_HEIGHT)) as usize);
        let row = hit.and_then(|ix| self.rows.get(ix));
        let target = match row {
            Some(row) if row.path.file_name().is_some_and(|n| n == NEW_ROW) => return,
            Some(row) => self.dir_for(&row.path, row.kind),
            None => self.tree.root().to_path_buf(),
        };
        if self.drop_target.as_ref() == Some(&target) {
            return;
        }
        self.drop_target = Some(target.clone());
        self.hover_expand = None;
        if self.tree.kind(&target) == Some(Kind::Dir) && !self.tree.is_expanded(&target) {
            self.hover_expand = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(600))
                    .await;
                this.update(cx, |this, cx| {
                    if this.drop_target.as_ref() == Some(&target) {
                        this.set_expanded(&target, true, cx);
                    }
                })
                .ok();
            }));
        }
        cx.notify();
    }

    // moves or copies the dropped paths into the hovered folder
    pub(crate) fn dropped(&mut self, sources: Vec<PathBuf>, copy: bool, cx: &mut Context<Self>) {
        let target = self
            .drop_target
            .take()
            .unwrap_or_else(|| self.tree.root().to_path_buf());
        self.hover_expand = None;
        cx.notify();
        if sources.is_empty() {
            return;
        }
        let dest = target.clone();
        cx.spawn(async move |this, cx| {
            let results = cx
                .background_spawn(async move {
                    sources
                        .into_iter()
                        .map(|src| transfer(&src, &dest, copy))
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| this.finish_transfer(target, results, cx))
                .ok();
        })
        .detach();
    }

    fn finish_transfer(
        &mut self,
        target: PathBuf,
        results: Vec<Result<Transfer, String>>,
        cx: &mut Context<Self>,
    ) {
        let mut touched = vec![target.clone()];
        let mut last = None;
        for result in results {
            match result {
                Ok(done) => {
                    if done.moved {
                        Buffer::path_moved(&done.from, &done.to, cx);
                    }
                    if let Some(parent) = done.from.parent() {
                        touched.push(parent.to_path_buf());
                    }
                    last = Some(done.to);
                }
                Err(message) if message.is_empty() => {}
                Err(message) => self.error = Some(message.into()),
            }
        }
        self.after_change(&touched, cx);
        if let Some(path) = last {
            self.set_expanded(&target, true, cx);
            self.select(path, cx);
        }
    }

    // reloads the folders around changed paths and tells open editors
    pub(crate) fn after_change(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        Buffer::sync_with_disk(paths, cx);
        let mut dirs = HashSet::new();
        for path in paths {
            if self.tree.is_loaded(path) {
                dirs.insert(path.clone());
            }
            if let Some(parent) = path.parent()
                && self.tree.is_loaded(parent)
            {
                dirs.insert(parent.to_path_buf());
            }
        }
        for dir in dirs {
            self.load_dir(dir, cx);
        }
        self.refresh_status(cx);
    }

    // inline editing

    pub(crate) fn start_new(
        &mut self,
        dir: PathBuf,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        if dir != self.tree.root() {
            self.tree.set_expanded(&dir, true);
            if !self.tree.is_loaded(&dir) {
                self.load_dir(dir.clone(), cx);
            }
        }
        let placeholder = if kind == Kind::Dir {
            "Folder name"
        } else {
            "File name"
        };
        self.begin_edit(
            EditKind::New { dir, kind },
            "",
            0..0,
            placeholder,
            window,
            cx,
        );
        self.rebuild_rows();
        if let Some(ix) = self
            .rows
            .iter()
            .position(|r| r.path.file_name().is_some_and(|n| n == NEW_ROW))
        {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
    }

    pub(crate) fn start_rename(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            return;
        };
        let stem = match name.rfind('.') {
            Some(dot) if dot > 0 => name[..dot].chars().count(),
            _ => name.chars().count(),
        };
        if let Some(ix) = self.rows.iter().position(|r| r.path == path) {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
        self.begin_edit(EditKind::Rename(path), &name, 0..stem, "Name", window, cx);
        self.rebuild_rows();
    }

    fn begin_edit(
        &mut self,
        kind: EditKind,
        text: &str,
        select: Range<usize>,
        placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit = None;
        self.error = None;
        let input = cx.new(|cx| LineInput::new("LineInput", placeholder, cx));
        input.update(cx, |input, cx| {
            input.set_text(text, cx);
            input.select(select, cx);
        });
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle);
        let blur = cx.on_focus_out(&handle, window, |this, _, window, cx| {
            this.cancel_edit(window, cx)
        });
        let typed = cx.subscribe(&input, |this, _, _: &LineInputEvent, cx| {
            this.error = None;
            cx.notify();
        });
        self.edit = Some(Edit {
            kind,
            input,
            _subscriptions: vec![blur, typed],
        });
        cx.notify();
    }

    pub(crate) fn cancel_edit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.edit.take().is_some() {
            self.error = None;
            self.rebuild_rows();
            cx.notify();
        }
    }

    pub(crate) fn confirm_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.edit else { return };
        let name = edit.input.read(cx).text();
        let (dir, renaming) = match &edit.kind {
            EditKind::Rename(path) => (
                path.parent().unwrap_or(self.tree.root()).to_path_buf(),
                Some(path.clone()),
            ),
            EditKind::New { dir, .. } => (dir.clone(), None),
        };
        if let Err(err) = ops::validate_name(&name, &dir, renaming.as_deref()) {
            self.error = Some(err.to_string().into());
            cx.notify();
            return;
        }
        let target = dir.join(&name);
        let result = match &edit.kind {
            EditKind::Rename(from) if *from == target => Ok(()),
            EditKind::Rename(from) => std::fs::rename(from, &target),
            EditKind::New {
                kind: Kind::Dir, ..
            } => std::fs::create_dir(&target),
            EditKind::New { .. } => std::fs::File::create_new(&target).map(drop),
        };
        if let Err(err) = result {
            self.error = Some(format!("{err}").into());
            cx.notify();
            return;
        }
        let created_file = matches!(
            &edit.kind,
            EditKind::New {
                kind: Kind::File,
                ..
            }
        );
        if let Some(from) = &renaming
            && *from != target
        {
            Buffer::path_moved(from, &target, cx);
        }
        self.edit = None;
        self.error = None;
        window.focus(&self.focus);
        self.after_change(std::slice::from_ref(&target), cx);
        if let Some(from) = renaming {
            self.after_change(&[from], cx);
        }
        self.rebuild_rows();
        self.selected = Some(target.clone());
        self.pending_reveal = Some(target.clone());
        if created_file {
            cx.emit(FilesEvent::Open {
                path: target,
                how: Open::Tab,
            });
        }
        cx.notify();
    }

    // delete, duplicate and friends

    pub(crate) fn delete(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Move \"{name}\" to the Trash?"),
            Some("You can restore it from the Trash."),
            &["Move to Trash", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if !matches!(answer.await, Ok(0)) {
                return;
            }
            let target = path.clone();
            let result = cx
                .background_spawn(async move { trash::delete(&target) })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(()) => this.after_change(&[path], cx),
                Err(err) => {
                    this.error = Some(format!("Cannot move to the Trash: {err}").into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn duplicate(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.menu = None;
        let source = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let target = ops::copy_name(&source, ops::exists);
                    ops::copy_recursive(&source, &target).map(|()| target)
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(target) => {
                    this.after_change(std::slice::from_ref(&target), cx);
                    this.selected = Some(target.clone());
                    this.pending_reveal = Some(target);
                }
                Err(err) => {
                    this.error = Some(format!("Cannot duplicate: {err}").into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn copy_path(&mut self, path: &Path, relative: bool, cx: &mut Context<Self>) {
        self.menu = None;
        let text = if relative {
            path.strip_prefix(self.tree.root()).unwrap_or(path)
        } else {
            path
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
            text.to_string_lossy().into_owned(),
        ));
        cx.notify();
    }
}

impl Focusable for FilesPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

pub(crate) struct Transfer {
    pub from: PathBuf,
    pub to: PathBuf,
    pub moved: bool,
}

// one dropped path: move it, or copy it when asked or when it comes from outside
fn transfer(src: &Path, dest_dir: &Path, copy: bool) -> Result<Transfer, String> {
    let name = src.display().to_string();
    if copy {
        return ops::copy_into(src, dest_dir)
            .map(|to| Transfer {
                from: src.to_path_buf(),
                to,
                moved: false,
            })
            .map_err(|err| format!("Cannot copy {name}: {err}"));
    }
    match ops::checked_move_target(src, dest_dir) {
        Ok(to) => ops::move_entry(src, &to)
            .map(|()| Transfer {
                from: src.to_path_buf(),
                to,
                moved: true,
            })
            .map_err(|err| format!("Cannot move {name}: {err}")),
        Err(MoveError::SameFolder) => Err(String::new()),
        Err(err) => Err(err.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::fs;
    use theme::Theme;

    fn tree_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("neu-panel-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/deep")).unwrap();
        fs::create_dir_all(dir.join("docs")).unwrap();
        fs::write(dir.join("src/deep/lib.rs"), "").unwrap();
        fs::write(dir.join("src/main.rs"), "").unwrap();
        fs::write(dir.join("a.txt"), "").unwrap();
        fs::canonicalize(dir).unwrap()
    }

    fn names(panel: &Entity<FilesPanel>, cx: &mut TestAppContext) -> Vec<String> {
        panel.read_with(cx, |p, _| p.rows.iter().map(|r| r.name.clone()).collect())
    }

    fn open(root: &Path, cx: &mut TestAppContext) -> Entity<FilesPanel> {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let root = root.to_path_buf();
        let panel = cx.new(|cx| FilesPanel::new(root, false, px(260.), cx));
        cx.run_until_parked();
        panel
    }

    #[gpui::test]
    async fn lazy_load_expand_and_reveal(cx: &mut TestAppContext) {
        let root = tree_dir("reveal");
        let panel = open(&root, cx);
        assert_eq!(names(&panel, cx), ["docs", "src", "a.txt"]);
        panel.update(cx, |p, cx| p.reveal(&root.join("src/deep/lib.rs"), cx));
        cx.run_until_parked();
        assert_eq!(
            names(&panel, cx),
            ["docs", "src", "deep", "lib.rs", "main.rs", "a.txt"]
        );
        let selected = panel.read_with(cx, |p, _| p.selected.clone());
        assert_eq!(selected, Some(root.join("src/deep/lib.rs")));
        panel.update(cx, |p, cx| p.collapse_all(cx));
        assert_eq!(names(&panel, cx), ["docs", "src", "a.txt"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[gpui::test]
    async fn drop_moves_and_copies(cx: &mut TestAppContext) {
        let root = tree_dir("drop");
        let panel = open(&root, cx);
        panel.update(cx, |p, _| p.drop_target = Some(root.join("docs")));
        panel.update(cx, |p, cx| p.dropped(vec![root.join("a.txt")], false, cx));
        cx.run_until_parked();
        assert!(!root.join("a.txt").exists() && root.join("docs/a.txt").exists());
        // alt copies and picks a free name
        panel.update(cx, |p, _| p.drop_target = Some(root.join("docs")));
        panel.update(cx, |p, cx| {
            p.dropped(vec![root.join("docs/a.txt")], true, cx)
        });
        cx.run_until_parked();
        assert!(root.join("docs/a.txt").exists() && root.join("docs/a copy.txt").exists());
        // a folder into itself is refused and nothing moves
        panel.update(cx, |p, _| p.drop_target = Some(root.join("src/deep")));
        panel.update(cx, |p, cx| p.dropped(vec![root.join("src")], false, cx));
        cx.run_until_parked();
        assert!(root.join("src/main.rs").exists());
        let error = panel.read_with(cx, |p, _| p.error.clone());
        assert!(error.is_some());
        let _ = fs::remove_dir_all(&root);
    }

    #[gpui::test]
    async fn create_and_rename_validate_names(cx: &mut TestAppContext) {
        let root = tree_dir("edit");
        cx.update(|cx| cx.set_global(Theme::dark()));
        let (panel, vcx) =
            cx.add_window_view(|_, cx| FilesPanel::new(root.clone(), false, px(260.), cx));
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            panel.update(cx, |p, cx| {
                p.start_new(root.clone(), Kind::File, window, cx)
            });
        });
        // an existing name keeps the editor open with an error
        vcx.update(|window, cx| {
            panel.update(cx, |p, cx| {
                p.edit
                    .as_ref()
                    .unwrap()
                    .input
                    .update(cx, |i, cx| i.set_text("a.txt", cx));
                p.confirm_edit(window, cx);
                assert!(p.error.is_some() && p.edit.is_some());
                p.edit
                    .as_ref()
                    .unwrap()
                    .input
                    .update(cx, |i, cx| i.set_text("fresh.md", cx));
                p.confirm_edit(window, cx);
                assert!(p.edit.is_none());
            });
        });
        assert!(root.join("fresh.md").exists());
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            panel.update(cx, |p, cx| {
                p.start_rename(root.join("fresh.md"), window, cx);
                p.edit
                    .as_ref()
                    .unwrap()
                    .input
                    .update(cx, |i, cx| i.set_text("renamed.md", cx));
                p.confirm_edit(window, cx);
            });
        });
        vcx.run_until_parked();
        assert!(root.join("renamed.md").exists() && !root.join("fresh.md").exists());
        assert!(names(&panel, &mut vcx.clone()).contains(&"renamed.md".to_string()));
        let _ = fs::remove_dir_all(&root);
    }

    #[gpui::test]
    async fn keyboard_navigation_and_menu(cx: &mut TestAppContext) {
        let root = tree_dir("keys");
        cx.update(|cx| cx.set_global(Theme::dark()));
        let (panel, vcx) =
            cx.add_window_view(|_, cx| FilesPanel::new(root.clone(), false, px(260.), cx));
        vcx.run_until_parked();
        panel.update(vcx, |p, cx| {
            p.on_select_next(cx);
            p.on_select_next(cx);
            // docs, src: right expands src, left collapses it again
            p.on_expand_or_child(cx);
        });
        vcx.run_until_parked();
        assert_eq!(
            names(&panel, &mut vcx.clone()),
            ["docs", "src", "deep", "main.rs", "a.txt"]
        );
        panel.update(vcx, |p, cx| {
            p.on_expand_or_child(cx);
            assert_eq!(p.selected, Some(root.join("src/deep")));
            p.on_collapse_or_parent(cx);
            assert_eq!(p.selected, Some(root.join("src")));
            p.on_collapse_or_parent(cx);
        });
        assert_eq!(names(&panel, &mut vcx.clone()), ["docs", "src", "a.txt"]);
        vcx.update(|window, cx| {
            panel.update(cx, |p, cx| {
                p.open_menu(
                    gpui::point(px(40.), px(60.)),
                    root.join("a.txt"),
                    Kind::File,
                    window,
                    cx,
                )
            })
        });
        // drawing with the menu open must not panic
        vcx.run_until_parked();
        let _ = fs::remove_dir_all(&root);
    }
}
