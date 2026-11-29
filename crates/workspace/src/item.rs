use std::path::{Path, PathBuf};

use gpui::{
    AnyView, App, Context, Entity, EntityId, FocusHandle, Focusable, Render, SharedString,
    Subscription, Task, Window,
};

use crate::{SavedItem, Workspace};

// how an item's file relates to what is on disk
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiskState {
    #[default]
    Clean,
    // the file changed on disk while there are unsaved edits
    Changed,
    Deleted,
}

// progress of the process an item stands for, drawn as a dot in its tab
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemStatus {
    Running,
    Success,
    Failed(i32),
}

// what the title of a terminal's pane and the status bar say about its process
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PtyInfo {
    // program name of the shell, like `zsh`
    pub shell: String,
    pub pid: i32,
    pub cols: usize,
    pub rows: usize,
    // short name of the command a block is running, like `watch` for `cargo watch`
    pub command: Option<String>,
}

// something a pane can show, rendered through gpui `Render`
pub trait Item: Render + Focusable + Sized {
    fn title(&self, cx: &App) -> SharedString;

    fn is_dirty(&self, _cx: &App) -> bool {
        false
    }

    fn path(&self, _cx: &App) -> Option<PathBuf> {
        None
    }

    // 1 based line and column
    fn cursor_position(&self, _cx: &App) -> Option<(usize, usize)> {
        None
    }

    // moves the cursor to a 1 based line and column and selects `len` chars there
    fn go_to(
        &mut self,
        _line: usize,
        _col: usize,
        _len: usize,
        _center: bool,
        _cx: &mut Context<Self>,
    ) {
    }

    fn selected_text(&self, _cx: &App) -> Option<String> {
        None
    }

    fn line_count(&self, _cx: &App) -> Option<usize> {
        None
    }

    // the editing mode line shown in the status bar, such as vim's mode
    fn mode_text(&self, _cx: &App) -> Option<String> {
        None
    }

    // the process behind a terminal
    fn pty_info(&self, _cx: &App) -> Option<PtyInfo> {
        None
    }

    // the language of a file, as the status bar names it
    fn language_name(&self, _cx: &App) -> Option<String> {
        None
    }

    // the chip in the pane header of an item tethered to a terminal block
    fn tether_label(&self, _cx: &App) -> Option<String> {
        None
    }

    // the tether chip was clicked
    fn tether_focus(&mut self, _cx: &mut Context<Self>) {}

    // directory new terminals started next to this item should use
    fn working_dir(&self, cx: &App) -> Option<PathBuf> {
        self.path(cx)?.parent().map(Path::to_path_buf)
    }

    // id other processes use to refer to this item, like a terminal id
    fn origin_id(&self) -> Option<u64> {
        None
    }

    // terminals do not receive files, new files go to another pane
    fn is_terminal(&self) -> bool {
        false
    }

    // true once the item has nothing left to show and its pane should close
    fn is_finished(&self, _cx: &App) -> bool {
        false
    }

    // what is still running in the item, asked before closing it
    fn busy_reason(&self, _cx: &App) -> Option<String> {
        None
    }

    // identifies what the item shows when it is not a file, so it is opened only once
    fn view_key(&self) -> Option<String> {
        None
    }

    // identity of the shared content, views on the same content share it
    fn buffer_id(&self) -> Option<EntityId> {
        None
    }

    fn disk_state(&self, _cx: &App) -> DiskState {
        DiskState::Clean
    }

