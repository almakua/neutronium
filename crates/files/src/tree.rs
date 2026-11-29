use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
};

use crate::sort::natural_cmp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
}

// one entry as read from disk
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawEntry {
    pub name: String,
    pub kind: Kind,
    pub ignored: bool,
}

#[derive(Debug)]
struct Node {
    name: String,
    kind: Kind,
    ignored: bool,
    expanded: bool,
    // None until the directory has been read
    children: Option<Vec<Node>>,
}

// one visible line of the tree
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub kind: Kind,
    pub expanded: bool,
    pub ignored: bool,
    // expanded but still being read
    pub loading: bool,
    // the top row of a workspace root, only shown when there are several
    pub is_root: bool,
}

// lazy tree of a workspace root, a directory is read only once it is expanded
#[derive(Debug)]
pub struct Tree {
    root: PathBuf,
    node: Node,
    hide_ignored: bool,
}

pub fn entry_order(a: &RawEntry, b: &RawEntry) -> Ordering {
    match (a.kind, b.kind) {
        (Kind::Dir, Kind::File) => Ordering::Less,
        (Kind::File, Kind::Dir) => Ordering::Greater,
        _ => natural_cmp(&a.name, &b.name),
    }
}

impl Tree {
    pub fn new(root: PathBuf) -> Self {
        let name = root.file_name().map_or_else(
            || root.display().to_string(),
            |n| n.to_string_lossy().into(),
        );
        Self {
            root,
            node: Node {
                name,
                kind: Kind::Dir,
                ignored: false,
                expanded: true,
                children: None,
            },
            hide_ignored: false,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn root_name(&self) -> &str {
        &self.node.name
    }

    pub fn hide_ignored(&self) -> bool {
        self.hide_ignored
    }

    pub fn set_hide_ignored(&mut self, hide: bool) {
        self.hide_ignored = hide;
    }

    fn components<'a>(&self, path: &'a Path) -> Option<Vec<&'a std::ffi::OsStr>> {
        let rel = path.strip_prefix(&self.root).ok()?;
        Some(rel.components().map(|c| c.as_os_str()).collect())
    }

    fn find(&self, path: &Path) -> Option<&Node> {
        let mut node = &self.node;
        for part in self.components(path)? {
            let part = part.to_str()?;
            node = node.children.as_ref()?.iter().find(|n| n.name == part)?;
        }
        Some(node)
    }

    fn find_mut(&mut self, path: &Path) -> Option<&mut Node> {
        let parts: Vec<String> = self
            .components(path)?
            .iter()
            .map(|p| p.to_str().map(str::to_string))
            .collect::<Option<_>>()?;
        let mut node = &mut self.node;
        for part in parts {
            node = node
                .children
                .as_mut()?
                .iter_mut()
                .find(|n| n.name == part)?;
        }
        Some(node)
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.find(path).is_some()
    }

    pub fn kind(&self, path: &Path) -> Option<Kind> {
        self.find(path).map(|n| n.kind)
    }

    pub fn is_expanded(&self, path: &Path) -> bool {
        self.find(path).is_some_and(|n| n.expanded)
    }

    // a directory whose entries are known
    pub fn is_loaded(&self, path: &Path) -> bool {
        self.find(path).is_some_and(|n| n.children.is_some())
    }

    // true when the path, or a directory above it, is ignored, as far as the tree knows
    pub fn is_ignored(&self, path: &Path) -> bool {
        let Some(parts) = self.components(path) else {
            return false;
        };
        let mut node = &self.node;
        for part in parts {
            let Some(next) = part
                .to_str()
                .and_then(|p| node.children.as_ref()?.iter().find(|n| n.name == p))
            else {
                return false;
            };
            if next.ignored {
                return true;
            }
            node = next;
        }
        false
    }

