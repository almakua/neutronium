use std::{cmp::Reverse, path::Path, sync::Mutex};

use ignore::{WalkBuilder, WalkState};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::fuzzy::{indices, pattern};

// below this many files one thread is faster than splitting the work
const PARALLEL_FROM: usize = 8_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    // path relative to the root, with `/` separators
    pub rel: String,
    // byte offset of the file name inside `rel`
    pub name_start: usize,
}

impl FileEntry {
    pub fn new(rel: String) -> Self {
        let name_start = rel.rfind('/').map_or(0, |i| i + 1);
        Self { rel, name_start }
    }

    pub fn name(&self) -> &str {
        &self.rel[self.name_start..]
    }
}

// every file under a root, sorted by path
#[derive(Default, Clone, Debug)]
pub struct FileIndex {
    pub files: Vec<FileEntry>,
}

fn rel_string(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let text = rel.to_str()?;
    (!text.is_empty()).then(|| text.replace(std::path::MAIN_SEPARATOR, "/"))
}

fn walker(root: &Path, include_ignored: bool) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .follow_links(false)
        .require_git(false)
        .git_ignore(!include_ignored)
        .git_global(!include_ignored)
        .git_exclude(!include_ignored)
        .ignore(!include_ignored)
        .parents(!include_ignored)
        .filter_entry(|entry| entry.file_name() != ".git");
    builder
}

// a thread's files, handed over when its visitor is dropped
struct Flush<'a>(Vec<FileEntry>, &'a Mutex<Vec<Vec<FileEntry>>>);

impl Drop for Flush<'_> {
    fn drop(&mut self) {
        if let Ok(mut all) = self.1.lock() {
            all.push(std::mem::take(&mut self.0));
        }
    }
}

