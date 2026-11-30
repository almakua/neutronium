use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gpui::{
    AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Render,
    SharedString, Styled, TestAppContext, VisualTestContext, Window, div, point, px,
};
use theme::Theme;

use crate::{
    Axis, DropZone, Item, ItemFactory, ItemHandle, Open, PaneId, SplitDown, SplitRight, TileStrip,
    Workspace, WorkspaceEvent,
};

struct TestItem {
    name: String,
    terminal: bool,
    dirty: bool,
    focus: FocusHandle,
}

impl TestItem {
    fn new(name: &str, terminal: bool, cx: &mut Context<Self>) -> Self {
        Self {
            name: name.to_string(),
            terminal,
            dirty: false,
            focus: cx.focus_handle(),
        }
    }
}

impl Item for TestItem {
    fn title(&self, _: &gpui::App) -> SharedString {
        self.name.clone().into()
    }

    fn is_dirty(&self, _: &gpui::App) -> bool {
        self.dirty
    }

    fn path(&self, _: &gpui::App) -> Option<PathBuf> {
        (!self.terminal).then(|| PathBuf::from(format!("/t/{}", self.name)))
    }

    fn is_terminal(&self) -> bool {
        self.terminal
    }

    fn saved(&self, _: &gpui::App) -> Option<crate::SavedItem> {
        if self.name == "volatile" {
            return None;
        }
        Some(if self.terminal {
            crate::SavedItem::Terminal {
                cwd: PathBuf::from("/t"),
            }
        } else {
            crate::SavedItem::Editor {
                path: PathBuf::from(format!("/t/{}", self.name)),
                line: 1,
                col: 1,
                top: 0,
            }
        })
    }
}

impl Focusable for TestItem {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TestItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus)
            .size_full()
            .child(self.name.clone())
    }
}

type Cx = VisualTestContext;

// the strip above the panes, like the root view lays them out
struct Host {
    strip: Entity<TileStrip>,
    ws: Entity<Workspace>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.strip.clone())
            .child(div().flex_1().min_h_0().p(px(8.)).child(self.ws.clone()))
    }
}

fn setup(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut Cx) {
    cx.update(|cx| cx.set_global(Theme::dark()));
    let factory: ItemFactory =
        Rc::new(|_, cx| Box::new(cx.new(|cx| TestItem::new("untitled", false, cx))));
    let (host, cx) = cx.add_window_view(|window, cx| {
        let ws = cx.new(|cx| Workspace::new(factory, window, cx));
        let strip = cx.new(|cx| TileStrip::new(ws.clone(), cx));
        Host { strip, ws }
    });
    let ws = host.read_with(cx, |host, _| host.ws.clone());
    (ws, cx)
}

fn item(name: &str, terminal: bool, cx: &mut Cx) -> Box<dyn ItemHandle> {
    let name = name.to_string();
    Box::new(cx.new(|cx| TestItem::new(&name, terminal, cx)))
}

fn open(ws: &Entity<Workspace>, name: &str, how: Open, cx: &mut Cx) {
    let it = item(name, false, cx);
    ws.update_in(cx, |ws, window, cx| ws.open_item(it, how, true, window, cx));
}

fn terminal(ws: &Entity<Workspace>, cx: &mut Cx) {
    let it = item("term", true, cx);
    ws.update_in(cx, |ws, window, cx| {
        ws.split_item(it, Axis::Horizontal, window, cx)
    });
}

fn titles(ws: &Entity<Workspace>, pane: PaneId, cx: &mut Cx) -> Vec<String> {
    ws.read_with(cx, |ws, cx| ws.pane_titles(pane, cx))
}

fn panes(ws: &Entity<Workspace>, cx: &mut Cx) -> Vec<PaneId> {
    ws.read_with(cx, |ws, _| ws.pane_ids())
}

