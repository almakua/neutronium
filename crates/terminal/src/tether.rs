use std::{collections::HashSet, path::PathBuf};

use gpui::{Context, EventEmitter, Hsla};

use crate::{
    blocks::{BlockState, RowKind},
    blockview::line_text,
    terminal::Terminal,
};

// what the card under the command of a tethered block says
#[derive(Clone, Debug, PartialEq)]
pub struct TetherCard {
    // mark id of the block
    pub block: u32,
    // symbol and accent of the editor tile
    pub badge: String,
    pub accent: Hsla,
    // `osc.rs:89`
    pub place: String,
    // `bonded as tile 2, tethered to this block`
    pub text: String,
    // the editor is gone, the card only reports it
    pub closed: bool,
}

// the focus button of a card was pressed
pub struct TetherFocus {
    pub block: u32,
}

impl EventEmitter<TetherFocus> for Terminal {}

// a command ended: what the app needs to look for test failures in its output
pub struct BlockFinished {
    pub command: String,
    pub cwd: Option<PathBuf>,
    pub exit: Option<i32>,
    pub output: String,
}

impl EventEmitter<BlockFinished> for Terminal {}

// only commands that look like test runs have their output read
pub(crate) fn looks_like_tests(command: &str) -> bool {
    command.split_whitespace().any(|w| {
        let word = w.rsplit('/').next().unwrap_or(w);
        word == "test" || word == "nextest"
    })
}

impl Terminal {
    // the command running now as (mark id, sequence number), none at a prompt
    pub fn running_block(&self) -> Option<(u32, u32)> {
        self.shared.running_block()
    }

    pub fn shell_name(&self) -> &str {
        &self.shell_name
    }

    // sets the cards of tethered blocks
    pub fn set_tethers(&mut self, cards: Vec<TetherCard>, cx: &mut Context<Self>) {
        if self.tethers == cards {
            return;
        }
        self.tethers = cards;
        self.mark_grid_dirty();
        self.refresh_blocks();
        cx.notify();
    }

    // scrolls the block into view
    pub fn scroll_to_block(&mut self, block: u32, cx: &mut Context<Self>) {
        let Some(cache) = &self.bv.cache else {
            return;
        };
        let Some((_, span)) = cache
            .layout
            .spans
            .iter()
            .find(|(bi, _)| cache.blocks[*bi].id == block)
        else {
            return;
        };
        let total = cache.layout.rows.len() + self.bv.input_rows;
        let row = span.start;
        self.bv.scroll = total.saturating_sub(row.saturating_sub(1) + self.bv.fit);
        cx.notify();
    }

    // text of the command of a block, the lines between the prompt and the output
    fn block_command(&self, ix: usize) -> Option<String> {
        let cache = self.bv.cache.as_ref()?;
        let block = &cache.blocks[ix];
        let (line, col) = block.input?;
        let end = block.input_end.unwrap_or(line);
        let term = self.term.lock();
        let text: Vec<String> = (line..=end)
            .map(|l| line_text(&term, l, if l == line { col } else { 0 }))
            .collect();
        Some(text.join(" "))
    }

    // tells the owner about blocks that ended since the last look
    pub(crate) fn announce_finished(&mut self, cx: &mut Context<Self>) {
        let Some(cache) = self.bv.cache.as_ref() else {
            return;
        };
        let ids: HashSet<u32> = cache.blocks.iter().map(|b| b.id).collect();
        self.bv.announced.retain(|id| ids.contains(id));
        let fresh: Vec<usize> = cache
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.state == BlockState::Done && !self.bv.announced.contains(&b.id))
            .map(|(ix, _)| ix)
            .collect();
        for ix in fresh {
            let (id, cwd, exit) = {
                let b = &self.bv.cache.as_ref().unwrap().blocks[ix];
                (b.id, b.cwd.clone(), b.exit)
            };
            self.bv.announced.insert(id);
            let Some(command) = self.block_command(ix).filter(|c| looks_like_tests(c)) else {
                continue;
            };
            let output = self.block_output(ix);
            cx.emit(BlockFinished {
                command,
                cwd,
                exit,
                output,
            });
        }
    }

    // the output rows of a block as plain text
    fn block_output(&self, ix: usize) -> String {
        let Some(cache) = self.bv.cache.as_ref() else {
            return String::new();
        };
        let term = self.term.lock();
        let mut out = String::new();
        for row in &cache.layout.rows {
            if row.kind == RowKind::Output && row.block == Some(ix) {
                out.push_str(&line_text(&term, row.line, 0));
                out.push('\n');
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_test_commands_are_read() {
        assert!(looks_like_tests("cargo test"));
        assert!(looks_like_tests("cargo test -p cli -- --nocapture"));
        assert!(looks_like_tests("cargo nextest run"));
        assert!(looks_like_tests("just test"));
        assert!(looks_like_tests("RUST_LOG=1 cargo test"));
        assert!(!looks_like_tests("ls -la"));
        assert!(!looks_like_tests("cargo build"));
        assert!(!looks_like_tests("nv src/tests.rs"));
    }
}