    // replaces the entries of a directory, keeping expansion and subtrees of survivors
    pub fn set_children(&mut self, dir: &Path, mut entries: Vec<RawEntry>) {
        entries.sort_by(entry_order);
        let Some(node) = self.find_mut(dir) else {
            return;
        };
        let mut old = node.children.take().unwrap_or_default();
        node.children = Some(
            entries
                .into_iter()
                .map(|entry| {
                    let kept = old
                        .iter()
                        .position(|n| n.name == entry.name && n.kind == entry.kind)
                        .map(|ix| old.swap_remove(ix));
                    match kept {
                        Some(mut n) => {
                            n.ignored = entry.ignored;
                            n
                        }
                        None => Node {
                            name: entry.name,
                            kind: entry.kind,
                            ignored: entry.ignored,
                            expanded: false,
                            children: None,
                        },
                    }
                })
                .collect(),
        );
    }

    pub fn set_expanded(&mut self, path: &Path, expanded: bool) {
        if let Some(node) = self.find_mut(path)
            && node.kind == Kind::Dir
        {
            node.expanded = expanded;
        }
    }

    // expands every directory above `path`, returns them so the caller can load what is missing
    pub fn expand_to(&mut self, path: &Path) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        let mut current = self.root.clone();
        let Some(parts) = self
            .components(path)
            .map(|p| p.iter().map(|s| s.to_os_string()).collect::<Vec<_>>())
        else {
            return dirs;
        };
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            self.set_expanded(&current, true);
            dirs.push(current.clone());
            current.push(part);
        }
        if parts.is_empty() {
            return dirs;
        }
        // the last dir above the target
        self.set_expanded(&current, true);
        dirs.push(current);
        dirs
    }

    // collapses everything and drops the loaded subtrees to free memory
    pub fn collapse_all(&mut self) {
        if let Some(children) = self.node.children.as_mut() {
            for child in children {
                child.expanded = false;
                child.children = None;
            }
        }
    }

    // expanded directories that have not been read yet
    pub fn unloaded_expanded(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        collect_unloaded(&self.node, &self.root, &mut out);
        out
    }

    // every directory whose entries are known
    pub fn loaded_dirs(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        collect_loaded(&self.node, &self.root, &mut out);
        out
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        if !self.node.expanded {
            return rows;
        }
        if let Some(children) = &self.node.children {
            self.flatten(children, &self.root, 0, &mut rows);
        }
        rows
    }

    fn flatten(&self, nodes: &[Node], dir: &Path, depth: usize, rows: &mut Vec<Row>) {
        for node in nodes {
            if self.hide_ignored && node.ignored {
                continue;
            }
            let path = dir.join(&node.name);
            let is_dir = node.kind == Kind::Dir;
            rows.push(Row {
                path: path.clone(),
                name: node.name.clone(),
                depth,
                kind: node.kind,
                expanded: is_dir && node.expanded,
                ignored: node.ignored,
                loading: is_dir && node.expanded && node.children.is_none(),
                is_root: false,
            });
            if is_dir
                && node.expanded
                && let Some(children) = &node.children
            {
                self.flatten(children, &path, depth + 1, rows);
            }
        }
    }
}

fn collect_unloaded(node: &Node, path: &Path, out: &mut Vec<PathBuf>) {
    if node.kind != Kind::Dir || !node.expanded {
        return;
    }
    match &node.children {
        None => out.push(path.to_path_buf()),
        Some(children) => {
            for child in children {
                collect_unloaded(child, &path.join(&child.name), out);
            }
        }
    }
}

