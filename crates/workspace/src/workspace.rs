use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{
    Action, AnyElement, App, Bounds, Context, DragMoveEvent, EntityId, EventEmitter, ExternalPaths,
    FocusHandle, InteractiveElement, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, PromptLevel, Render, SharedString, Styled, Subscription, Window,
    actions, canvas, div, prelude::*, px, relative,
};
use theme::{Theme, metrics};

use crate::{
    DraggedPaths,
    item::{DiskState, ItemHandle},
    layout::{DropZone, Layout},
    split_tree::{Axis, Direction, PaneId, Side, SplitPath, SplitTree},
    tiles::{self, Accent, PaneSlot, StripSlot},
};

actions!(
    workspace,
    [
        NewFile,
        CloseTab,
        NextTab,
        PrevTab,
        SplitRight,
        SplitDown,
        FocusPaneLeft,
        FocusPaneRight,
        FocusPaneUp,
        FocusPaneDown
    ]
);

// selects the tab at a 0 based index of the active pane
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct ActivateTab(pub usize);

// what the workspace asks its owner to do
pub enum WorkspaceEvent {
    // paths dropped on a pane that did not take them, the pane is focused
    OpenPaths {
        paths: Vec<PathBuf>,
        pane: PaneId,
        zone: DropZone,
    },
    // a split was asked while a terminal is active, the owner starts a new one next to it
    SplitTerminal(Axis),
    // a tile was right clicked, the owner offers what can be done with it
    TabMenu(EntityId),
    // files dropped on the strip, the owner opens them as reserve tiles
    OpenReserve(Vec<PathBuf>),
}

impl EventEmitter<WorkspaceEvent> for Workspace {}

// builds the item shown in new tabs and new splits
pub type ItemFactory = Rc<dyn Fn(&mut Window, &mut App) -> Box<dyn ItemHandle>>;

// how a file lands in the panes
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    // a tab that the next preview replaces
    Preview,
    Tab,
    // a new pane to the right of the target
    Split,
}

pub(crate) struct PaneItem {
    pub handle: Box<dyn ItemHandle>,
    // open order key, the reserve of the strip is sorted by it
    pub order: f64,
    _subscription: Subscription,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileState {
    // shown in the focused pane
    Active,
    // shown in another pane
    Bonded,
    // open but not visible
    Reserve,
}

// everything the strip and the pane headers draw of one item
#[derive(Clone, Debug)]
pub struct StripTile {
    pub item: EntityId,
    pub pane: PaneId,
    pub ix: usize,
    pub state: TileState,
    // 1 based position in the strip
    pub number: usize,
    pub kind: String,
    pub accent: Accent,
    pub symbol: String,
    pub name: String,
    pub dirty: bool,
    pub running: bool,
    // the command a terminal runs, shown instead of the shell name meanwhile
    pub command: Option<String>,
    pub preview: bool,
    pub disk: DiskState,
    pub status: Option<crate::ItemStatus>,
    pub tint: Option<gpui::Hsla>,
    // file or working directory, empty when there is none
    pub location: PathBuf,
}

// payload of a tab drag
#[derive(Clone)]
pub(crate) struct DraggedTab {
    pub item: EntityId,
}

pub(crate) struct TabDragPreview {
    title: SharedString,
}

impl TabDragPreview {
    pub fn new(title: SharedString) -> Self {
        Self { title }
    }
}

impl Render for TabDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        div()
            .px_3()
            .py_1()
            .rounded(px(4.))
            .bg(theme.mantle)
            .border_1()
            .border_color(theme.surface0)
            .text_sm()
            .text_color(theme.fg)
            .child(self.title.clone())
    }
}

// what the pointer is aiming at during a drag, drawn as an indicator
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Hint {
    // between tiles of the reserve, `owner` is the element that reported it
    Insert { ix: usize, owner: u64 },
    Zone { pane: PaneId, zone: DropZone },
}

pub struct Workspace {
    pub(crate) layout: Layout<PaneItem>,
    factory: ItemFactory,
    // split being dragged and the last painted bounds of every split
    drag: Option<(SplitPath, Axis)>,
    split_bounds: Rc<RefCell<HashMap<SplitPath, Bounds<Pixels>>>>,
    next_order: Cell<f64>,
    // focus target while the only pane has no tabs
    empty_focus: FocusHandle,
    pub(crate) hint: Option<Hint>,
    // cmd+p needs a root, the empty state dims it without one
    has_root: bool,
    // the folders of the window, pane headers show paths relative to them
    roots: Vec<PathBuf>,
}

impl Workspace {
    pub fn new(factory: ItemFactory, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = Self {
            layout: Layout::new(),
            factory,
            drag: None,
            split_bounds: Rc::default(),
            next_order: Cell::new(1.),
            empty_focus: cx.focus_handle(),
            hint: None,
            has_root: false,
            roots: Vec::new(),
        };
        window.focus(&this.empty_focus);
        this
    }