#[gpui::test]
fn starts_with_one_empty_pane_and_cmd_n_opens_an_editor(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    assert_eq!(panes(&ws, cx).len(), 1);
    assert!(ws.read_with(cx, |ws, _| ws.active_item().is_none()));
    ws.update_in(cx, |ws, window, cx| {
        window.dispatch_action(Box::new(crate::NewFile), cx);
        let _ = ws;
    });
    cx.run_until_parked();
    let p = panes(&ws, cx)[0];
    assert_eq!(titles(&ws, p, cx), ["untitled"]);
}

#[gpui::test]
fn the_user_scenario(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    let events = Rc::new(RefCell::new(Vec::new()));
    let log = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&ws, move |_, event: &WorkspaceEvent, _| {
            if let WorkspaceEvent::SplitTerminal(axis) = event {
                log.borrow_mut().push(*axis);
            }
        })
        .detach();
    });

    open(&ws, "a.rs", Open::Tab, cx);
    // ctrl+` splits the editor pane: editor left, terminal right
    terminal(&ws, cx);
    let ids = panes(&ws, cx);
    assert_eq!(ids.len(), 2);
    assert_eq!(titles(&ws, ids[0], cx), ["a.rs"]);
    assert_eq!(titles(&ws, ids[1], cx), ["term"]);
    assert_eq!(ws.read_with(cx, |ws, _| ws.active_pane()), ids[1]);

    // files from the explorer or `neu` land on the editor pane while the terminal is active
    open(&ws, "b.rs", Open::Tab, cx);
    assert_eq!(titles(&ws, ids[0], cx), ["a.rs", "b.rs"]);
    assert_eq!(titles(&ws, ids[1], cx), ["term"]);
    assert_eq!(ws.read_with(cx, |ws, _| ws.active_pane()), ids[0]);

    // splitting with the editor focused duplicates it, with the terminal focused asks for a terminal
    ws.update_in(cx, |ws, window, cx| ws.focus_origin(0, window, cx));
    ws.update_in(cx, |_, window, cx| {
        window.dispatch_action(Box::new(SplitDown), cx)
    });
    cx.run_until_parked();
    assert!(events.borrow().is_empty());
    assert_eq!(panes(&ws, cx).len(), 3);

    // the terminal pane is active only when focused
    let term_pane = ids[1];
    ws.update_in(cx, |ws, window, cx| {
        ws.activate_tab(term_pane, 0, window, cx)
    });
    ws.update_in(cx, |_, window, cx| {
        window.dispatch_action(Box::new(SplitRight), cx)
    });
    cx.run_until_parked();
    assert_eq!(*events.borrow(), [Axis::Horizontal]);
}

#[gpui::test]
fn only_terminals_open_a_split_for_files(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    terminal(&ws, cx);
    // the sole pane holds a terminal and is the only choice besides splitting
    open(&ws, "a.rs", Open::Tab, cx);
    let ids = panes(&ws, cx);
    assert_eq!(ids.len(), 2);
    assert_eq!(titles(&ws, ids[0], cx), ["term"]);
    assert_eq!(titles(&ws, ids[1], cx), ["a.rs"]);
}

#[gpui::test]
fn cmd_t_follows_the_target_pane_rule(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    open(&ws, "a.rs", Open::Tab, cx);
    terminal(&ws, cx);
    let ids = panes(&ws, cx);
    // the terminal pane is active, the new file goes to the editor pane
    ws.update_in(cx, |_, window, cx| {
        window.dispatch_action(Box::new(crate::NewFile), cx)
    });
    cx.run_until_parked();
    assert_eq!(panes(&ws, cx).len(), 2);
    assert_eq!(titles(&ws, ids[0], cx), ["a.rs", "untitled"]);
    assert_eq!(titles(&ws, ids[1], cx), ["term"]);
}