fn collect_loaded(node: &Node, path: &Path, out: &mut Vec<PathBuf>) {
    if let Some(children) = &node.children {
        out.push(path.to_path_buf());
        for child in children.iter().filter(|c| c.kind == Kind::Dir) {
            collect_loaded(child, &path.join(&child.name), out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(name: &str, kind: Kind) -> RawEntry {
        RawEntry {
            name: name.into(),
            kind,
            ignored: false,
        }
    }

    fn names(tree: &Tree) -> Vec<String> {
        tree.rows()
            .iter()
            .map(|r| format!("{}{}", "  ".repeat(r.depth), r.name))
            .collect()
    }

    fn sample() -> Tree {
        let mut tree = Tree::new(PathBuf::from("/r"));
        tree.set_children(
            Path::new("/r"),
            vec![
                raw("b.txt", Kind::File),
                raw("src", Kind::Dir),
                raw("A.md", Kind::File),
                raw("docs", Kind::Dir),
                raw("f10", Kind::File),
                raw("f2", Kind::File),
            ],
        );
        tree
    }

    #[test]
    fn dirs_first_then_natural_order() {
        assert_eq!(
            names(&sample()),
            ["docs", "src", "A.md", "b.txt", "f2", "f10"]
        );
    }

    #[test]
    fn flattens_only_expanded_dirs() {
        let mut tree = sample();
        tree.set_expanded(Path::new("/r/src"), true);
        let rows = tree.rows();
        let src = rows.iter().find(|r| r.name == "src").unwrap();
        assert!(src.expanded && src.loading);
        tree.set_children(
            Path::new("/r/src"),
            vec![raw("main.rs", Kind::File), raw("util", Kind::Dir)],
        );
        assert_eq!(
            names(&tree),
            [
                "docs",
                "src",
                "  util",
                "  main.rs",
                "A.md",
                "b.txt",
                "f2",
                "f10"
            ]
        );
        tree.set_expanded(Path::new("/r/src"), false);
        assert_eq!(names(&tree).len(), 6);
    }

    #[test]
    fn expansion_survives_refresh() {
        let mut tree = sample();
        tree.set_expanded(Path::new("/r/src"), true);
        tree.set_children(Path::new("/r/src"), vec![raw("a.rs", Kind::File)]);
        tree.set_children(
            Path::new("/r"),
            vec![raw("src", Kind::Dir), raw("new.txt", Kind::File)],
        );
        assert_eq!(names(&tree), ["src", "  a.rs", "new.txt"]);
        assert!(tree.is_loaded(Path::new("/r/src")));
    }

    #[test]
    fn replaced_kind_drops_old_state() {
        let mut tree = sample();
        tree.set_expanded(Path::new("/r/src"), true);
        tree.set_children(Path::new("/r"), vec![raw("src", Kind::File)]);
        assert_eq!(names(&tree), ["src"]);
        assert!(!tree.rows()[0].expanded);
    }

    #[test]
    fn hides_ignored_on_request() {
        let mut tree = sample();
        tree.set_children(
            Path::new("/r"),
            vec![
                raw("keep", Kind::File),
                RawEntry {
                    name: "target".into(),
                    kind: Kind::Dir,
                    ignored: true,
                },
            ],
        );
        assert_eq!(names(&tree), ["target", "keep"]);
        assert!(tree.is_ignored(Path::new("/r/target/debug/x")));
        tree.set_hide_ignored(true);
        assert_eq!(names(&tree), ["keep"]);
    }

    #[test]
    fn expand_to_lists_ancestors() {
        let mut tree = sample();
        let dirs = tree.expand_to(Path::new("/r/src/util/mod.rs"));
        assert_eq!(
            dirs,
            [
                PathBuf::from("/r"),
                PathBuf::from("/r/src"),
                PathBuf::from("/r/src/util")
            ]
        );
        assert_eq!(tree.unloaded_expanded(), [PathBuf::from("/r/src")]);
        assert!(tree.expand_to(Path::new("/elsewhere/x")).is_empty());
    }

    #[test]
    fn collapse_all_drops_subtrees() {
        let mut tree = sample();
        tree.set_expanded(Path::new("/r/src"), true);
        tree.set_children(Path::new("/r/src"), vec![raw("a.rs", Kind::File)]);
        tree.collapse_all();
        assert_eq!(names(&tree).len(), 6);
        assert!(!tree.is_loaded(Path::new("/r/src")));
        assert!(tree.is_loaded(Path::new("/r")));
    }

    #[test]
    fn a_collapsed_root_has_no_rows() {
        let mut tree = sample();
        tree.set_expanded(Path::new("/r"), false);
        assert!(tree.rows().is_empty());
        tree.set_expanded(Path::new("/r"), true);
        assert_eq!(tree.rows().len(), 6);
    }

    #[test]
    fn loaded_dirs_lists_known_directories() {
        let mut tree = sample();
        tree.set_children(Path::new("/r/docs"), vec![]);
        assert_eq!(
            tree.loaded_dirs(),
            [PathBuf::from("/r"), PathBuf::from("/r/docs")]
        );
    }
}