    // how many panes are showing
    pub fn pane_count(&self) -> usize {
        self.layout.pane_ids().len()
    }

    pub fn active_item(&self) -> Option<&dyn ItemHandle> {
        self.layout.active_item().map(|i| i.handle.as_ref())
    }

    // the item files go to: the active one unless it is a terminal, else the one in the pane
    // that was in front last. Tasks and tests act on this item
    pub fn file_item(&self, cx: &App) -> Option<&dyn ItemHandle> {
        let pane = self.layout.target_pane(|i| i.handle.is_terminal(cx))?;
        let item = self.layout.pane(pane)?.active_item()?;
        Some(item.handle.as_ref())
    }

    pub fn active_pane(&self) -> PaneId {
        self.layout.active()
    }

    // panes in visual order
    pub fn pane_ids(&self) -> Vec<PaneId> {
        self.layout.pane_ids()
    }

    pub fn pane_titles(&self, pane: PaneId, cx: &App) -> Vec<String> {
        self.layout.pane(pane).map_or_else(Vec::new, |p| {
            p.items
                .iter()
                .map(|i| i.handle.title(cx).to_string())
                .collect()
        })
    }

    pub fn pane_active_ix(&self, pane: PaneId) -> Option<usize> {
        self.layout.pane(pane).map(|p| p.active)
    }

    pub fn preview_ix(&self, pane: PaneId) -> Option<usize> {
        self.layout.pane(pane)?.preview
    }

    pub fn pane_item(&self, pane: PaneId, ix: usize) -> Option<&dyn ItemHandle> {
        Some(self.layout.pane(pane)?.items.get(ix)?.handle.as_ref())
    }

    pub fn tree(&self) -> &SplitTree {
        &self.layout.tree
    }

    pub(crate) fn make_item(
        &self,
        handle: Box<dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneItem {
        let subscription = handle.observe(window, cx);
        let order = self.next_order.get();
        self.next_order.set(order + 1.);
        PaneItem {
            handle,
            order,
            _subscription: subscription,
        }
    }

    // focus goes to the active tab of the active pane, or to the empty state
    pub(crate) fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_item() {
            Some(item) => window.focus(&item.focus_handle(cx)),
            None => window.focus(&self.empty_focus),
        }
    }

