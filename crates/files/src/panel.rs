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
    // the header button asks for a folder to add to the workspace
    AddFolder,
    // folders dropped from outside, to become roots
    AddRoots(Vec<PathBuf>),
    RemoveRoot(PathBuf),
    // the roots in their new order after a drag
    RootsReordered(Vec<PathBuf>),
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

// one workspace root: its tree, watcher and branch pill
pub(crate) struct RootTree {
    pub tree: Tree,
    // repository top for gitignore rules, the root itself outside a repository
    top: PathBuf,
    pub branch: Option<String>,
    _watcher: Option<Watcher>,
    _watch_task: Option<Task<()>>,
}

pub struct FilesPanel {
    pub(crate) roots: Vec<RootTree>,
    hide_ignored: bool,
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
}

impl FilesPanel {
    pub fn new(
        roots: Vec<PathBuf>,
        hide_ignored: bool,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            roots: Vec::new(),
            hide_ignored,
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
        };
        this.set_roots(roots, cx);
        this
    }

    pub fn roots(&self) -> Vec<PathBuf> {
        self.roots
            .iter()
            .map(|r| r.tree.root().to_path_buf())
            .collect()
    }

    pub fn hide_ignored(&self) -> bool {
        self.hide_ignored
    }

    // makes the panel show exactly these roots in this order, keeping the trees that stay
    pub fn set_roots(&mut self, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
        let mut old = std::mem::take(&mut self.roots);
        let mut fresh = Vec::new();
        for root in roots {
            match old.iter().position(|r| r.tree.root() == root) {
                Some(ix) => self.roots.push(old.remove(ix)),
                None => {
                    let top = git::find_repo_root(&root).unwrap_or_else(|| root.clone());
                    let mut tree = Tree::new(root.clone());
                    tree.set_hide_ignored(self.hide_ignored);
                    self.roots.push(RootTree {
                        tree,
                        top,
                        branch: None,
                        _watcher: None,
                        _watch_task: None,
                    });
                    fresh.push(root);
                }
            }
        }
        for root in fresh {
            self.load_dir(root.clone(), cx);
            self.start_watching(&root, cx);
        }
        // a selection inside a removed root is gone with it
        if self
            .selected
            .as_ref()
            .is_some_and(|s| self.root_index(s).is_none())
        {
            self.selected = None;
        }
        self.edit = None;
        self.menu = None;
        self.rebuild_rows();
        self.refresh_status(cx);
        cx.notify();
    }

    // the branch each root shows next to its name
    pub fn set_branches(&mut self, branches: &[(PathBuf, Option<String>)], cx: &mut Context<Self>) {
        let mut changed = false;
        for rt in &mut self.roots {
            let branch = branches
                .iter()
                .find(|(root, _)| root == rt.tree.root())
                .and_then(|(_, b)| b.clone());
            if rt.branch != branch {
                rt.branch = branch;
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    pub(crate) fn multi(&self) -> bool {
        self.roots.len() > 1
    }

    // the deepest root holding the path
    pub(crate) fn root_index(&self, path: &Path) -> Option<usize> {
        self.roots
            .iter()
            .enumerate()
            .filter(|(_, r)| path.starts_with(r.tree.root()))
            .max_by_key(|(_, r)| r.tree.root().components().count())
            .map(|(ix, _)| ix)
    }

    pub(crate) fn tree_for(&self, path: &Path) -> Option<&Tree> {
        self.root_index(path).map(|ix| &self.roots[ix].tree)
    }

    pub(crate) fn is_root(&self, path: &Path) -> bool {
        self.roots.iter().any(|r| r.tree.root() == path)
    }

    pub(crate) fn first_root(&self) -> PathBuf {
        self.roots
            .first()
            .map(|r| r.tree.root().to_path_buf())
            .unwrap_or_default()
    }

    // nested roots show the same folder twice, so changes go to every tree holding the path
    fn each_tree(&mut self, path: &Path, mut change: impl FnMut(&mut Tree)) {
        for rt in &mut self.roots {
            if path.starts_with(rt.tree.root()) {
                change(&mut rt.tree);
            }
        }
    }

    fn any_tree(&self, path: &Path, check: impl Fn(&Tree) -> bool) -> bool {
        self.roots
            .iter()
            .any(|r| path.starts_with(r.tree.root()) && check(&r.tree))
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
        let Some(root_ix) = self.root_index(&dir) else {
            return;
        };
        self.loading.insert(dir.clone(), false);
        let top = self.roots[root_ix].top.clone();
        let parent_ignored = self.roots[root_ix].tree.is_ignored(&dir);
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
        let entries = entries.unwrap_or_default();
        for rt in &mut self.roots {
            if rt.tree.contains(&dir) || dir == rt.tree.root() {
                rt.tree.set_children(&dir, entries.clone());
            }
        }
        // a reveal reaches deeper as each level shows up
        if let Some(path) = self.pending_reveal.clone() {
            self.each_tree(&path, |tree| {
                tree.expand_to(&path);
            });
        }
        self.rebuild_rows();
        let unloaded: Vec<PathBuf> = self
            .roots
            .iter()
            .flat_map(|r| r.tree.unloaded_expanded())
            .collect();
        for next in unloaded {
            self.load_dir(next, cx);
        }
        if again {
            self.load_dir(dir, cx);
        }
        self.try_reveal();
        cx.notify();
    }

    pub(crate) fn rebuild_rows(&mut self) {
        let multi = self.multi();
        let mut rows = Vec::new();
        for rt in &self.roots {
            let root = rt.tree.root();
            if multi {
                rows.push(Row {
                    path: root.to_path_buf(),
                    name: rt.tree.root_name().to_string(),
                    depth: 0,
                    kind: Kind::Dir,
                    expanded: rt.tree.is_expanded(root),
                    ignored: false,
                    loading: false,
                    is_root: true,
                });
            }
            rows.extend(rt.tree.rows().into_iter().map(|mut row| {
                row.depth += usize::from(multi);
                row
            }));
        }
        if let Some(Edit {
            kind: EditKind::New { dir, kind },
            ..
        }) = &self.edit
        {
            let slot = match rows.iter().position(|r| r.path == *dir) {
                Some(ix) => Some((ix + 1, rows[ix].depth + 1)),
                None if self.is_root(dir) => Some((0, 0)),
                None => None,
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
                        is_root: false,
                    },
                );
            }
        }
        self.rows = rows;
    }

    // reloads every known directory and the git status
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let dirs: Vec<PathBuf> = self
            .roots
            .iter()
            .flat_map(|r| r.tree.loaded_dirs())
            .collect();
        for dir in dirs {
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
        let roots = self.roots();
        cx.spawn(async move |this, cx| {
            loop {
                let scan_roots = roots.clone();
                let map = cx
                    .background_spawn(async move {
                        let mut all = StatusMap::new();
                        for root in &scan_roots {
                            let Some(repo) = git::read_status(root) else {
                                continue;
                            };
                            for (path, status) in propagate(&repo, root) {
                                let slot = all.entry(path).or_insert(status);
                                *slot = slot.strongest(status);
                            }
                        }
                        all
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
        let task = cx.spawn(async move |this, cx| {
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
        });
        if let Some(rt) = self.roots.iter_mut().find(|r| r.tree.root() == root) {
            rt._watcher = Some(watcher);
            rt._watch_task = Some(task);
        }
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
            if !self.is_ignored(path) {
                status = true;
            }
            if let Some(parent) = path.parent()
                && self.any_tree(parent, |t| t.is_loaded(parent))
            {
                reload.insert(parent.to_path_buf());
            }
        }
        if reload_all {
            reload.extend(self.roots.iter().flat_map(|r| r.tree.loaded_dirs()));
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
            .filter(|p| !self.is_ignored(p))
            .collect();
        if !visible.is_empty() {
            cx.emit(FilesEvent::PathsChanged(visible));
        }
    }

    fn is_ignored(&self, path: &Path) -> bool {
        self.tree_for(path).is_some_and(|t| t.is_ignored(path))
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
        if self.root_index(path).is_none() || self.is_root(path) {
            return;
        }
        let mut dirs = Vec::new();
        self.each_tree(path, |tree| dirs.extend(tree.expand_to(path)));
        for dir in dirs {
            if !self.any_tree(&dir, |t| t.is_loaded(&dir)) {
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
        } else if self.loading.is_empty()
            && self
                .roots
                .iter()
                .all(|r| r.tree.unloaded_expanded().is_empty())
        {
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
        let expand = !self.tree_for(path).is_some_and(|t| t.is_expanded(path));
        self.set_expanded(path, expand, cx);
    }

    pub(crate) fn set_expanded(&mut self, path: &Path, expand: bool, cx: &mut Context<Self>) {
        self.each_tree(path, |tree| tree.set_expanded(path, expand));
        if expand {
            self.load_dir(path.to_path_buf(), cx);
        }
        self.rebuild_rows();
        cx.notify();
    }

    pub(crate) fn collapse_all(&mut self, cx: &mut Context<Self>) {
        for rt in &mut self.roots {
            rt.tree.collapse_all();
        }
        self.rebuild_rows();
        cx.notify();
    }

    pub(crate) fn toggle_hide_ignored(&mut self, cx: &mut Context<Self>) {
        let hide = !self.hide_ignored;
        self.hide_ignored = hide;
        for rt in &mut self.roots {
            rt.tree.set_hide_ignored(hide);
        }
        self.rebuild_rows();
        cx.emit(FilesEvent::HideIgnoredChanged(hide));
        cx.notify();
    }

    // hides or shows the ignored entries of one root
    pub(crate) fn toggle_root_ignored(&mut self, root: &Path, cx: &mut Context<Self>) {
        if let Some(rt) = self.roots.iter_mut().find(|r| r.tree.root() == root) {
            let hide = !rt.tree.hide_ignored();
            rt.tree.set_hide_ignored(hide);
        }
        self.menu = None;
        self.rebuild_rows();
        cx.notify();
    }

    pub(crate) fn root_hides_ignored(&self, root: &Path) -> bool {
        self.roots
            .iter()
            .find(|r| r.tree.root() == root)
            .is_some_and(|r| r.tree.hide_ignored())
    }

    // moves the root `from` to where the root `to` is
    pub(crate) fn move_root(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let (Some(a), Some(b)) = (
            self.roots.iter().position(|r| r.tree.root() == from),
            self.roots.iter().position(|r| r.tree.root() == to),
        ) else {
            return;
        };
        if a == b {
            return;
        }
        let moved = self.roots.remove(a);
        self.roots.insert(b, moved);
        self.rebuild_rows();
        cx.emit(FilesEvent::RootsReordered(self.roots()));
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
            && !row.is_root
            && (self.multi() || !self.is_root(parent))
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
        if self.is_root(&path) {
            // the root rows of a multi root tree are selectable too
            if self.multi() {
                self.selected = Some(path.clone());
            }
        } else {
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
            path.parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.first_root())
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
            None => self.first_root(),
        };
        if self.drop_target.as_ref() == Some(&target) {
            return;
        }
        self.drop_target = Some(target.clone());
        self.hover_expand = None;
        let closed = self
            .tree_for(&target)
            .is_some_and(|t| t.kind(&target) == Some(Kind::Dir) && !t.is_expanded(&target));
        if closed {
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

    // folders dropped from Finder can join the workspace instead of being copied in
    pub(crate) fn dropped_external(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dirs: Vec<PathBuf> = paths.iter().filter(|p| p.is_dir()).cloned().collect();
        if dirs.is_empty() {
            return self.dropped(paths, true, cx);
        }
        let answer = window.prompt(
            PromptLevel::Info,
            "Add the folder to the workspace?",
            Some("Copy puts it inside the folder under the pointer instead."),
            &["Add to Workspace", "Copy", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            match answer.await {
                Ok(0) => {
                    this.update(cx, |this, cx| {
                        this.drop_target = None;
                        cx.emit(FilesEvent::AddRoots(dirs));
                        cx.notify();
                    })
                    .ok();
                }
                Ok(1) => {
                    this.update(cx, |this, cx| this.dropped(paths, true, cx))
                        .ok();
                }
                _ => {
                    this.update(cx, |this, cx| {
                        this.drop_target = None;
                        cx.notify();
                    })
                    .ok();
                }
            };
        })
        .detach();
    }

    // moves or copies the dropped paths into the hovered folder
    pub(crate) fn dropped(&mut self, sources: Vec<PathBuf>, copy: bool, cx: &mut Context<Self>) {
        let target = self.drop_target.take().unwrap_or_else(|| self.first_root());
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
            if self.any_tree(path, |t| t.is_loaded(path)) {
                dirs.insert(path.clone());
            }
            if let Some(parent) = path.parent()
                && self.any_tree(parent, |t| t.is_loaded(parent))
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
        self.each_tree(&dir, |tree| tree.set_expanded(&dir, true));
        if !self.any_tree(&dir, |t| t.is_loaded(&dir)) {
            self.load_dir(dir.clone(), cx);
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
                path.parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.first_root()),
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
            let root = self.tree_for(path).map(|t| t.root());
            root.and_then(|r| path.strip_prefix(r).ok()).unwrap_or(path)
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
        let panel = cx.new(|cx| FilesPanel::new(vec![root], false, px(260.), cx));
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
            cx.add_window_view(|_, cx| FilesPanel::new(vec![root.clone()], false, px(260.), cx));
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
            cx.add_window_view(|_, cx| FilesPanel::new(vec![root.clone()], false, px(260.), cx));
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

    #[gpui::test]
    async fn several_roots_are_top_level_nodes(cx: &mut TestAppContext) {
        let a = tree_dir("multi-a");
        let b = tree_dir("multi-b");
        cx.update(|cx| cx.set_global(Theme::dark()));
        let panel = cx.new(|cx| FilesPanel::new(vec![a.clone(), b.clone()], false, px(260.), cx));
        cx.run_until_parked();
        let name_of = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
        let (an, bn) = (name_of(&a), name_of(&b));
        assert_eq!(
            names(&panel, cx),
            [
                an.as_str(),
                "docs",
                "src",
                "a.txt",
                bn.as_str(),
                "docs",
                "src",
                "a.txt"
            ]
        );
        // revealing a file of the second root opens only that root's folders
        panel.update(cx, |p, cx| p.reveal(&b.join("src/deep/lib.rs"), cx));
        cx.run_until_parked();
        assert_eq!(
            panel.read_with(cx, |p, _| p.selected.clone()),
            Some(b.join("src/deep/lib.rs"))
        );
        assert_eq!(names(&panel, cx).len(), 11);
        // a root row folds its whole tree
        panel.update(cx, |p, cx| p.toggle_dir(&a, cx));
        assert_eq!(names(&panel, cx).len(), 8);
        panel.update(cx, |p, cx| p.toggle_dir(&a, cx));
        // roots can be reordered, and one can leave
        panel.update(cx, |p, cx| p.move_root(&b, &a, cx));
        assert_eq!(
            panel.read_with(cx, |p, _| p.roots()),
            [b.clone(), a.clone()]
        );
        assert_eq!(names(&panel, cx)[0], bn);
        panel.update(cx, |p, cx| p.set_roots(vec![a.clone()], cx));
        cx.run_until_parked();
        // one root again: no root row
        assert_eq!(names(&panel, cx), ["docs", "src", "a.txt"]);
        // ignored files can be hidden for one root only
        panel.update(cx, |p, cx| p.set_roots(vec![a.clone(), b.clone()], cx));
        cx.run_until_parked();
        panel.update(cx, |p, cx| p.toggle_root_ignored(&a, cx));
        assert!(panel.read_with(cx, |p, _| p.root_hides_ignored(&a)
            && !p.root_hides_ignored(&b)));
        let _ = fs::remove_dir_all(&a);
        let _ = fs::remove_dir_all(&b);
    }
}