#[gpui::test]
fn preview_is_replaced_and_kept_on_edit(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    open(&ws, "keep.rs", Open::Tab, cx);
    open(&ws, "one.rs", Open::Preview, cx);
    open(&ws, "two.rs", Open::Preview, cx);
    let p = panes(&ws, cx)[0];
    assert_eq!(titles(&ws, p, cx), ["keep.rs", "two.rs"]);
    assert_eq!(ws.read_with(cx, |ws, _| ws.preview_ix(p)), Some(1));

    // double click on the tab keeps it, the next preview opens a new tab
    ws.update_in(cx, |ws, window, cx| {
        assert!(ws.focus_path(&PathBuf::from("/t/two.rs"), true, true, window, cx))
    });
    assert_eq!(ws.read_with(cx, |ws, _| ws.preview_ix(p)), None);
    open(&ws, "three.rs", Open::Preview, cx);
    assert_eq!(titles(&ws, p, cx), ["keep.rs", "two.rs", "three.rs"]);

    // editing a preview promotes it
    let edited = ws.read_with(cx, |ws, _| ws.pane_item(p, 2).unwrap().boxed_clone());
    assert_eq!(ws.read_with(cx, |ws, _| ws.preview_ix(p)), Some(2));
    ws.update(cx, |ws, _| ws.keep_open(edited.item_id()));
    assert_eq!(ws.read_with(cx, |ws, _| ws.preview_ix(p)), None);
}

#[gpui::test]
fn closing_the_last_tab_removes_the_pane(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    open(&ws, "a.rs", Open::Tab, cx);
    terminal(&ws, cx);
    let ids = panes(&ws, cx);
    // cmd+w on the terminal tab
    ws.update_in(cx, |_, window, cx| {
        window.dispatch_action(Box::new(crate::CloseTab), cx)
    });
    cx.run_until_parked();
    assert_eq!(panes(&ws, cx), vec![ids[0]]);
    assert_eq!(ws.read_with(cx, |ws, _| ws.active_pane()), ids[0]);
    // the only pane stays when emptied
    ws.update_in(cx, |_, window, cx| {
        window.dispatch_action(Box::new(crate::CloseTab), cx)
    });
    cx.run_until_parked();
    assert_eq!(panes(&ws, cx), vec![ids[0]]);
    assert!(titles(&ws, ids[0], cx).is_empty());
    // and a new file still works from the empty state
    ws.update_in(cx, |_, window, cx| {
        window.dispatch_action(Box::new(crate::NewFile), cx)
    });
    cx.run_until_parked();
    assert_eq!(titles(&ws, ids[0], cx), ["untitled"]);
}

#[gpui::test]
fn tab_moves_between_panes_and_splits(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    open(&ws, "a.rs", Open::Tab, cx);
    open(&ws, "b.rs", Open::Tab, cx);
    open(&ws, "c.rs", Open::Tab, cx);
    let p = panes(&ws, cx)[0];
    let moved = ws.read_with(cx, |ws, _| ws.pane_item(p, 2).unwrap().item_id());
    // dropping on the right edge of its own pane splits it
    ws.update_in(cx, |ws, window, cx| {
        ws.move_tab_to_zone(moved, p, DropZone::Right, window, cx)
    });
    let ids = panes(&ws, cx);
    assert_eq!(ids.len(), 2);
    assert_eq!(titles(&ws, ids[0], cx), ["a.rs", "b.rs"]);
    assert_eq!(titles(&ws, ids[1], cx), ["c.rs"]);
    // dropping the lone tab back on the center of the first pane removes its pane
    ws.update_in(cx, |ws, window, cx| {
        ws.move_tab_to_zone(moved, ids[0], DropZone::Center, window, cx)
    });
    assert_eq!(panes(&ws, cx), vec![ids[0]]);
    assert_eq!(titles(&ws, ids[0], cx), ["a.rs", "b.rs", "c.rs"]);
}