    // shows the tab, `focus` also moves the keyboard focus into it
    pub(crate) fn show_tab(
        &mut self,
        pane: PaneId,
        ix: usize,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.layout.pane_mut(pane) else {
            return;
        };
        state.active = ix.min(state.items.len().saturating_sub(1));
        self.layout.set_active(pane);
        if focus {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn activate_tab(
        &mut self,
        pane: PaneId,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_tab(pane, ix, true, window, cx);
    }

    // shows and focuses the tab already holding this file, `keep` makes a preview permanent
    pub fn focus_path(
        &mut self,
        path: &Path,
        keep: bool,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let found = self
            .layout
            .find(|item| item.handle.path(cx).as_deref() == Some(path));
        self.reveal_found(found, keep, focus, window, cx)
    }

    // shows and focuses the tab whose item has this view key
    pub fn focus_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let found = self
            .layout
            .find(|item| item.handle.view_key(cx).as_deref() == Some(key));
        self.reveal_found(found, true, true, window, cx)
    }

    // shows and focuses the tab of the item with this origin id
    pub fn focus_origin(
        &mut self,
        origin: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let found = self
            .layout
            .find(|item| item.handle.origin_id(cx) == Some(origin));
        self.reveal_found(found, false, true, window, cx)
    }

    fn reveal_found(
        &mut self,
        found: Option<(PaneId, usize)>,
        keep: bool,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((pane, ix)) = found else {
            return false;
        };
        if keep && let Some(state) = self.layout.pane_mut(pane) {
            state.keep_open(ix);
        }
        self.show_tab(pane, ix, focus, window, cx);
        true
    }

    pub fn item_by_id(&self, id: EntityId, cx: &App) -> Option<Box<dyn ItemHandle>> {
        let _ = cx;
        self.layout
            .items()
            .find(|(_, item)| item.handle.item_id() == id)
            .map(|(_, item)| item.handle.boxed_clone())
    }

    // the item showing this file, shown or not
    pub fn item_by_path(&self, path: &Path, cx: &App) -> Option<Box<dyn ItemHandle>> {
        self.layout
            .items()
            .find(|(_, item)| item.handle.path(cx).as_deref() == Some(path))
            .map(|(_, item)| item.handle.boxed_clone())
    }

    // the item with this view key, shown or not
    pub fn item_by_key(&self, key: &str, cx: &App) -> Option<Box<dyn ItemHandle>> {
        self.layout
            .items()
            .find(|(_, item)| item.handle.view_key(cx).as_deref() == Some(key))
            .map(|(_, item)| item.handle.boxed_clone())
    }

    // puts a task terminal in a new pane right of the pane files go to, the active pane
    // when that is the only one that can take it
    pub fn open_beside_files(
        &mut self,
        item: Box<dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let base = self
            .layout
            .target_pane(|i| i.handle.is_terminal(cx))
            .unwrap_or(self.layout.active());
        self.layout.set_active(base);
        self.place_at(
            base,
            item,
            DropZone::Center,
            Some((Axis::Horizontal, Side::After)),
            window,
            cx,
        );
    }

    // the item with this origin id, shown or not
    pub fn item_by_origin(&self, origin: u64, cx: &App) -> Option<Box<dyn ItemHandle>> {
        self.layout
            .items()
            .find(|(_, item)| item.handle.origin_id(cx) == Some(origin))
            .map(|(_, item)| item.handle.boxed_clone())
    }

    // shows and focuses the tab of this item, false when it is not open here
    pub fn focus_item(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let found = self.layout.find(|item| item.handle.item_id() == id);
        self.reveal_found(found, true, true, window, cx)
    }

    // true when a terminal with this origin id is open here
    pub fn has_origin(&self, origin: u64, cx: &App) -> bool {
        self.layout
            .items()
            .any(|(_, item)| item.handle.origin_id(cx) == Some(origin))
    }

    // an item was edited, so a preview tab holding it becomes a normal one
    pub(crate) fn keep_open(&mut self, item: EntityId) {
        let found = self.layout.find(|i| i.handle.item_id() == item);
        if let Some((pane, ix)) = found
            && let Some(state) = self.layout.pane_mut(pane)
        {
            state.keep_open(ix);
        }
    }

    // opens an item like a file: reuse is up to the caller, this picks the pane
    pub fn open_item(
        &mut self,
        item: Box<dyn ItemHandle>,
        how: Open,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.layout.target_pane(|i| i.handle.is_terminal(cx));
        let pane = match (how, target) {
            (Open::Split, target) => {
                let base = target.unwrap_or(self.layout.active());
                self.layout.split(base, Axis::Horizontal, Side::After)
            }
            (_, Some(pane)) => Some(pane),
            (_, None) => {
                let base = self.layout.active();
                self.layout.split(base, Axis::Horizontal, Side::After)
            }
        };
        if let Some(pane) = pane {
            self.place(pane, item, how == Open::Preview, focus, window, cx);
        }
    }

    // puts the item in a pane and makes that pane active
    fn place(
        &mut self,
        pane: PaneId,
        item: Box<dyn ItemHandle>,
        preview: bool,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = self.make_item(item, window, cx);
        let Some(state) = self.layout.pane_mut(pane) else {
            return;
        };
        let (ix, _replaced) = state.open(item, preview);
        self.show_tab(pane, ix, focus, window, cx);
    }

    // a new tab in the active pane
    pub fn add_tab(
        &mut self,
        item: Box<dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.layout.active();
        self.place(pane, item, false, true, window, cx);
    }

    // splits the active pane and shows the item in the new one, which gets focus
    pub fn split_item(
        &mut self,
        item: Box<dyn ItemHandle>,
        axis: Axis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.layout.active();
        self.place_at(
            pane,
            item,
            DropZone::Center,
            Some((axis, Side::After)),
            window,
            cx,
        );
    }

    // drops an item on a pane: the center adds a tab, the edges split the pane
    pub fn place_item(
        &mut self,
        pane: PaneId,
        zone: DropZone,
        item: Box<dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.place_at(pane, item, zone, zone.split(), window, cx);
    }

    fn place_at(
        &mut self,
        pane: PaneId,
        item: Box<dyn ItemHandle>,
        _zone: DropZone,
        split: Option<(Axis, Side)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // an empty pane (the only one) takes the item as it is
        let empty = self.layout.pane(pane).is_some_and(|p| p.items.is_empty());
        let target = match split {
            Some((axis, side)) if !empty => self.layout.split(pane, axis, side),
            _ => Some(pane),
        };
        if let Some(target) = target {
            self.place(target, item, false, true, window, cx);
        }
    }

    fn new_empty(&self, window: &mut Window, cx: &mut Context<Self>) -> Box<dyn ItemHandle> {
        (self.factory)(window, cx)
    }

    // an empty editor in a pane
    pub fn new_file_in(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.new_empty(window, cx);
        self.place(pane, item, false, true, window, cx);
    }

    pub fn set_roots(&mut self, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.roots != roots {
            self.has_root = !roots.is_empty();
            self.roots = roots;
            cx.notify();
        }
    }

    // an empty editor in the pane files would go to
    pub(crate) fn new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.new_empty(window, cx);
        self.open_item(item, Open::Tab, true, window, cx);
    }

