use std::{
    collections::HashMap,
    io::{self, ErrorKind},
    ops::Range,
    path::{Path, PathBuf},
    time::Instant,
};

use gpui::{App, AppContext, Context, Entity, EntityId, EventEmitter, Global, WeakEntity};
use workspace::DiskState;

use crate::{
    Text,
    change::{Batch, Change, ChangeSpan, LineEdit, line_edits},
    history::{EditKind, History},
    language::language_for_path,
    selection::SelectionSet,
    syntax::{Syntax, input_edit},
};

// what one applied batch did, enough for views to follow along
#[derive(Clone, Debug)]
pub struct Applied {
    pub spans: Vec<ChangeSpan>,
    pub lines: Vec<LineEdit>,
    // the edits themselves in pre edit char coordinates, for language servers
    pub edits: Vec<(Range<usize>, String)>,
}

#[derive(Clone, Debug)]
pub enum BufferEvent {
    // `origin` is the view that made the edit, it already knows its selections
    // one entry per applied batch, in order
    Edited {
        applied: Vec<Applied>,
        origin: Option<EntityId>,
    },
    Reparsed,
    Saved,
    // path, disk state or content reloaded from disk changed
    Meta,
}

impl EventEmitter<BufferEvent> for Buffer {}

// text shared by every view on the same file, with its history and syntax tree
#[derive(Default)]
pub struct Buffer {
    text: Text,
    history: History,
    version: u64,
    path: Option<PathBuf>,
    syntax: Syntax,
    disk: DiskState,
    // what the file on disk held at the last load or save
    saved: Text,
    // false for a path that was never saved, so its absence is not a deletion
    on_disk: bool,
}

impl Buffer {
    pub fn new(text: Text, path: Option<PathBuf>) -> Self {
        let mut syntax = Syntax::default();
        syntax.set_language(path.as_deref().and_then(language_for_path));
        Self {
            saved: text.clone(),
            text,
            history: History::default(),
            version: 0,
            path,
            syntax,
            disk: DiskState::Clean,
            on_disk: false,
        }
    }

    pub fn text(&self) -> &Text {
        &self.text
    }