#[gpui::test]
fn focus_moves_by_geometry(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    open(&ws, "a.rs", Open::Tab, cx);
    terminal(&ws, cx);
    let ids = panes(&ws, cx);
    ws.update_in(cx, |_, window, cx| {
        window.dispatch_action(Box::new(crate::FocusPaneLeft), cx)
    });
    cx.run_until_parked();
    assert_eq!(ws.read_with(cx, |ws, _| ws.active_pane()), ids[0]);
    ws.update_in(cx, |_, window, cx| {
        window.dispatch_action(Box::new(crate::FocusPaneRight), cx)
    });
    cx.run_until_parked();
    assert_eq!(ws.read_with(cx, |ws, _| ws.active_pane()), ids[1]);
}

#[gpui::test]
fn tab_shortcuts_follow_the_strip_order(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    open(&ws, "a.rs", Open::Tab, cx);
    open(&ws, "b.rs", Open::Tab, cx);
    open(&ws, "c.rs", Open::Tab, cx);
    let p = panes(&ws, cx)[0];
    let active =
        |ws: &Entity<Workspace>, cx: &mut Cx| ws.read_with(cx, |ws, _| ws.pane_active_ix(p));
    // strip: c (bonded), a, b (reserve by open order)
    assert_eq!(active(&ws, cx), Some(2));
    ws.update_in(cx, |_, window, cx| {
        window.dispatch_action(Box::new(crate::NextTab), cx)
    });
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), Some(0));
    ws.update_in(cx, |_, window, cx| {
        window.dispatch_action(Box::new(crate::PrevTab), cx)
    });
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), Some(2));
    // cmd+3 is the third tile, which is b
    ws.update_in(cx, |_, window, cx| {
        window.dispatch_action(Box::new(crate::ActivateTab(2)), cx)
    });
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), Some(1));
}

#[gpui::test]
fn the_strip_lists_bonded_tiles_then_the_reserve_with_symbols(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    open(&ws, "osc.rs", Open::Tab, cx);
    open(&ws, "ROADMAP.md", Open::Tab, cx);
    terminal(&ws, cx);
    let tiles = ws.read_with(cx, |ws, cx| ws.strip(cx));
    let summary: Vec<_> = tiles
        .iter()
        .map(|t| {
            (
                t.number,
                t.name.as_str(),
                t.kind.as_str(),
                t.symbol.as_str(),
            )
        })
        .collect();
    // the terminal and the markdown file are shown, osc.rs is in reserve
    assert_eq!(
        summary,
        [
            (1, "ROADMAP.md", "md", "Rd"),
            (2, "term", "term", "Tr"),
            (3, "osc.rs", "rust", "Os"),
        ]
    );
    assert_eq!(ws.read_with(cx, |ws, _| ws.bonded_count()), 2);
}

#[gpui::test]
fn clicking_a_reserve_tile_shows_it_and_cmd_click_moves_it(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    open(&ws, "a.rs", Open::Tab, cx);
    open(&ws, "b.rs", Open::Tab, cx);
    terminal(&ws, cx);
    let ids = panes(&ws, cx);
    let reserve = ws.read_with(cx, |ws, cx| ws.strip(cx).pop().unwrap());
    assert_eq!(reserve.name, "a.rs");
    // plain click: shown in its own pane, which takes the focus
    ws.update_in(cx, |ws, window, cx| {
        ws.click_tile(&reserve, false, window, cx)
    });
    assert_eq!(ws.read_with(cx, |ws, _| ws.active_pane()), ids[0]);
    assert_eq!(ws.read_with(cx, |ws, _| ws.pane_active_ix(ids[0])), Some(0));
    // cmd+click on the new reserve tile (b.rs) moves it into the focused pane
    let reserve = ws.read_with(cx, |ws, cx| ws.strip(cx).pop().unwrap());
    assert_eq!(reserve.name, "b.rs");
    ws.update_in(cx, |ws, window, cx| {
        ws.click_tile(&reserve, true, window, cx)
    });
    assert_eq!(titles(&ws, ids[0], cx).len(), 2);
}

