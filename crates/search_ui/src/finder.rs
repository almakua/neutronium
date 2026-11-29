use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render,
    Subscription, Task, Window,
};
use search::{FileHit, FileIndex, match_files, parse_location};

use crate::modal::{Modal, ModalEvent, ModalRow};

// how many rows the finder keeps for a query
const LIMIT: usize = 200;

// the files of a root, built in the background and kept fresh from the watcher
pub struct FileIndexModel {
    root: PathBuf,
    index: Arc<FileIndex>,
    include_ignored: bool,
    building: bool,
    // bumped by every rebuild so an older walk cannot overwrite a newer one
    epoch: u64,
    task: Option<Task<()>>,
}

pub struct IndexUpdated;

impl EventEmitter<IndexUpdated> for FileIndexModel {}

impl FileIndexModel {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            root,
            index: Arc::default(),
            include_ignored: false,
            building: false,
            epoch: 0,
            task: None,
        };
        this.rebuild(cx);
        this
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn index(&self) -> Arc<FileIndex> {
        self.index.clone()
    }

    pub fn is_building(&self) -> bool {
        self.building
    }

    pub fn include_ignored(&self) -> bool {
        self.include_ignored
    }

    pub fn set_include_ignored(&mut self, include: bool, cx: &mut Context<Self>) {
        if self.include_ignored != include {
            self.include_ignored = include;
            self.rebuild(cx);
        }
    }

    pub fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.epoch += 1;
        let epoch = self.epoch;
        self.building = true;
        let (root, include) = (self.root.clone(), self.include_ignored);
        self.task = Some(cx.spawn(async move |this, cx| {
            let index = cx
                .background_spawn(async move { FileIndex::build(&root, include) })
                .await;
            this.update(cx, |this, cx| {
                if this.epoch == epoch {
                    this.index = Arc::new(index);
                    this.building = false;
                    cx.emit(IndexUpdated);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    // paths the watcher saw change, a changed `.gitignore` rescans everything
    pub fn paths_changed(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if paths
            .iter()
            .any(|p| p.file_name().is_some_and(|n| n == ".gitignore"))
        {
            return self.rebuild(cx);
        }
        // changes arriving during a walk are covered by the walk itself, mostly
        if self.building || paths.is_empty() {
            return;
        }
        let (root, include) = (self.root.clone(), self.include_ignored);
        let mut index = (*self.index).clone();
        let paths = paths.to_vec();
        let epoch = self.epoch;
        self.task = Some(cx.spawn(async move |this, cx| {
            let index = cx
                .background_spawn(async move {
                    index.apply_changes(&root, &paths, include);
                    index
                })
                .await;
            this.update(cx, |this, cx| {
                if this.epoch == epoch && !this.building {
                    this.index = Arc::new(index);
                    cx.emit(IndexUpdated);
                    cx.notify();
                }
            })
            .ok();
        }));
    }
}

pub enum FinderEvent {
    Open {
        path: PathBuf,
        line: Option<usize>,
        col: Option<usize>,
        split: bool,
    },
    Dismiss,
}

impl EventEmitter<FinderEvent> for Finder {}

// what a row stands for, `Indexed` is (root, file)
#[derive(Clone)]
enum Target {
    Indexed(usize, usize),
    Path(PathBuf),
}

pub struct Finder {
    modal: Entity<Modal>,
    // one index per workspace root
    indexes: Vec<Entity<FileIndexModel>>,
    roots: Vec<PathBuf>,
    // most recent first, absolute
    recent: Vec<PathBuf>,
    targets: Vec<Target>,
    task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Finder {
    pub fn new(
        indexes: Vec<Entity<FileIndexModel>>,
        recent: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let modal = cx.new(|cx| Modal::new("Go to file (name:line:col)", window, cx));
        let roots = indexes
            .iter()
            .map(|i| i.read(cx).root().to_path_buf())
            .collect();
        let mut subscriptions = vec![cx.subscribe(&modal, Self::on_modal)];
        for index in &indexes {
            subscriptions
                .push(cx.subscribe(index, |this, _, _: &IndexUpdated, cx| this.refresh(cx)));
        }
        let mut this = Self {
            modal,
            indexes,
            roots,
            recent,
            targets: Vec::new(),
            task: None,
            _subscriptions: subscriptions,
        };
        // an index the user asked to include ignored files in is rebuilt fresh
        let include = this.include_ignored(cx);
        this.modal
            .update(cx, |m, cx| m.set_chip(Some(("ignored", include)), cx));
        this.refresh(cx);
        this
    }

    // the chip covers every root, it is on when the first index includes them
    fn include_ignored(&self, cx: &App) -> bool {
        self.indexes
            .first()
            .is_some_and(|i| i.read(cx).include_ignored())
    }

    // roots show their name in front of the path once there is more than one
    fn prefix(&self, root: usize) -> Option<String> {
        (self.roots.len() > 1).then(|| roots::folder_name(&self.roots[root]))
    }

    fn display_rel(&self, root: usize, rel: &str) -> String {
        match self.prefix(root) {
            Some(prefix) => format!("{prefix}/{rel}"),
            None => rel.to_string(),
        }
    }

    fn on_modal(&mut self, _: Entity<Modal>, event: &ModalEvent, cx: &mut Context<Self>) {
        match event {
            ModalEvent::Changed(_) => self.refresh(cx),
            ModalEvent::Accept { index, secondary } => {
                let Some(target) = self.targets.get(*index).cloned() else {
                    return;
                };
                let query = self.modal.read(cx).query(cx);
                let location = parse_location(&query);
                let path = match target {
                    Target::Indexed(root, ix) => {
                        let index = self.indexes[root].read(cx).index();
                        self.roots[root].join(&index.files[ix].rel)
                    }
                    Target::Path(path) => path,
                };
                cx.emit(FinderEvent::Open {
                    path,
                    line: location.line,
                    col: location.col,
                    split: *secondary,
                });
            }
            ModalEvent::Chip => {
                let on = !self.include_ignored(cx);
                for index in &self.indexes {
                    index.update(cx, |index, cx| index.set_include_ignored(on, cx));
                }
                self.modal
                    .update(cx, |m, cx| m.set_chip(Some(("ignored", on)), cx));
                self.refresh(cx);
            }
            ModalEvent::Selected(_) => {}
            ModalEvent::Dismiss => cx.emit(FinderEvent::Dismiss),
        }
    }

    // the path as listed: relative to its root, with the root name when there are several
    fn rel_of(&self, path: &Path) -> String {
        match roots::index_for(&self.roots, path) {
            Some(root) => {
                let rel = path.strip_prefix(&self.roots[root]).unwrap_or(path);
                self.display_rel(root, &rel.to_string_lossy())
            }
            None => path.to_string_lossy().into_owned(),
        }
    }

    // recently opened files first, then the start of each index
    fn recent_rows(&mut self, indexes: &[Arc<FileIndex>]) -> Vec<(Target, ModalRow)> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for path in &self.recent {
            if !path.is_file() {
                continue;
            }
            let rel = self.rel_of(path);
            if seen.insert(rel.clone()) {
                out.push((Target::Path(path.clone()), row_for(&rel, &[])));
            }
        }
        for (root, index) in indexes.iter().enumerate() {
            for (ix, file) in index.files.iter().enumerate() {
                if out.len() >= LIMIT {
                    break;
                }
                let rel = self.display_rel(root, &file.rel);
                if seen.insert(rel.clone()) {
                    out.push((Target::Indexed(root, ix), row_for(&rel, &[])));
                }
            }
        }
        out
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.modal.read(cx).query(cx);
        let location_text = parse_location(&query).text.to_string();
        let indexes: Vec<Arc<FileIndex>> =
            self.indexes.iter().map(|i| i.read(cx).index()).collect();
        let building = self.indexes.iter().any(|i| i.read(cx).is_building());
        let count: usize = indexes.iter().map(|i| i.len()).sum();
        let status = if building {
            "Indexing files...".to_string()
        } else {
            format!("{count} files")
        };
        self.modal.update(cx, |m, cx| {
            m.set_status(Some(status), cx);
            m.set_empty_text(
                if building {
                    "Indexing files..."
                } else {
                    "No matching files"
                },
                cx,
            );
        });
        if location_text.trim().is_empty() {
            self.task = None;
            let rows = self.recent_rows(&indexes);
            self.show(rows, cx);
            return;
        }
        let prefixes: Vec<Option<String>> = (0..indexes.len()).map(|r| self.prefix(r)).collect();
        self.task = Some(cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn({
                    let indexes = indexes.clone();
                    async move {
                        // the best hits of every root, merged by score
                        let mut all: Vec<(usize, FileHit)> = Vec::new();
                        for (root, index) in indexes.iter().enumerate() {
                            all.extend(
                                match_files(index, &location_text, LIMIT)
                                    .into_iter()
                                    .map(|hit| (root, hit)),
                            );
                        }
                        all.sort_by_key(|(root, hit)| {
                            (
                                std::cmp::Reverse(hit.score),
                                indexes[*root].files[hit.index].rel.len(),
                            )
                        });
                        all.truncate(LIMIT);
                        all
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                let rows = found
                    .iter()
                    .map(|(root, hit)| {
                        (
                            Target::Indexed(*root, hit.index),
                            hit_row(&indexes[*root], prefixes[*root].as_deref(), hit),
                        )
                    })
                    .collect();
                this.show(rows, cx);
            })
            .ok();
        }));
    }

    fn show(&mut self, rows: Vec<(Target, ModalRow)>, cx: &mut Context<Self>) {
        let (targets, rows): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
        self.targets = targets;
        self.modal.update(cx, |m, cx| m.set_rows(rows, cx));
    }

    #[cfg(test)]
    pub fn labels(&self, cx: &App) -> Vec<String> {
        let _ = cx;
        self.targets
            .iter()
            .map(|t| match t {
                Target::Indexed(root, ix) => {
                    self.display_rel(*root, &self.indexes[*root].read(cx).index().files[*ix].rel)
                }
                Target::Path(p) => self.rel_of(p),
            })
            .collect()
    }
}

// file name as label and its folder as detail, `hits` index the whole relative path
fn row_for(rel: &str, hits: &[u32]) -> ModalRow {
    let name_start = rel.rfind('/').map_or(0, |i| i + 1);
    let name = &rel[name_start..];
    let dir = rel[..name_start].trim_end_matches('/');
    let name_chars = rel[..name_start].chars().count();
    let label_hits = hits
        .iter()
        .filter(|h| **h as usize >= name_chars)
        .map(|h| *h as usize - name_chars)
        .collect();
    let detail_hits = hits
        .iter()
        .filter(|h| (**h as usize) < name_chars)
        .map(|h| *h as usize)
        .collect();
    let icon = files::file_icon(name);
    ModalRow {
        label: name.to_string().into(),
        label_hits,
        detail: (!dir.is_empty()).then(|| dir.to_string().into()),
        detail_hits,
        icon: Some((icon.path, icon.color)),
        hint: None,
    }
}

// the root name goes in front of the path, so the hit positions move with it
fn hit_row(index: &FileIndex, prefix: Option<&str>, hit: &FileHit) -> ModalRow {
    let rel = &index.files[hit.index].rel;
    match prefix {
        Some(prefix) => {
            let shift = prefix.chars().count() as u32 + 1;
            let hits: Vec<u32> = hit.hits.iter().map(|h| h + shift).collect();
            row_for(&format!("{prefix}/{rel}"), &hits)
        }
        None => row_for(rel, &hit.hits),
    }
}

impl Focusable for Finder {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.modal.read(cx).focus_handle(cx)
    }
}

impl Render for Finder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.modal.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_split_name_and_folder_hits() {
        // "src/main.rs" with hits on s (dir) and m, a (name)
        let row = row_for("src/main.rs", &[0, 4, 5]);
        assert_eq!(row.label.as_ref(), "main.rs");
        assert_eq!(row.detail.as_ref().map(|d| d.as_ref()), Some("src"));
        assert_eq!(row.label_hits, vec![0, 1]);
        assert_eq!(row.detail_hits, vec![0]);
        let top = row_for("Cargo.toml", &[0]);
        assert!(top.detail.is_none());
        assert_eq!(top.label_hits, vec![0]);
    }
}

#[cfg(test)]
mod view_tests {
    use super::*;
    use crate::testing::{fixture, init, settle};
    use gpui::TestAppContext;
    use std::{cell::RefCell, fs, rc::Rc};

    fn open<'a>(
        dir: &Path,
        recent: Vec<PathBuf>,
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<FileIndexModel>,
        Entity<Finder>,
        &'a mut gpui::VisualTestContext,
    ) {
        init(cx);
        let root = dir.to_path_buf();
        let index = cx.new(|cx| FileIndexModel::new(root, cx));
        let model = index.clone();
        let (finder, vcx) =
            cx.add_window_view(|window, cx| Finder::new(vec![model], recent, window, cx));
        settle(vcx);
        (index, finder, vcx)
    }

    #[gpui::test]
    async fn lists_ranks_and_hides_ignored(cx: &mut TestAppContext) {
        let dir = fixture("finder");
        let (index, finder, vcx) = open(&dir, Vec::new(), cx);
        // empty query: the index in path order, gitignored files left out
        let labels = finder.read_with(vcx, |f, cx| f.labels(cx));
        assert_eq!(
            labels,
            [".gitignore", "README.md", "src/lib.rs", "src/main.rs"]
        );
        finder.update(vcx, |f, cx| {
            f.modal.update(cx, |m, cx| m.set_query("mnrs", cx))
        });
        settle(vcx);
        assert_eq!(finder.read_with(vcx, |f, cx| f.labels(cx)), ["src/main.rs"]);
        // the chip includes ignored files
        finder.update(vcx, |f, cx| {
            f.modal.update(cx, |m, cx| m.set_query("out", cx));
            f.on_modal(f.modal.clone(), &ModalEvent::Chip, cx)
        });
        settle(vcx);
        assert!(index.read_with(vcx, |i, _| i.include_ignored()));
        assert_eq!(
            finder.read_with(vcx, |f, cx| f.labels(cx)),
            ["target/out.rs"]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn recent_files_come_first_and_location_is_parsed(cx: &mut TestAppContext) {
        let dir = fixture("recent");
        let recent = vec![dir.join("src/lib.rs"), dir.join("gone.rs")];
        let (_, finder, vcx) = open(&dir, recent, cx);
        let labels = finder.read_with(vcx, |f, cx| f.labels(cx));
        assert_eq!(labels[0], "src/lib.rs");
        // a missing recent file is skipped, the rest follows without duplicates
        assert_eq!(labels.len(), 4);

        let opened = Rc::new(RefCell::new(Vec::new()));
        let log = opened.clone();
        vcx.update(|_, cx| {
            cx.subscribe(&finder, move |_, event: &FinderEvent, _| {
                if let FinderEvent::Open {
                    path,
                    line,
                    col,
                    split,
                } = event
                {
                    log.borrow_mut().push((path.clone(), *line, *col, *split));
                }
            })
            .detach();
        });
        finder.update(vcx, |f, cx| {
            f.modal.update(cx, |m, cx| m.set_query("main.rs:12:3", cx))
        });
        settle(vcx);
        vcx.simulate_keystrokes("enter cmd-enter");
        let seen = opened.borrow().clone();
        assert_eq!(seen[0], (dir.join("src/main.rs"), Some(12), Some(3), false));
        assert!(seen[1].3);
        let _ = fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn watcher_changes_reach_the_index(cx: &mut TestAppContext) {
        let dir = fixture("fresh");
        let (index, finder, vcx) = open(&dir, Vec::new(), cx);
        fs::write(dir.join("src/new.rs"), "").unwrap();
        fs::remove_file(dir.join("README.md")).unwrap();
        index.update(vcx, |i, cx| {
            i.paths_changed(&[dir.join("src/new.rs"), dir.join("README.md")], cx)
        });
        settle(vcx);
        finder.update(vcx, |f, cx| f.refresh(cx));
        settle(vcx);
        let labels = finder.read_with(vcx, |f, cx| f.labels(cx));
        assert!(labels.contains(&"src/new.rs".to_string()));
        assert!(!labels.contains(&"README.md".to_string()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn several_roots_share_one_list_with_their_names(cx: &mut TestAppContext) {
        let (one, two) = (fixture("multi-one"), fixture("multi-two"));
        init(cx);
        let indexes: Vec<_> = [&one, &two]
            .iter()
            .map(|dir| {
                let root = dir.to_path_buf();
                cx.new(|cx| FileIndexModel::new(root, cx))
            })
            .collect();
        let (finder, vcx) =
            cx.add_window_view(|window, cx| Finder::new(indexes, Vec::new(), window, cx));
        settle(vcx);
        let (a, b) = (roots::folder_name(&one), roots::folder_name(&two));
        let labels = finder.read_with(vcx, |f, cx| f.labels(cx));
        assert_eq!(labels.len(), 8);
        assert!(labels.contains(&format!("{a}/src/main.rs")));
        assert!(labels.contains(&format!("{b}/src/main.rs")));
        // a query finds the file in both roots
        finder.update(vcx, |f, cx| {
            f.modal.update(cx, |m, cx| m.set_query("mnrs", cx))
        });
        settle(vcx);
        let labels = finder.read_with(vcx, |f, cx| f.labels(cx));
        assert_eq!(labels.len(), 2);
        // a recent file shows up with its root name too
        let recent = vec![two.join("src/lib.rs")];
        finder.update(vcx, |f, cx| {
            f.recent = recent;
            f.modal.update(cx, |m, cx| m.set_query("", cx))
        });
        settle(vcx);
        let labels = finder.read_with(vcx, |f, cx| f.labels(cx));
        assert_eq!(labels[0], format!("{b}/src/lib.rs"));
        let _ = fs::remove_dir_all(&one);
        let _ = fs::remove_dir_all(&two);
    }
}