impl FileIndex {
    // gitignored entries are skipped unless `include_ignored`, `.git` never shows up
    pub fn build(root: &Path, include_ignored: bool) -> Self {
        let collected = Mutex::new(Vec::new());
        walker(root, include_ignored).build_parallel().run(|| {
            let mut flush = Flush(Vec::new(), &collected);
            Box::new(move |entry| {
                let Ok(entry) = entry else {
                    return WalkState::Continue;
                };
                let is_file = entry
                    .file_type()
                    .is_some_and(|t| t.is_file() || (t.is_symlink() && entry.path().is_file()));
                if is_file && let Some(rel) = rel_string(root, entry.path()) {
                    flush.0.push(FileEntry::new(rel));
                }
                WalkState::Continue
            })
        });
        let mut files: Vec<FileEntry> = collected
            .into_inner()
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .collect();
        files.sort_by(|a, b| a.rel.cmp(&b.rel));
        Self { files }
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn contains(&self, rel: &str) -> bool {
        self.position(rel).is_ok()
    }

    fn position(&self, rel: &str) -> Result<usize, usize> {
        self.files.binary_search_by(|f| f.rel.as_str().cmp(rel))
    }

    pub fn insert(&mut self, rel: String) {
        if let Err(at) = self.position(&rel) {
            self.files.insert(at, FileEntry::new(rel));
        }
    }

    // removes a file, or everything below a directory path
    pub fn remove(&mut self, rel: &str) {
        if let Ok(at) = self.position(rel) {
            self.files.remove(at);
        }
        let prefix = format!("{rel}/");
        let start = self
            .files
            .partition_point(|f| f.rel.as_str() < prefix.as_str());
        let end = start
            + self.files[start..]
                .iter()
                .take_while(|f| f.rel.starts_with(&prefix))
                .count();
        self.files.drain(start..end);
    }

    // brings the index in line with the disk for the changed paths
    pub fn apply_changes(
        &mut self,
        root: &Path,
        paths: &[std::path::PathBuf],
        include_ignored: bool,
    ) {
        for path in paths {
            let Some(rel) = rel_string(root, path) else {
                continue;
            };
            if path.is_dir() {
                // a new or moved folder: read what is inside it now
                self.remove(&rel);
                for file in walker(path, include_ignored).build().flatten() {
                    if file.file_type().is_some_and(|t| t.is_file())
                        && let Some(rel) = rel_string(root, file.path())
                    {
                        self.insert(rel);
                    }
                }
            } else if path.is_file() {
                self.insert(rel);
            } else {
                self.remove(&rel);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileHit {
    pub index: usize,
    pub score: u32,
    // char indices of matched characters in the relative path
    pub hits: Vec<u32>,
}

fn score_range(files: &[FileEntry], base: usize, query: &str) -> Vec<(u32, usize)> {
    let pattern = pattern(query);
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let mut buf = Vec::new();
    let mut out = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let Some(path_score) = pattern.score(Utf32Str::new(&file.rel, &mut buf), &mut matcher)
        else {
            continue;
        };
        // a hit inside the file name counts double so names beat directories
        let name_score = pattern
            .score(Utf32Str::new(file.name(), &mut buf), &mut matcher)
            .unwrap_or(0);
        out.push((path_score + name_score * 2, base + i));
    }
    out
}

// best `limit` files for the query, an empty query lists the first files in path order
pub fn match_files(index: &FileIndex, query: &str, limit: usize) -> Vec<FileHit> {
    let query = query.trim();
    if query.is_empty() {
        return (0..index.files.len().min(limit))
            .map(|index| FileHit {
                index,
                score: 0,
                hits: Vec::new(),
            })
            .collect();
    }
    let files = &index.files;
    let mut scored: Vec<(u32, usize)> = if files.len() < PARALLEL_FROM {
        score_range(files, 0, query)
    } else {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let chunk = files.len().div_ceil(threads);
        std::thread::scope(|scope| {
            let handles: Vec<_> = files
                .chunks(chunk)
                .enumerate()
                .map(|(n, part)| scope.spawn(move || score_range(part, n * chunk, query)))
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        })
    };
    let order = |a: &(u32, usize), b: &(u32, usize)| {
        (Reverse(a.0), files[a.1].rel.len(), a.1).cmp(&(Reverse(b.0), files[b.1].rel.len(), b.1))
    };
    if scored.len() > limit {
        scored.select_nth_unstable_by(limit, order);
        scored.truncate(limit);
    }
    scored.sort_by(order);
    let pattern = pattern(query);
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    scored
        .into_iter()
        .map(|(score, index)| FileHit {
            index,
            score,
            hits: indices(&pattern, &mut matcher, &files[index].rel),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn index(paths: &[&str]) -> FileIndex {
        let mut files: Vec<FileEntry> = paths
            .iter()
            .map(|p| FileEntry::new(p.to_string()))
            .collect();
        files.sort_by(|a, b| a.rel.cmp(&b.rel));
        FileIndex { files }
    }

    fn names(index: &FileIndex, hits: &[FileHit]) -> Vec<String> {
        hits.iter()
            .map(|h| index.files[h.index].rel.clone())
            .collect()
    }

    #[test]
    fn file_name_matches_beat_directory_matches() {
        let idx = index(&[
            "src/editor/mod.rs",
            "editor.rs",
            "docs/editor_notes/other.txt",
            "crates/editor/src/lib.rs",
        ]);
        let hits = match_files(&idx, "editor", 10);
        assert_eq!(idx.files[hits[0].index].rel, "editor.rs");
        assert_eq!(hits.len(), 4);
    }

    #[test]
    fn fuzzy_subsequence_and_highlights() {
        let idx = index(&["src/main.rs", "src/model.rs", "README.md"]);
        let hits = match_files(&idx, "smrs", 10);
        assert!(names(&idx, &hits).contains(&"src/main.rs".to_string()));
        let main = hits
            .iter()
            .find(|h| idx.files[h.index].rel == "src/main.rs")
            .unwrap();
        // s of src, m of main, r and s of rs
        assert!(main.hits.contains(&0));
        assert!(main.hits.len() >= 4);
        assert!(match_files(&idx, "zzz", 10).is_empty());
    }

    #[test]
    fn shorter_paths_win_ties() {
        let idx = index(&["a/b/c/util.rs", "util.rs"]);
        let hits = match_files(&idx, "util.rs", 10);
        assert_eq!(idx.files[hits[0].index].rel, "util.rs");
    }

    #[test]
    fn limit_and_empty_query() {
        let idx = index(&["a", "b", "c"]);
        assert_eq!(match_files(&idx, "", 2).len(), 2);
        assert_eq!(match_files(&idx, "  ", 10).len(), 3);
        let many: Vec<String> = (0..50).map(|n| format!("dir/file{n}.rs")).collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(match_files(&index(&refs), "file", 10).len(), 10);
    }

    #[test]
    fn parallel_path_gives_the_same_best_hit() {
        let many: Vec<String> = (0..PARALLEL_FROM + 500)
            .map(|n| format!("dir{}/file{n}.rs", n % 40))
            .collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        let idx = index(&refs);
        let hits = match_files(&idx, "file4242.rs", 5);
        assert_eq!(idx.files[hits[0].index].name(), "file4242.rs");
    }

    #[test]
    fn insert_and_remove_keep_order() {
        let mut idx = index(&["a.rs", "d/x.rs", "d/y.rs", "e.rs"]);
        idx.insert("b.rs".into());
        idx.insert("b.rs".into());
        assert_eq!(idx.len(), 5);
        idx.remove("d");
        assert_eq!(
            names(&idx, &match_files(&idx, "", 10)),
            vec!["a.rs", "b.rs", "e.rs"]
        );
        idx.remove("a.rs");
        assert!(!idx.contains("a.rs"));
    }

    fn fixture(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("neu-idx-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("target")).unwrap();
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        fs::write(dir.join("src/a.rs"), "").unwrap();
        fs::write(dir.join("target/out.o"), "").unwrap();
        fs::write(dir.join(".git/HEAD"), "").unwrap();
        fs::write(dir.join(".env"), "").unwrap();
        dir
    }

    #[test]
    fn walk_respects_gitignore_and_hides_git() {
        let dir = fixture("walk");
        let idx = FileIndex::build(&dir, false);
        let all: Vec<&str> = idx.files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(all, vec![".env", ".gitignore", "src/a.rs"]);
        let with_ignored = FileIndex::build(&dir, true);
        assert!(with_ignored.contains("target/out.o"));
        assert!(!with_ignored.contains(".git/HEAD"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn changes_are_applied_without_a_rescan() {
        let dir = fixture("changes");
        let mut idx = FileIndex::build(&dir, false);
        fs::write(dir.join("src/b.rs"), "").unwrap();
        fs::remove_file(dir.join("src/a.rs")).unwrap();
        fs::create_dir_all(dir.join("new")).unwrap();
        fs::write(dir.join("new/c.rs"), "").unwrap();
        idx.apply_changes(
            &dir,
            &[dir.join("src/b.rs"), dir.join("src/a.rs"), dir.join("new")],
            false,
        );
        assert!(idx.contains("src/b.rs") && idx.contains("new/c.rs"));
        assert!(!idx.contains("src/a.rs"));
        let _ = fs::remove_dir_all(&dir);
    }
}