#[gpui::test]
fn dropping_inside_the_reserve_reorders_it(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    for name in ["a.rs", "b.rs", "c.rs", "d.rs"] {
        open(&ws, name, Open::Tab, cx);
    }
    let names = |ws: &Entity<Workspace>, cx: &mut Cx| {
        ws.read_with(cx, |ws, cx| {
            ws.strip(cx).into_iter().map(|t| t.name).collect::<Vec<_>>()
        })
    };
    assert_eq!(names(&ws, cx), ["d.rs", "a.rs", "b.rs", "c.rs"]);
    let last = ws.read_with(cx, |ws, cx| ws.strip(cx).pop().unwrap().item);
    ws.update(cx, |ws, cx| ws.move_tab_to_reserve(last, 0, cx));
    assert_eq!(names(&ws, cx), ["d.rs", "c.rs", "a.rs", "b.rs"]);
}

#[gpui::test]
fn double_click_on_the_free_strip_opens_an_empty_editor(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    open(&ws, "a.rs", Open::Tab, cx);
    cx.run_until_parked();
    // the middle of the 76px strip, right of the tiles and left of the counter
    let position = point(px(600.), px(38.));
    for count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: count,
        });
    }
    cx.run_until_parked();
    let p = panes(&ws, cx)[0];
    assert_eq!(titles(&ws, p, cx), ["a.rs", "untitled"]);
}

#[gpui::test]
fn dragging_a_tab_onto_another_pane_edge_splits(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    open(&ws, "a.rs", Open::Tab, cx);
    open(&ws, "b.rs", Open::Tab, cx);
    cx.run_until_parked();
    // grab the reserve tile of a.rs and drop it near the bottom edge of the body
    let size = cx.update(|window, _| window.viewport_size());
    let (mid, bottom) = (f32::from(size.width) / 2., f32::from(size.height) - 10.);
    let down = point(px(124.), px(29.));
    cx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: down,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    for (x, y) in [(190., 60.), (mid, 300.), (mid, bottom - 40.), (mid, bottom)] {
        cx.simulate_event(MouseMoveEvent {
            position: point(px(x), px(y)),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        });
        cx.run_until_parked();
    }
    cx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: point(px(mid), px(bottom)),
        modifiers: Modifiers::default(),
        click_count: 1,
    });
    cx.run_until_parked();
    let ids = panes(&ws, cx);
    assert_eq!(
        ids.len(),
        2,
        "tab dropped on the bottom edge splits the pane"
    );
    assert_eq!(titles(&ws, ids[0], cx), ["b.rs"]);
    assert_eq!(titles(&ws, ids[1], cx), ["a.rs"]);
}

// a second workspace in the same window
fn another(cx: &mut Cx) -> Entity<Workspace> {
    let factory: ItemFactory =
        Rc::new(|_, cx| Box::new(cx.new(|cx| TestItem::new("untitled", false, cx))));
    cx.update(|window, cx| cx.new(|cx| Workspace::new(factory, window, cx)))
}

// the tabs of a saved pane as test items named after their path
fn rebuild(
    saved: &crate::SavedLayout,
    skip: &str,
    cx: &mut Cx,
) -> Vec<Vec<Option<Box<dyn ItemHandle>>>> {
    saved
        .items()
        .map(|items| {
            items
                .iter()
                .map(|saved| match saved {
                    crate::SavedItem::Editor { path, .. } => {
                        let name = path.file_name().unwrap().to_string_lossy().into_owned();
                        (name != skip).then(|| item(&name, false, cx))
                    }
                    _ => Some(item("term", true, cx)),
                })
                .collect()
        })
        .collect()
}