    pub fn syntax(&self) -> &Syntax {
        &self.syntax
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn content(&self) -> String {
        self.text.text_for_range(0..self.text.len())
    }

    // applies edits (char ranges, sorted, not overlapping) as one undoable step
    pub fn replace_ranges(
        &mut self,
        edits: &[(Range<usize>, String)],
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(first) = edits.first() else {
            return false;
        };
        let cursor = SelectionSet::single(crate::selection::Selection::cursor(first.0.start));
        self.edit(edits, &cursor, &cursor, EditKind::Other, None, cx)
    }

    pub fn disk_state(&self) -> DiskState {
        self.disk
    }

    pub fn is_dirty(&self) -> bool {
        self.history.is_dirty()
    }

    // applies edits without recording history, `edits` sorted and non overlapping
    fn apply(&mut self, edits: &[(Range<usize>, String)]) -> Option<(Batch, Applied)> {
        let edits: Vec<&(Range<usize>, String)> = edits
            .iter()
            .filter(|(range, new)| !(range.is_empty() && new.is_empty()))
            .collect();
        if edits.is_empty() {
            return None;
        }
        let pairs: Vec<(Range<usize>, &str)> =
            edits.iter().map(|(r, t)| (r.clone(), t.as_str())).collect();
        let lines = line_edits(&self.text, &pairs);
        let batch = Batch(
            edits
                .iter()
                .map(|(range, new)| Change {
                    start: range.start,
                    old: self.text.text_for_range(range.clone()),
                    new: new.clone(),
                })
                .collect(),
        );
        let spans = batch.spans();
        let applied_edits: Vec<(Range<usize>, String)> =
            edits.iter().map(|(r, t)| (r.clone(), t.clone())).collect();
        // back to front keeps the earlier ranges valid
        for (range, new) in edits.iter().rev() {
            let old = self.syntax.language.is_some().then(|| self.text.clone());
            self.text.replace(range.clone(), new);
            if let Some(old) = old {
                let edit = input_edit(&old, range, &self.text, new.chars().count());
                self.syntax.edit(edit);
            }
        }
        self.version += 1;
        Some((
            batch,
            Applied {
                spans,
                lines,
                edits: applied_edits,
            },
        ))
    }

    // records one edit step, `None` when every edit was a no-op
    pub fn apply_edit(
        &mut self,
        edits: &[(Range<usize>, String)],
        before: &SelectionSet,
        after: &SelectionSet,
        kind: EditKind,
        now: Instant,
    ) -> Option<Applied> {
        let (batch, applied) = self.apply(edits)?;
        self.history
            .push(batch, before.clone(), after.clone(), kind, now);
        Some(applied)
    }

    pub fn apply_undo(&mut self) -> Option<(Vec<Applied>, SelectionSet)> {
        let replay = self.history.undo()?;
        Some((self.replay(replay.batches), replay.selections))
    }

    pub fn apply_redo(&mut self) -> Option<(Vec<Applied>, SelectionSet)> {
        let replay = self.history.redo()?;
        Some((self.replay(replay.batches), replay.selections))
    }

    fn replay(&mut self, batches: Vec<Batch>) -> Vec<Applied> {
        batches
            .into_iter()
            .filter_map(|batch| {
                let edits: Vec<_> = batch
                    .0
                    .iter()
                    .map(|c| (c.start..c.start + c.old.chars().count(), c.new.clone()))
                    .collect();
                self.apply(&edits).map(|(_, applied)| applied)
            })
            .collect()
    }

    pub fn edit(
        &mut self,
        edits: &[(Range<usize>, String)],
        before: &SelectionSet,
        after: &SelectionSet,
        kind: EditKind,
        origin: Option<EntityId>,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.apply_edit(edits, before, after, kind, Instant::now()) {
            Some(applied) => {
                cx.emit(BufferEvent::Edited {
                    applied: vec![applied],
                    origin,
                });
                self.reparse(cx);
                cx.notify();
                true
            }
            None => false,
        }
    }

    // edits until `end_group` are one undo step
    pub fn begin_group(&mut self) {
        self.history.begin_group();
    }

    pub fn end_group(&mut self) {
        self.history.end_group();
    }

    pub fn undo(
        &mut self,
        origin: Option<EntityId>,
        cx: &mut Context<Self>,
    ) -> Option<SelectionSet> {
        let (applied, selections) = self.apply_undo()?;
        self.after_replay(applied, origin, cx);
        Some(selections)
    }

    pub fn redo(
        &mut self,
        origin: Option<EntityId>,
        cx: &mut Context<Self>,
    ) -> Option<SelectionSet> {
        let (applied, selections) = self.apply_redo()?;
        self.after_replay(applied, origin, cx);
        Some(selections)
    }

    fn after_replay(
        &mut self,
        applied: Vec<Applied>,
        origin: Option<EntityId>,
        cx: &mut Context<Self>,
    ) {
        cx.emit(BufferEvent::Edited { applied, origin });
        self.reparse(cx);
        cx.notify();
    }

    pub fn save(&mut self, path: &Path, cx: &mut Context<Self>) -> io::Result<()> {
        self.text.save(path)?;
        self.history.mark_saved();
        self.disk = DiskState::Clean;
        self.on_disk = true;
        self.saved = self.text.clone();
        if self.path.as_deref() != Some(path) {
            self.path = Some(path.to_path_buf());
            self.syntax.set_language(language_for_path(path));
            self.reparse(cx);
        }
        cx.emit(BufferEvent::Saved);
        cx.notify();
        Ok(())
    }

    // replaces the content with what is on disk, forgetting history
    pub fn reload(&mut self, text: Text, cx: &mut Context<Self>) {
        let len = self.text.len();
        let content = text.text_for_range(0..text.len());
        if let Some((_, applied)) = self.apply(&[(0..len, content)]) {
            cx.emit(BufferEvent::Edited {
                applied: vec![applied],
                origin: None,
            });
        }
        self.history = History::default();
        self.saved = text;
        self.disk = DiskState::Clean;
        self.on_disk = true;
        self.reparse(cx);
        cx.emit(BufferEvent::Meta);
        cx.notify();
    }

    // compares the file with what we last loaded or saved, so our own saves are not changes
    // an unedited buffer follows the file, an edited one is only flagged
    fn check_disk(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let state = match Text::open(&path) {
            Ok(disk) => {
                let same = disk.rope() == self.saved.rope();
                if same {
                    self.on_disk = true;
                    DiskState::Clean
                } else if self.is_dirty() {
                    self.on_disk = true;
                    DiskState::Changed
                } else {
                    self.reload(disk, cx);
                    return;
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                if !self.on_disk {
                    return;
                }
                DiskState::Deleted
            }
            Err(_) => return,
        };
        if state != self.disk {
            self.disk = state;
            cx.emit(BufferEvent::Meta);
            cx.notify();
        }
    }

    fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.syntax.set_language(language_for_path(&path));
        self.path = Some(path);
        self.reparse(cx);
        cx.emit(BufferEvent::Meta);
        cx.notify();
    }

    // parses on a background thread, one parse at a time
    pub fn reparse(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.syntax.start_parse(&self.text) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let tree = cx.background_spawn(async move { job.run() }).await;
            this.update(cx, |this, cx| {
                let more = this.syntax.finish_parse(tree);
                cx.emit(BufferEvent::Reparsed);
                cx.notify();
                if more {
                    this.reparse(cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

// open buffers by canonical path, so every view of a file shares one buffer
#[derive(Default)]
struct Registry(HashMap<PathBuf, WeakEntity<Buffer>>);

impl Global for Registry {}

fn canonical(path: &Path) -> PathBuf {
    if let Ok(path) = std::fs::canonicalize(path) {
        return path;
    }
    // a file that does not exist yet: canonicalize its folder
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    match (
        absolute
            .parent()
            .and_then(|p| std::fs::canonicalize(p).ok()),
        absolute.file_name(),
    ) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => absolute,
    }
}

impl Buffer {
    // a missing file opens as an empty buffer that is created on save
    pub fn open(path: &Path, cx: &mut App) -> io::Result<Entity<Buffer>> {
        let key = canonical(path);
        if let Some(existing) = cx
            .try_global::<Registry>()
            .and_then(|r| r.0.get(&key))
            .and_then(|weak| weak.upgrade())
        {
            return Ok(existing);
        }
        let (text, existed) = match Text::open(path) {
            Ok(text) => (text, true),
            Err(err) if err.kind() == ErrorKind::NotFound => (Text::default(), false),
            Err(err) => return Err(err),
        };
        let buffer = cx.new(|cx| {
            let mut buffer = Buffer::new(text, Some(key.clone()));
            buffer.on_disk = existed;
            buffer.reparse(cx);
            buffer
        });
        if !cx.has_global::<Registry>() {
            cx.set_global(Registry::default());
        }
        cx.global_mut::<Registry>()
            .0
            .insert(key, buffer.downgrade());
        Ok(buffer)
    }

    // the buffer of an open file, without opening it
    pub fn find_open(path: &Path, cx: &App) -> Option<Entity<Buffer>> {
        cx.try_global::<Registry>()
            .and_then(|r| r.0.get(&canonical(path)))
            .and_then(|weak| weak.upgrade())
    }

    // looks at every open buffer on or below one of the changed paths
    pub fn sync_with_disk(changed: &[PathBuf], cx: &mut App) {
        for buffer in Self::open_buffers(cx) {
            let affected = buffer
                .read(cx)
                .path()
                .is_some_and(|path| changed.iter().any(|c| path.starts_with(c)));
            if affected {
                buffer.update(cx, |buffer, cx| buffer.check_disk(cx));
            }
        }
    }

    // follows a rename or move of `from` to `to`, a directory moves everything inside it
    pub fn path_moved(from: &Path, to: &Path, cx: &mut App) {
        let from = canonical(from);
        let to = canonical(to);
        for buffer in Self::open_buffers(cx) {
            let Some(path) = buffer.read(cx).path().map(Path::to_path_buf) else {
                continue;
            };
            let Ok(rest) = path.strip_prefix(&from) else {
                continue;
            };
            let moved = if rest.as_os_str().is_empty() {
                to.clone()
            } else {
                to.join(rest)
            };
            let registry = &mut cx.global_mut::<Registry>().0;
            registry.remove(&path);
            registry.insert(moved.clone(), buffer.downgrade());
            buffer.update(cx, |buffer, cx| buffer.set_path(moved, cx));
        }
    }

    fn open_buffers(cx: &App) -> Vec<Entity<Buffer>> {
        cx.try_global::<Registry>()
            .map(|r| r.0.values().filter_map(|w| w.upgrade()).collect())
            .unwrap_or_default()
    }

    // registers a buffer saved under a new path, so later opens find it
    pub fn register(buffer: &Entity<Buffer>, path: &Path, cx: &mut App) {
        if !cx.has_global::<Registry>() {
            cx.set_global(Registry::default());
        }
        cx.global_mut::<Registry>()
            .0
            .insert(canonical(path), buffer.downgrade());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::Selection;
    use std::time::Duration;

    fn at(offset: usize) -> SelectionSet {
        SelectionSet::single(Selection::cursor(offset))
    }

    fn edit(b: &mut Buffer, range: Range<usize>, text: &str, now: Instant) {
        let end = range.start + text.chars().count();
        b.apply_edit(
            &[(range.clone(), text.to_string())],
            &at(range.start),
            &at(end),
            EditKind::Insert,
            now,
        );
    }

    fn content(b: &Buffer) -> String {
        b.text().text_for_range(0..b.text().len())
    }

    #[test]
    fn edit_undo_redo_roundtrip_with_groups() {
        let mut b = Buffer::new(Text::with_text("x"), None);
        let t = Instant::now();
        edit(&mut b, 1..1, "a", t);
        edit(&mut b, 2..2, "b", t + Duration::from_millis(50));
        assert_eq!(content(&b), "xab");
        let (applied, sels) = b.apply_undo().unwrap();
        assert_eq!(applied.len(), 2);
        assert_eq!(content(&b), "x");
        assert_eq!(sels, at(1));
        let (_, sels) = b.apply_redo().unwrap();
        assert_eq!(content(&b), "xab");
        assert_eq!(sels, at(3));
        assert!(b.apply_redo().is_none());
    }

    #[test]
    fn multi_edit_batch_and_undo() {
        let mut b = Buffer::new(Text::with_text("a b c"), None);
        let edits = vec![(0..1, "xx".to_string()), (4..5, String::new())];
        let applied = b
            .apply_edit(&edits, &at(0), &at(0), EditKind::Other, Instant::now())
            .unwrap();
        assert_eq!(content(&b), "xx b ");
        assert_eq!(applied.spans.len(), 2);
        b.apply_undo().unwrap();
        assert_eq!(content(&b), "a b c");
    }

    #[test]
    fn noop_edits_are_ignored() {
        let mut b = Buffer::new(Text::with_text("a"), None);
        assert!(
            b.apply_edit(
                &[(1..1, String::new())],
                &at(1),
                &at(1),
                EditKind::Other,
                Instant::now()
            )
            .is_none()
        );
        assert!(!b.is_dirty());
        assert_eq!(b.version(), 0);
    }

    #[test]
    fn dirty_follows_history() {
        let mut b = Buffer::new(Text::with_text(""), None);
        edit(&mut b, 0..0, "a", Instant::now());
        assert!(b.is_dirty());
        b.apply_undo().unwrap();
        assert!(!b.is_dirty());
    }

    #[test]
    fn syntax_tree_follows_edits() {
        let mut b = Buffer::new(Text::with_text("fn a() {}"), Some("x.rs".into()));
        let job = b.syntax.start_parse(&b.text).unwrap();
        b.syntax.finish_parse(job.run());
        edit(&mut b, 3..4, "zed", Instant::now());
        let spans = b.syntax().highlights(b.text(), 0..b.text().len_bytes());
        assert!(spans.iter().any(|(r, _)| r.start == 3 && r.end == 6));
    }
}