    // paths dropped on the item, true when it took them
    fn drop_paths(
        &mut self,
        _paths: &[PathBuf],
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> bool {
        false
    }

    // true when the content was saved
    fn save(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Task<bool> {
        Task::ready(true)
    }

    // another view on the same content, used by splits and new tabs
    fn duplicate(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Entity<Self>> {
        None
    }

    // what a session needs to bring the item back, none for items that are not restored
    fn saved(&self, _cx: &App) -> Option<SavedItem> {
        None
    }

    // the state of the task the item runs, if it is one
    fn status(&self, _cx: &App) -> Option<ItemStatus> {
        None
    }
}

// object safe view of an item, implemented for every `Entity<impl Item>`
pub trait ItemHandle {
    fn title(&self, cx: &App) -> SharedString;
    fn is_dirty(&self, cx: &App) -> bool;
    fn path(&self, cx: &App) -> Option<PathBuf>;
    fn cursor_position(&self, cx: &App) -> Option<(usize, usize)>;
    fn buffer_id(&self, cx: &App) -> Option<EntityId>;
    fn go_to(&self, line: usize, col: usize, len: usize, center: bool, cx: &mut App);
    fn selected_text(&self, cx: &App) -> Option<String>;
    fn line_count(&self, cx: &App) -> Option<usize>;
    fn mode_text(&self, cx: &App) -> Option<String>;
    fn pty_info(&self, cx: &App) -> Option<PtyInfo>;
    fn language_name(&self, cx: &App) -> Option<String>;
    fn view_key(&self, cx: &App) -> Option<String>;
    fn working_dir(&self, cx: &App) -> Option<PathBuf>;
    fn tether_label(&self, cx: &App) -> Option<String>;
    fn tether_focus(&self, cx: &mut App);
    fn origin_id(&self, cx: &App) -> Option<u64>;
    fn is_terminal(&self, cx: &App) -> bool;
    fn is_finished(&self, cx: &App) -> bool;
    fn busy_reason(&self, cx: &App) -> Option<String>;
    fn item_id(&self) -> EntityId;
    fn disk_state(&self, cx: &App) -> DiskState;
    fn drop_paths(&self, paths: &[PathBuf], window: &mut Window, cx: &mut App) -> bool;
    fn save(&self, window: &mut Window, cx: &mut App) -> Task<bool>;
    fn duplicate(&self, window: &mut Window, cx: &mut App) -> Option<Box<dyn ItemHandle>>;
    fn saved(&self, cx: &App) -> Option<SavedItem>;
    fn status(&self, cx: &App) -> Option<ItemStatus>;
    fn boxed_clone(&self) -> Box<dyn ItemHandle>;
    fn to_any(&self) -> AnyView;
    fn focus_handle(&self, cx: &App) -> FocusHandle;
    // re-render the workspace whenever the item notifies, close its tab once finished
    fn observe(&self, window: &mut Window, cx: &mut Context<Workspace>) -> Subscription;
}

impl<T: Item + 'static> ItemHandle for Entity<T> {
    fn title(&self, cx: &App) -> SharedString {
        self.read(cx).title(cx)
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.read(cx).is_dirty(cx)
    }

    fn path(&self, cx: &App) -> Option<PathBuf> {
        self.read(cx).path(cx)
    }

    fn cursor_position(&self, cx: &App) -> Option<(usize, usize)> {
        self.read(cx).cursor_position(cx)
    }

    fn buffer_id(&self, cx: &App) -> Option<EntityId> {
        let _ = cx;
        self.read(cx).buffer_id()
    }

    fn working_dir(&self, cx: &App) -> Option<PathBuf> {
        self.read(cx).working_dir(cx)
    }

    fn tether_label(&self, cx: &App) -> Option<String> {
        self.read(cx).tether_label(cx)
    }

    fn tether_focus(&self, cx: &mut App) {
        self.update(cx, |this, cx| this.tether_focus(cx))
    }

    fn go_to(&self, line: usize, col: usize, len: usize, center: bool, cx: &mut App) {
        self.update(cx, |this, cx| this.go_to(line, col, len, center, cx))
    }

    fn selected_text(&self, cx: &App) -> Option<String> {
        Item::selected_text(self.read(cx), cx)
    }

    fn line_count(&self, cx: &App) -> Option<usize> {
        self.read(cx).line_count(cx)
    }

    fn mode_text(&self, cx: &App) -> Option<String> {
        self.read(cx).mode_text(cx)
    }

    fn pty_info(&self, cx: &App) -> Option<PtyInfo> {
        self.read(cx).pty_info(cx)
    }

    fn language_name(&self, cx: &App) -> Option<String> {
        self.read(cx).language_name(cx)
    }

    fn view_key(&self, cx: &App) -> Option<String> {
        self.read(cx).view_key()
    }

    fn origin_id(&self, cx: &App) -> Option<u64> {
        self.read(cx).origin_id()
    }

    fn is_terminal(&self, cx: &App) -> bool {
        self.read(cx).is_terminal()
    }

    fn is_finished(&self, cx: &App) -> bool {
        self.read(cx).is_finished(cx)
    }

    fn busy_reason(&self, cx: &App) -> Option<String> {
        self.read(cx).busy_reason(cx)
    }

    fn item_id(&self) -> EntityId {
        self.entity_id()
    }

    fn disk_state(&self, cx: &App) -> DiskState {
        self.read(cx).disk_state(cx)
    }

    fn drop_paths(&self, paths: &[PathBuf], window: &mut Window, cx: &mut App) -> bool {
        self.update(cx, |this, cx| this.drop_paths(paths, window, cx))
    }

    fn save(&self, window: &mut Window, cx: &mut App) -> Task<bool> {
        self.update(cx, |this, cx| this.save(window, cx))
    }

    fn duplicate(&self, window: &mut Window, cx: &mut App) -> Option<Box<dyn ItemHandle>> {
        let copy = self.update(cx, |this, cx| this.duplicate(window, cx))?;
        Some(Box::new(copy))
    }

    fn saved(&self, cx: &App) -> Option<SavedItem> {
        self.read(cx).saved(cx)
    }

    fn status(&self, cx: &App) -> Option<ItemStatus> {
        self.read(cx).status(cx)
    }

    fn boxed_clone(&self) -> Box<dyn ItemHandle> {
        Box::new(self.clone())
    }

    fn to_any(&self) -> AnyView {
        self.clone().into()
    }

    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus_handle(cx)
    }

    fn observe(&self, window: &mut Window, cx: &mut Context<Workspace>) -> Subscription {
        cx.observe_in(self, window, |this, item, window, cx| {
            let id = item.entity_id();
            if item.read(cx).is_finished(cx) {
                cx.defer_in(window, move |this, window, cx| {
                    this.close_finished(id, window, cx)
                });
            } else {
                if item.read(cx).is_dirty(cx) {
                    this.keep_open(id);
                }
                cx.notify();
            }
        })
    }
}
