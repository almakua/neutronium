// tethers tie an editor opened by `nv` to the terminal block that ran it. Gpui free bookkeeping
// and the texts the card and the chip show
use std::path::Path;

// one editor opened from a block, ids are entity ids as numbers
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tether {
    pub terminal: u64,
    // mark id of the block, what the terminal draws the card under
    pub block: u32,
    // sequence number shown as `block n`
    pub seq: u32,
    pub editor: u64,
    // `osc.rs:89`
    pub place: String,
    // shown in a split next to the terminal instead of as a tab
    pub bonded: bool,
    pub closed: bool,
}

#[derive(Debug, Default)]
pub struct Tethers {
    list: Vec<Tether>,
}

impl Tethers {
    // a block holds one tether, a newer one replaces the older
    pub fn add(&mut self, tether: Tether) {
        self.list
            .retain(|t| !(t.terminal == tether.terminal && t.block == tether.block));
        self.list.push(tether);
    }

    pub fn of_editor(&self, editor: u64) -> Option<&Tether> {
        self.list.iter().find(|t| t.editor == editor)
    }

    pub fn of_block(&self, terminal: u64, block: u32) -> Option<&Tether> {
        self.list
            .iter()
            .find(|t| t.terminal == terminal && t.block == block)
    }

    pub fn of_terminal(&self, terminal: u64) -> impl Iterator<Item = &Tether> {
        self.list.iter().filter(move |t| t.terminal == terminal)
    }

    pub fn all(&self) -> &[Tether] {
        &self.list
    }

    // the editor is gone, the card stays and says so
    pub fn close_editor(&mut self, editor: u64) -> bool {
        let mut changed = false;
        for t in self
            .list
            .iter_mut()
            .filter(|t| t.editor == editor && !t.closed)
        {
            t.closed = true;
            changed = true;
        }
        changed
    }

    // the terminal is gone: its tethers go
    pub fn drop_terminal(&mut self, terminal: u64) {
        self.list.retain(|t| t.terminal != terminal);
    }
}

// `osc.rs:89`, or just the name without a line
pub fn place_label(path: &Path, line: Option<usize>) -> String {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    match line {
        Some(line) => format!("{name}:{line}"),
        None => name,
    }
}

// the second part of the card: `bonded as tile 2, tethered to this block`
pub fn card_text(bonded: bool, tile: Option<usize>, closed: bool) -> String {
    if closed {
        return "closed".into();
    }
    let tile = tile.map_or(String::new(), |n| format!(" {n}"));
    if bonded {
        format!("bonded as tile{tile}, tethered to this block")
    } else {
        format!("opened as tile{tile}")
    }
}

// the chip in the header of the editor: `tethered · zsh block 3`
pub fn chip_label(shell: &str, seq: u32) -> String {
    format!("tethered \u{b7} {shell} block {seq}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tether(terminal: u64, block: u32, editor: u64) -> Tether {
        Tether {
            terminal,
            block,
            seq: block + 1,
            editor,
            place: "a.rs:1".into(),
            bonded: true,
            closed: false,
        }
    }

    #[test]
    fn texts() {
        assert_eq!(
            place_label(Path::new("/p/src/osc.rs"), Some(89)),
            "osc.rs:89"
        );
        assert_eq!(place_label(Path::new("/p/Cargo.toml"), None), "Cargo.toml");
        assert_eq!(
            card_text(true, Some(2), false),
            "bonded as tile 2, tethered to this block"
        );
        assert_eq!(card_text(false, Some(5), false), "opened as tile 5");
        assert_eq!(
            card_text(true, None, false),
            "bonded as tile, tethered to this block"
        );
        assert_eq!(card_text(true, Some(2), true), "closed");
        assert_eq!(chip_label("zsh", 3), "tethered \u{b7} zsh block 3");
    }

    #[test]
    fn bookkeeping() {
        let mut set = Tethers::default();
        set.add(tether(1, 4, 10));
        set.add(tether(1, 5, 11));
        set.add(tether(2, 4, 12));
        assert_eq!(set.of_editor(11).unwrap().block, 5);
        assert_eq!(set.of_block(2, 4).unwrap().editor, 12);
        assert_eq!(set.of_terminal(1).count(), 2);
        // a newer editor on the same block replaces the older tether
        set.add(tether(1, 4, 13));
        assert!(set.of_editor(10).is_none());
        assert_eq!(set.of_terminal(1).count(), 2);
        // closing keeps the tether but marks it
        assert!(set.close_editor(13));
        assert!(!set.close_editor(13));
        assert!(set.of_block(1, 4).unwrap().closed);
        set.drop_terminal(1);
        assert_eq!(set.all().len(), 1);
    }
}