#[gpui::test]
fn a_snapshot_restores_panes_ratios_tabs_and_the_active_one(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    open(&ws, "a.rs", Open::Tab, cx);
    open(&ws, "b.rs", Open::Preview, cx);
    open(&ws, "volatile", Open::Tab, cx);
    terminal(&ws, cx);
    let c = item("c.rs", false, cx);
    ws.update_in(cx, |ws, window, cx| {
        ws.split_item(c, Axis::Vertical, window, cx)
    });
    // select the first tab of the first pane again
    let ids = panes(&ws, cx);
    ws.update_in(cx, |ws, window, cx| ws.activate_tab(ids[0], 0, window, cx));
    ws.update_in(cx, |ws, _, _| ws.layout.tree.set_ratio(&[], 0.3));

    let saved = ws.read_with(cx, |ws, cx| ws.snapshot(cx));
    // the volatile tab is not part of it, the preview flag is
    assert_eq!(saved.panes[0].items.len(), 2);
    assert_eq!(saved.panes[0].preview, Some(1));
    assert_eq!(saved.active, 0);
    let text = serde_json::to_string(&saved).unwrap();
    let saved: crate::SavedLayout = serde_json::from_str(&text).unwrap();

    let fresh = another(cx);
    let handles = rebuild(&saved, "none", cx);
    assert!(fresh.update_in(cx, |ws, window, cx| ws.restore(&saved, handles, window, cx)));
    let ids = panes(&fresh, cx);
    assert_eq!(ids.len(), 3);
    assert_eq!(titles(&fresh, ids[0], cx), ["a.rs", "b.rs"]);
    assert_eq!(titles(&fresh, ids[1], cx), ["term"]);
    assert_eq!(titles(&fresh, ids[2], cx), ["c.rs"]);
    assert_eq!(fresh.read_with(cx, |ws, _| ws.preview_ix(ids[0])), Some(1));
    assert_eq!(
        fresh.read_with(cx, |ws, _| ws.pane_active_ix(ids[0])),
        Some(0)
    );
    assert_eq!(fresh.read_with(cx, |ws, _| ws.active_pane()), ids[0]);
    let again = fresh.read_with(cx, |ws, cx| ws.snapshot(cx));
    assert_eq!(again, saved);
    // a workspace that already shows something refuses a restore
    let handles = rebuild(&saved, "none", cx);
    assert!(!fresh.update_in(cx, |ws, window, cx| ws.restore(&saved, handles, window, cx)));
}

#[gpui::test]
fn tabs_that_fail_to_restore_are_skipped_and_empty_panes_dropped(cx: &mut TestAppContext) {
    let (ws, cx) = setup(cx);
    open(&ws, "a.rs", Open::Tab, cx);
    open(&ws, "b.rs", Open::Tab, cx);
    let c = item("c.rs", false, cx);
    ws.update_in(cx, |ws, window, cx| {
        ws.split_item(c, Axis::Horizontal, window, cx)
    });
    let ids = panes(&ws, cx);
    ws.update_in(cx, |ws, window, cx| ws.activate_tab(ids[0], 0, window, cx));
    let saved = ws.read_with(cx, |ws, cx| ws.snapshot(cx));

    let fresh = another(cx);
    // a.rs is the active tab and is gone, the next one takes over
    let handles = rebuild(&saved, "a.rs", cx);
    assert!(fresh.update_in(cx, |ws, window, cx| ws.restore(&saved, handles, window, cx)));
    let ids = panes(&fresh, cx);
    assert_eq!(titles(&fresh, ids[0], cx), ["b.rs"]);
    assert_eq!(
        fresh.read_with(cx, |ws, _| ws.pane_active_ix(ids[0])),
        Some(0)
    );

    // a pane left without tabs disappears
    let fresh = another(cx);
    let handles = rebuild(&saved, "c.rs", cx);
    assert!(fresh.update_in(cx, |ws, window, cx| ws.restore(&saved, handles, window, cx)));
    assert_eq!(panes(&fresh, cx).len(), 1);
}