    // a second view on the active item when it can be shared, else an empty editor
    fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.active_item().map(|i| i.boxed_clone());
        if current.as_ref().is_some_and(|i| i.is_terminal(cx)) {
            cx.emit(WorkspaceEvent::SplitTerminal(axis));
            return;
        }
        let item = current
            .and_then(|i| i.duplicate(window, cx))
            .unwrap_or_else(|| self.new_empty(window, cx));
        self.split_item(item, axis, window, cx);
    }

    // paths dropped on a pane: the item may take them in the center, else the owner opens them
    fn drop_paths(
        &mut self,
        pane: PaneId,
        zone: DropZone,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hint = None;
        self.focus_pane(pane, window, cx);
        if zone == DropZone::Center
            && let Some(item) = self
                .layout
                .pane(pane)
                .and_then(|p| p.active_item())
                .map(|i| i.handle.boxed_clone())
            && item.drop_paths(&paths, window, cx)
        {
            return;
        }
        cx.emit(WorkspaceEvent::OpenPaths { paths, pane, zone });
    }

    // closing

    fn item_ids(&self) -> Vec<EntityId> {
        self.layout
            .items()
            .map(|(_, i)| i.handle.item_id())
            .collect()
    }

    // dirty items among the ones being closed that no remaining tab shows
    fn unsaved_items(&self, closing: &[EntityId], cx: &App) -> Vec<Box<dyn ItemHandle>> {
        let staying: Vec<EntityId> = self
            .layout
            .items()
            .filter(|(_, i)| !closing.contains(&i.handle.item_id()))
            .filter_map(|(_, i)| i.handle.buffer_id(cx))
            .collect();
        let mut seen: Vec<EntityId> = Vec::new();
        let mut out = Vec::new();
        for (_, item) in self.layout.items() {
            let item = &item.handle;
            if !closing.contains(&item.item_id()) || !item.is_dirty(cx) {
                continue;
            }
            if let Some(buffer) = item.buffer_id(cx) {
                if staying.contains(&buffer) || seen.contains(&buffer) {
                    continue;
                }
                seen.push(buffer);
            }
            out.push(item.boxed_clone());
        }
        out
    }

    // asks to save each item in turn, then runs `then` unless the user cancelled
    fn confirm_then(
        &mut self,
        items: Vec<Box<dyn ItemHandle>>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if items.is_empty() {
            then(self, window, cx);
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            for item in items {
                let Ok(answer) = cx.update(|window, cx| {
                    let message = format!(
                        "Do you want to save the changes you made to {}?",
                        item.title(cx)
                    );
                    window.prompt(
                        PromptLevel::Warning,
                        &message,
                        Some("Your changes will be lost if you don't save them."),
                        &["Save", "Don't Save", "Cancel"],
                        cx,
                    )
                }) else {
                    return;
                };
                match answer.await {
                    Ok(0) => {
                        let Ok(saving) = cx.update(|window, cx| item.save(window, cx)) else {
                            return;
                        };
                        if !saving.await {
                            return;
                        }
                    }
                    Ok(1) => {}
                    _ => return,
                }
            }
            this.update_in(cx, |this, window, cx| then(this, window, cx))
                .ok();
        })
        .detach();
    }

    // titles of the items about to close that still run something
    fn busy_titles(&self, closing: &[EntityId], cx: &App) -> Vec<String> {
        self.layout
            .items()
            .filter(|(_, i)| closing.contains(&i.handle.item_id()))
            .filter_map(|(_, i)| {
                i.handle
                    .busy_reason(cx)
                    .map(|reason| format!("{} ({reason})", i.handle.title(cx)))
            })
            .collect()
    }

    // asks about running processes, then about unsaved items, then runs `then`
    fn guarded(
        &mut self,
        closing: Vec<EntityId>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let items = self.unsaved_items(&closing, cx);
        let busy = self.busy_titles(&closing, cx);
        if busy.is_empty() {
            self.confirm_then(items, window, cx, then);
            return;
        }
        let message = format!("Close {}?", busy.join(", "));
        let answer = window.prompt(
            PromptLevel::Warning,
            &message,
            Some("A process is still running and will be terminated."),
            &["Close", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if !matches!(answer.await, Ok(0)) {
                return;
            }
            this.update_in(cx, |this, window, cx| {
                this.confirm_then(items, window, cx, then)
            })
            .ok();
        })
        .detach();
    }

    // closes a tab after the usual confirms
    pub fn request_close_item(
        &mut self,
        item: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.guarded(vec![item], window, cx, move |this, window, cx| {
            this.close_item(item, window, cx)
        });
    }

    fn request_close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active_item().map(|i| i.item_id()) {
            self.request_close_item(id, window, cx);
        }
    }

    // closes the active tab without asking
    pub fn close_active_forced(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active_item().map(|i| i.item_id()) {
            self.close_item(id, window, cx);
        }
    }

    // saves every tab with unsaved edits
    pub fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for id in self.item_ids() {
            if let Some(item) = self.item_by_id(id, cx)
                && item.is_dirty(cx)
            {
                item.save(window, cx).detach();
            }
        }
    }

    // asks about every unsaved buffer, then quits
    pub fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.guarded(self.item_ids(), window, cx, |_, _, cx| cx.quit());
    }

    // true when the window may close right away, else asks first and closes by itself
    pub fn request_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let all = self.item_ids();
        if self.unsaved_items(&all, cx).is_empty() && self.busy_titles(&all, cx).is_empty() {
            return true;
        }
        self.guarded(all, window, cx, |_, window, _| window.remove_window());
        false
    }

    // drops a tab without asking, an emptied pane goes away unless it is the only one
    pub(crate) fn close_item(
        &mut self,
        item: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((pane, ix)) = self.layout.find(|i| i.handle.item_id() == item) else {
            return;
        };
        let was_active = pane == self.layout.active();
        self.layout.take_item(pane, ix);
        // the pane that held the focus may have a new active tab or be gone
        if was_active || !self.layout.pane_ids().contains(&pane) {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    // an item reported it is finished, like a shell that exited
    pub(crate) fn close_finished(
        &mut self,
        item: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_item(item, window, cx);
    }

    // focus and tabs

    fn focus_pane(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if self.layout.active() != id && self.layout.pane(id).is_some() {
            self.layout.set_active(id);
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    fn focus_direction(&mut self, dir: Direction, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.layout.neighbor(dir) {
            self.focus_pane(pane, window, cx);
        }
    }

    // position of the active item in the strip
    fn strip_position(&self, slots: &[StripSlot]) -> Option<usize> {
        let pane = self.layout.active();
        let active = self.layout.pane(pane)?.active;
        slots.iter().position(|s| s.pane == pane && s.ix == active)
    }

    // steps through the tiles in strip order
    fn cycle_tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let slots = self.strip_slots();
        let current = self.strip_position(&slots);
        if let Some(slot) = tiles::cycle(slots.len(), current, delta).map(|n| slots[n]) {
            self.activate_tab(slot.pane, slot.ix, window, cx);
        }
    }

    // the tile with this 0 based atomic number
    fn select_tab(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(slot) = self.strip_slots().get(n).copied() {
            self.activate_tab(slot.pane, slot.ix, window, cx);
        }
    }

    // order of the strip: bonded group, then reserve
    pub(crate) fn strip_slots(&self) -> Vec<StripSlot> {
        let panes: Vec<PaneSlot> = self
            .layout
            .pane_ids()
            .into_iter()
            .filter_map(|id| {
                let state = self.layout.pane(id)?;
                Some(PaneSlot {
                    pane: id,
                    active: state.active,
                    orders: state.items.iter().map(|i| i.order).collect(),
                })
            })
            .collect();
        tiles::strip_order(&panes)
    }

    // how many panes show something
    pub fn bonded_count(&self) -> usize {
        tiles::bonded_count(&self.strip_slots())
    }

    // the tiles of the strip in order, symbols resolved among them
    pub fn strip(&self, cx: &App) -> Vec<StripTile> {
        let slots = self.strip_slots();
        let active_pane = self.layout.active();
        let mut tiles: Vec<StripTile> = slots
            .iter()
            .enumerate()
            .filter_map(|(n, slot)| {
                let state = self.layout.pane(slot.pane)?;
                let handle = &state.items.get(slot.ix)?.handle;
                let terminal = handle.is_terminal(cx);
                let view_key = handle.view_key(cx);
                let path = handle.path(cx);
                let kind = tiles::tile_kind(terminal, view_key.as_deref(), path.as_deref());
                let pty = handle.pty_info(cx);
                let name = match &pty {
                    Some(info) if view_key.is_none() => info.shell.clone(),
                    _ => handle.title(cx).to_string(),
                };
                let command = pty.and_then(|info| info.command);
                let status = handle.status(cx);
                Some(StripTile {
                    item: handle.item_id(),
                    pane: slot.pane,
                    ix: slot.ix,
                    state: match (slot.bonded, slot.pane == active_pane) {
                        (true, true) => TileState::Active,
                        (true, false) => TileState::Bonded,
                        _ => TileState::Reserve,
                    },
                    number: n + 1,
                    kind: kind.label,
                    accent: kind.accent,
                    symbol: String::new(),
                    name,
                    dirty: handle.is_dirty(cx),
                    running: terminal
                        && (status == Some(crate::ItemStatus::Running)
                            || command.is_some()
                            || handle.busy_reason(cx).is_some()),
                    command,
                    preview: state.preview == Some(slot.ix),
                    disk: handle.disk_state(cx),
                    status,
                    tint: path.and_then(|p| crate::path_tint(&p, cx)),
                    location: handle
                        .path(cx)
                        .or_else(|| handle.working_dir(cx))
                        .unwrap_or_default(),
                })
            })
            .collect();
        let names: Vec<&str> = tiles.iter().map(|t| t.name.as_str()).collect();
        let symbols = tiles::assign_symbols(&names);
        for (tile, symbol) in tiles.iter_mut().zip(symbols) {
            tile.symbol = symbol;
            if let Some(command) = tile.command.clone() {
                tile.name = command;
            }
        }
        tiles
    }

    // a click on a tile: a reserve tile shows in its own pane, cmd moves it into the focused one
    pub(crate) fn click_tile(
        &mut self,
        tile: &StripTile,
        into_focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if tile.state == TileState::Reserve && into_focused {
            let dest = self.layout.active();
            let end = self.layout.pane(dest).map_or(0, |p| p.items.len());
            if dest != tile.pane {
                self.move_tab(tile.item, window, cx, |layout, from, ix| {
                    layout.move_to_tab(from, ix, dest, end)
                });
                return;
            }
        }
        self.activate_tab(tile.pane, tile.ix, window, cx);
    }

    // opens an item as a reserve tile of the focused pane without showing it
    pub fn add_reserve(
        &mut self,
        item: Box<dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = self.make_item(item, window, cx);
        let pane = self.layout.active();
        let empty = self.layout.pane(pane).is_none_or(|p| p.items.is_empty());
        let Some(state) = self.layout.pane_mut(pane) else {
            return;
        };
        if empty {
            let at = state.items.len();
            state.insert(at, item);
            self.focus_active(window, cx);
        } else {
            state.items.push(item);
        }
        cx.notify();
    }

    // closes every other tile
    pub fn request_close_others(
        &mut self,
        keep: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<EntityId> = self.item_ids().into_iter().filter(|i| *i != keep).collect();
        self.close_many(ids, window, cx);
    }

    // closes the tiles after this one in strip order
    pub fn request_close_after(
        &mut self,
        item: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let order: Vec<EntityId> = self.strip(cx).into_iter().map(|t| t.item).collect();
        let Some(at) = order.iter().position(|i| *i == item) else {
            return;
        };
        self.close_many(order[at + 1..].to_vec(), window, cx);
    }

    fn close_many(&mut self, ids: Vec<EntityId>, window: &mut Window, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let closing = ids.clone();
        self.guarded(closing, window, cx, move |this, window, cx| {
            for id in ids {
                this.close_item(id, window, cx);
            }
        });
    }

    // a second view of an item in a split to its right
    pub fn split_item_of(&mut self, item: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some((pane, ix)) = self.layout.find(|i| i.handle.item_id() == item) else {
            return;
        };
        self.show_tab(pane, ix, true, window, cx);
        self.split(Axis::Horizontal, window, cx);
    }

    // drag and drop of tiles

    fn set_hint(&mut self, hint: Option<Hint>, cx: &mut Context<Self>) {
        if self.hint != hint {
            self.hint = hint;
            cx.notify();
        }
    }

    // a tab drag moved over the body of a pane
    pub(crate) fn body_drag(
        &mut self,
        pane: PaneId,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if bounds.contains(&position) {
            let rel = position - bounds.origin;
            let zone = DropZone::at(rel.x / bounds.size.width, rel.y / bounds.size.height);
            self.set_hint(Some(Hint::Zone { pane, zone }), cx);
        } else if matches!(self.hint, Some(Hint::Zone { pane: p, .. }) if p == pane) {
            self.set_hint(None, cx);
        }
    }

    // a tile drag moved over a reserve tile (or the free part of the strip, `owner` of max)
    pub(crate) fn reserve_drag(
        &mut self,
        ix: usize,
        owner: u64,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if bounds.contains(&position) {
            let after = position.x > bounds.origin.x + bounds.size.width / 2. && owner != u64::MAX;
            let ix = if after { ix + 1 } else { ix };
            self.set_hint(Some(Hint::Insert { ix, owner }), cx);
        } else if matches!(self.hint, Some(Hint::Insert { owner: o, .. }) if o == owner) {
            self.set_hint(None, cx);
        }
    }

    // a tile dropped on the strip: inside the reserve it moves to the position the hint shows
    pub(crate) fn drop_tab_on_strip(&mut self, dragged: &DraggedTab, cx: &mut Context<Self>) {
        let slots = self.strip_slots();
        let reserve: Vec<(EntityId, f64)> = slots
            .iter()
            .filter(|s| !s.bonded)
            .filter_map(|s| {
                let item = self.layout.pane(s.pane)?.items.get(s.ix)?;
                Some((item.handle.item_id(), item.order))
            })
            .collect();
        let at = match self.hint {
            Some(Hint::Insert { ix, .. }) => ix,
            _ => reserve.len(),
        };
        self.hint = None;
        let key = tiles::reorder_key(&reserve, dragged.item, at);
        let found = self.layout.find(|i| i.handle.item_id() == dragged.item);
        if let Some((pane, ix)) = found
            && let Some(item) = self
                .layout
                .pane_mut(pane)
                .and_then(|state| state.items.get_mut(ix))
        {
            item.order = key;
        }
        cx.notify();
    }

    // a tab dropped on a pane body: the zone under the pointer decides
    pub(crate) fn drop_tab_on_body(
        &mut self,
        pane: PaneId,
        dragged: &DraggedTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zone = match self.hint {
            Some(Hint::Zone { pane: p, zone }) if p == pane => zone,
            _ => DropZone::Center,
        };
        self.hint = None;
        self.move_tab(dragged.item, window, cx, |layout, from, ix| {
            layout.move_to_zone(from, ix, pane, zone)
        });
    }

    // test helpers that run a tab drop without the pointer
    #[cfg(test)]
    pub(crate) fn move_tab_to_zone(
        &mut self,
        item: EntityId,
        pane: PaneId,
        zone: DropZone,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hint = Some(Hint::Zone { pane, zone });
        self.drop_tab_on_body(pane, &DraggedTab { item }, window, cx);
    }

    #[cfg(test)]
    pub(crate) fn move_tab_to_reserve(
        &mut self,
        item: EntityId,
        at: usize,
        cx: &mut Context<Self>,
    ) {
        self.hint = Some(Hint::Insert { ix: at, owner: 0 });
        self.drop_tab_on_strip(&DraggedTab { item }, cx);
    }

    fn move_tab(
        &mut self,
        item: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Layout<PaneItem>, PaneId, usize) -> bool,
    ) {
        let Some((from, ix)) = self.layout.find(|i| i.handle.item_id() == item) else {
            return;
        };
        // a dragged preview tab is kept
        if let Some(state) = self.layout.pane_mut(from) {
            state.keep_open(ix);
        }
        if apply(&mut self.layout, from, ix) {
            let active = self.layout.active();
            let ix = self.layout.pane(active).map_or(0, |p| p.active);
            self.show_tab(active, ix, true, window, cx);
        }
        cx.notify();
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((path, axis)) = self.drag.clone() else {
            return;
        };
        let Some(bounds) = self.split_bounds.borrow().get(&path).copied() else {
            return;
        };
        let ratio = match axis {
            Axis::Horizontal => (event.position.x - bounds.origin.x) / bounds.size.width,
            Axis::Vertical => (event.position.y - bounds.origin.y) / bounds.size.height,
        };
        self.layout.tree.set_ratio(&path, ratio);
        cx.notify();
    }

    // rendering

    fn empty_state(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hint = |keys: &'static str, what: &'static str, enabled: bool| {
            div()
                .flex()
                .gap_3()
                .when(!enabled, |d| d.opacity(0.4))
                .child(
                    div()
                        .w(px(90.))
                        .text_right()
                        .text_color(theme.fg)
                        .child(keys),
                )
                .child(what)
        };
        div()
            .id("empty-pane")
            .track_focus(&self.empty_focus)
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .text_sm()
            .text_color(theme.muted_fg)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, _| window.focus(&this.empty_focus)),
            )
            .child(hint("cmd+t", "new file", true))
            .child(hint("cmd+n", "new window", true))
            .child(hint("cmd+shift+o", "open folder", true))
            .child(hint("cmd+p", "open file", self.has_root))
            .child(hint("cmd+shift+p", "command palette", true))
            .child(hint("ctrl+`", "terminal", true))
            .into_any_element()
    }

    // the translucent preview of where a drop would land
    fn drop_overlay(&self, id: PaneId, theme: &Theme, cx: &App) -> Option<AnyElement> {
        let Some(Hint::Zone { pane, zone }) = self.hint else {
            return None;
        };
        if pane != id || !cx.has_active_drag() {
            return None;
        }
        let base = div()
            .absolute()
            .bg(theme.focus.opacity(0.18))
            .border_2()
            .border_color(theme.focus.opacity(0.7))
            .rounded(px(4.));
        let shape = match zone {
            DropZone::Center => base.inset_0(),
            DropZone::Left => base.top_0().bottom_0().left_0().w(relative(0.5)),
            DropZone::Right => base.top_0().bottom_0().right_0().w(relative(0.5)),
            DropZone::Top => base.left_0().right_0().top_0().h(relative(0.5)),
            DropZone::Bottom => base.left_0().right_0().bottom_0().h(relative(0.5)),
        };
        Some(shape.into_any_element())
    }

    fn render_pane(
        &self,
        id: PaneId,
        tiles: &[StripTile],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = match self.layout.pane(id).and_then(|p| p.active_item()) {
            Some(item) => item.handle.to_any().into_any_element(),
            None => self.empty_state(theme, cx),
        };
        let body = div()
            .id(("pane-body", id.0))
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .on_drag_move::<DraggedTab>(cx.listener(
                move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                    this.body_drag(id, event.bounds, event.event.position, cx)
                },
            ))
            .on_drag_move::<DraggedPaths>(cx.listener(
                move |this, event: &DragMoveEvent<DraggedPaths>, _, cx| {
                    this.body_drag(id, event.bounds, event.event.position, cx)
                },
            ))
            .on_drag_move::<ExternalPaths>(cx.listener(
                move |this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    this.body_drag(id, event.bounds, event.event.position, cx)
                },
            ))
            .on_drop(cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                this.drop_tab_on_body(id, dragged, window, cx)
            }))
            .on_drop(
                cx.listener(move |this, dragged: &DraggedPaths, window, cx| {
                    let zone = this.zone_for(id);
                    this.drop_paths(id, zone, dragged.paths.clone(), window, cx)
                }),
            )
            .on_drop(
                cx.listener(move |this, dropped: &ExternalPaths, window, cx| {
                    let zone = this.zone_for(id);
                    this.drop_paths(id, zone, dropped.paths().to_vec(), window, cx)
                }),
            )
            .child(content)
            .children(self.drop_overlay(id, theme, cx));
        let active = self.layout.pane(id).and_then(|p| p.active_item());
        let active_ix = self.layout.pane(id).map(|p| p.active);
        let tile = tiles
            .iter()
            .find(|t| t.pane == id && Some(t.ix) == active_ix);
        let header = crate::header::pane_header(
            active.map(|i| i.handle.as_ref()),
            tile,
            &self.roots,
            theme,
            cx,
        );
        // a card: rounded, the focused pane gets a mauve border
        let border = if id == self.active_pane() {
            theme.focus
        } else {
            theme.surface0
        };
        div()
            .id(("pane", id.0))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(metrics::PANE_RADIUS))
            .border_1()
            .border_color(border)
            .bg(theme.mantle)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| this.focus_pane(id, window, cx)),
            )
            .child(header)
            .child(body)
            .into_any_element()
    }

    // the zone the last hint showed for this pane
    fn zone_for(&self, pane: PaneId) -> DropZone {
        match self.hint {
            Some(Hint::Zone { pane: p, zone }) if p == pane => zone,
            _ => DropZone::Center,
        }
    }

    fn render_node(
        &self,
        node: &SplitTree,
        path: SplitPath,
        tiles: &[StripTile],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            SplitTree::Leaf(id) => self.render_pane(*id, tiles, theme, cx),
            SplitTree::Split { axis, ratio, a, b } => {
                let axis = *axis;
                let mut path_a = path.clone();
                path_a.push(false);
                let mut path_b = path.clone();
                path_b.push(true);
                let first = self.render_node(a, path_a, tiles, theme, cx);
                let second = self.render_node(b, path_b, tiles, theme, cx);

                let bounds = self.split_bounds.clone();
                let bounds_path = path.clone();
                let divider_id = (
                    "divider",
                    path.iter().fold(1usize, |n, b| n * 2 + usize::from(*b)),
                );
                let horizontal = axis == Axis::Horizontal;
                let divider = div()
                    .id(divider_id)
                    .flex_none()
                    .flex()
                    .justify_center()
                    .when(horizontal, |d| {
                        d.w(px(metrics::PANES_GAP)).h_full().cursor_col_resize()
                    })
                    .when(!horizontal, |d| {
                        d.h(px(metrics::PANES_GAP))
                            .w_full()
                            .flex_col()
                            .cursor_row_resize()
                    })
                    .group("divider")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, _| this.drag = Some((path.clone(), axis))),
                    )
                    .child(
                        div()
                            .when(horizontal, |d| d.w(px(2.)).h_full())
                            .when(!horizontal, |d| d.h(px(2.)).w_full())
                            .rounded(px(1.))
                            .group_hover("divider", |s| s.bg(theme.focus)),
                    );

                div()
                    .relative()
                    .size_full()
                    .flex()
                    .when(!horizontal, |d| d.flex_col())
                    .child(
                        canvas(
                            move |b, _, _| {
                                bounds.borrow_mut().insert(bounds_path, b);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        div()
                            .flex_none()
                            .when(horizontal, |d| d.w(relative(*ratio)).h_full())
                            .when(!horizontal, |d| d.h(relative(*ratio)).w_full())
                            .child(first),
                    )
                    .child(divider)
                    .child(div().flex_1().overflow_hidden().child(second))
                    .into_any_element()
            }
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let tree = self.layout.tree.clone();
        let tiles = self.strip(cx);
        let body = self.render_node(&tree, Vec::new(), &tiles, &theme, cx);

        div()
            .key_context("Workspace")
            .size_full()
            .bg(theme.crust)
            .on_action(cx.listener(|this, _: &NewFile, window, cx| this.new_file(window, cx)))
            .on_action(
                cx.listener(|this, _: &CloseTab, window, cx| this.request_close_active(window, cx)),
            )
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle_tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| this.cycle_tab(-1, window, cx)))
            .on_action(cx.listener(|this, action: &ActivateTab, window, cx| {
                this.select_tab(action.0, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
                this.split(Axis::Horizontal, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &SplitDown, window, cx| {
                    this.split(Axis::Vertical, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &FocusPaneLeft, window, cx| {
                this.focus_direction(Direction::Left, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneRight, window, cx| {
                this.focus_direction(Direction::Right, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneUp, window, cx| {
                this.focus_direction(Direction::Up, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneDown, window, cx| {
                this.focus_direction(Direction::Down, window, cx)
            }))
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| this.drag_to(event, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.drag = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.drag = None),
            )
            .child(body)
    }
}
