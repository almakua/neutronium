// tethers between `nv` editors and terminal blocks, and failed tests from terminal blocks
use std::{collections::HashMap, path::Path};

use editor::{Editor, TetherFocus as EditorTetherFocus};
use gpui::{AppContext, Context, Entity, WeakEntity, Window};
use ipc::PathSpec;
use terminal::{BlockFinished, Terminal, TetherCard};
use theme::Theme;
use workspace::tile_accent;

use super::Root;
use crate::{
    testdiag,
    tether::{Tether, Tethers, card_text, chip_label, place_label},
};

#[derive(Default)]
pub(super) struct TetherState {
    set: Tethers,
    terminals: HashMap<u64, WeakEntity<Terminal>>,
    editors: HashMap<u64, WeakEntity<Editor>>,
}

impl Root {
    // ties an editor opened from the terminal `origin` to the block running there. Nothing
    // happens when the terminal has no integration or is not in this window
    pub(super) fn tether_editor(
        &mut self,
        origin: u64,
        editor: &Entity<Editor>,
        spec: &PathSpec,
        bonded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(handle) = self.workspace.read(cx).item_by_origin(origin, cx) else {
            return;
        };
        let Ok(terminal) = handle.to_any().downcast::<Terminal>() else {
            return;
        };
        let Some((block, seq)) = terminal.read(cx).running_block() else {
            return;
        };
        let editor_id = editor.entity_id().as_u64();
        self.tethers.set.add(Tether {
            terminal: origin,
            block,
            seq,
            editor: editor_id,
            place: place_label(Path::new(&spec.path), spec.line),
            bonded,
            closed: false,
        });
        self.tethers.terminals.insert(origin, terminal.downgrade());
        self.tethers.editors.insert(editor_id, editor.downgrade());
        cx.subscribe_in(
            editor,
            window,
            move |this, _, _: &EditorTetherFocus, window, cx| {
                this.focus_tether_terminal(editor_id, window, cx)
            },
        )
        .detach();
        cx.observe_release(editor, move |this, _, cx| {
            this.tethers.editors.remove(&editor_id);
            if this.tethers.set.close_editor(editor_id) {
                this.refresh_tethers(cx);
            }
        })
        .detach();
        self.refresh_tethers(cx);
    }

    // pushes cards to terminals and chips to editors from the current tile numbers
    pub(super) fn refresh_tethers(&mut self, cx: &mut Context<Self>) {
        if self.tethers.set.all().is_empty() {
            return;
        }
        let theme = cx.global::<Theme>().clone();
        let strip = self.workspace.read(cx).strip(cx);
        let mut terminal_ids: Vec<u64> =
            self.tethers.set.all().iter().map(|t| t.terminal).collect();
        terminal_ids.sort_unstable();
        terminal_ids.dedup();
        for id in terminal_ids {
            let Some(terminal) = self.tethers.terminals.get(&id).and_then(|w| w.upgrade()) else {
                self.drop_terminal_tethers(id, cx);
                continue;
            };
            let cards: Vec<TetherCard> = self
                .tethers
                .set
                .of_terminal(id)
                .map(|t| {
                    let tile = strip.iter().find(|s| s.item.as_u64() == t.editor);
                    TetherCard {
                        block: t.block,
                        badge: tile.map(|s| s.symbol.clone()).unwrap_or_default(),
                        accent: tile
                            .map_or(theme.tile_accents.other, |s| tile_accent(&theme, s.accent)),
                        place: t.place.clone(),
                        text: card_text(t.bonded, tile.map(|s| s.number), t.closed),
                        closed: t.closed,
                    }
                })
                .collect();
            let shell = terminal.read(cx).shell_name().to_string();
            terminal.update(cx, |t, cx| t.set_tethers(cards, cx));
            let chips: Vec<(u64, Option<String>)> = self
                .tethers
                .set
                .of_terminal(id)
                .map(|t| (t.editor, (!t.closed).then(|| chip_label(&shell, t.seq))))
                .collect();
            for (editor, label) in chips {
                if let Some(editor) = self.tethers.editors.get(&editor).and_then(|w| w.upgrade()) {
                    editor.update(cx, |e, cx| e.set_tether(label, cx));
                }
            }
        }
    }

    // the terminal is gone: its editors lose their chip
    fn drop_terminal_tethers(&mut self, terminal: u64, cx: &mut Context<Self>) {
        let editors: Vec<u64> = self
            .tethers
            .set
            .of_terminal(terminal)
            .map(|t| t.editor)
            .collect();
        for editor in editors {
            if let Some(editor) = self.tethers.editors.get(&editor).and_then(|w| w.upgrade()) {
                editor.update(cx, |e, cx| e.set_tether(None, cx));
            }
        }
        self.tethers.set.drop_terminal(terminal);
        self.tethers.terminals.remove(&terminal);
    }

    // the chip of an editor was clicked: show its terminal at the block
    fn focus_tether_terminal(&mut self, editor: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tether) = self.tethers.set.of_editor(editor).cloned() else {
            return;
        };
        let Some(terminal) = self
            .tethers
            .terminals
            .get(&tether.terminal)
            .and_then(|w| w.upgrade())
        else {
            return;
        };
        let id = terminal.entity_id();
        self.workspace
            .update(cx, |ws, cx| ws.focus_item(id, window, cx));
        terminal.update(cx, |t, cx| t.scroll_to_block(tether.block, cx));
    }

    // the focus button of a card was pressed: show the editor
    pub(super) fn focus_tether_editor(
        &mut self,
        terminal: u64,
        block: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tether) = self.tethers.set.of_block(terminal, block).cloned() else {
            return;
        };
        if tether.closed {
            return;
        }
        let Some(editor) = self
            .tethers
            .editors
            .get(&tether.editor)
            .and_then(|w| w.upgrade())
        else {
            return;
        };
        let id = editor.entity_id();
        self.workspace
            .update(cx, |ws, cx| ws.focus_item(id, window, cx));
    }

    // a command ended in a terminal: failed tests in its output become diagnostics
    pub(super) fn on_block_finished(&mut self, event: &BlockFinished, cx: &mut Context<Self>) {
        let Some(cwd) = event.cwd.clone().or_else(|| self.roots.first().cloned()) else {
            return;
        };
        let (output, roots) = (event.output.clone(), self.roots.clone());
        cx.spawn(async move |this, cx| {
            let work = cx.background_spawn(async move {
                let report = tasks::parse_report(&output);
                testdiag::failures_of(&report, &cwd, &roots)
            });
            let (failed, passed) = work.await;
            if failed.is_empty() && passed.is_empty() {
                return;
            }
            this.update(cx, |this, cx| {
                if let Some(store) = &this.lsp {
                    store.update(cx, |s, cx| s.update_test_failures(failed, &passed, cx));
                }
            })
            .ok();
        })
        .detach();
    }
}
