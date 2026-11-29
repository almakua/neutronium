// pure logic of the element tiles: kind, symbol rule and the order of the strip
use std::path::Path;

use crate::split_tree::PaneId;

// which accent slot of the theme a tile uses
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    Term,
    Rust,
    Config,
    Markdown,
    Log,
    Code,
    Git,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileKind {
    pub label: String,
    pub accent: Accent,
}

fn kind(label: &str, accent: Accent) -> TileKind {
    TileKind {
        label: label.into(),
        accent,
    }
}

// the kind of an item: terminals and tasks first, then views by key, then files by extension
pub fn tile_kind(terminal: bool, view_key: Option<&str>, path: Option<&Path>) -> TileKind {
    if terminal {
        return match view_key {
            Some("task:tests") => kind("test", Accent::Term),
            Some(key) if key.starts_with("task:") => kind("task", Accent::Term),
            _ => kind("term", Accent::Term),
        };
    }
    match view_key {
        Some("settings") => return kind("conf", Accent::Config),
        Some(key) if key.starts_with("diff:") => return kind("diff", Accent::Git),
        Some(key) if key.starts_with("history:") => return kind("git", Accent::Git),
        _ => {}
    }
    let Some(path) = path else {
        return kind("txt", Accent::Other);
    };
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return kind("txt", Accent::Other);
    };
    let ext = ext.to_lowercase();
    match ext.as_str() {
        "rs" => kind("rust", Accent::Rust),
        "toml" => kind("toml", Accent::Config),
        "yaml" | "yml" => kind("yaml", Accent::Config),
        "json" => kind("json", Accent::Config),
        "ini" | "conf" | "cfg" => kind(&ext, Accent::Config),
        "md" | "markdown" => kind("md", Accent::Markdown),
        "log" => kind("log", Accent::Log),
        "py" => kind("py", Accent::Code),
        "js" | "mjs" | "cjs" | "jsx" => kind("js", Accent::Code),
        "ts" | "tsx" => kind("ts", Accent::Code),
        "go" => kind("go", Accent::Code),
        "txt" => kind("txt", Accent::Other),
        _ => kind(&ext.chars().take(4).collect::<String>(), Accent::Code),
    }
}

// the name without its extension, a leading dot or a space in the tail is not one
fn stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() && !name[i + 1..].contains(char::is_whitespace) => {
            &name[..i]
        }
        _ => name,
    }
}

// symbols for a name in the order the rule prefers: the first letter uppercase plus the first
// letter of the next word, the following consonants, the following letters, then digits
pub fn symbol_candidates(name: &str) -> Vec<String> {
    let stem = stem(name);
    let words: Vec<&str> = stem
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let Some(head) = words.first().and_then(|w| w.chars().next()) else {
        return Vec::new();
    };
    let upper: String = head.to_uppercase().collect();
    let rest: Vec<char> = words[0]
        .chars()
        .skip(1)
        .chain(words[1..].iter().flat_map(|w| w.chars()))
        .collect();
    let next_words = words[1..].iter().filter_map(|w| w.chars().next());
    let vowel = |c: &char| "aeiou".contains(c.to_ascii_lowercase());
    let consonants = rest
        .iter()
        .copied()
        .filter(|c| c.is_alphabetic() && !vowel(c));
    let letters = rest.iter().copied().filter(|c| c.is_alphabetic());
    let digits = rest.iter().copied().filter(|c| c.is_numeric());
    // letters of the whole name (extension included) as a last resort for short stems
    let whole = name.chars().filter(|c| c.is_alphanumeric()).skip(1);
    let mut out: Vec<String> = Vec::new();
    for c in next_words
        .chain(consonants)
        .chain(letters)
        .chain(digits)
        .chain(whole)
    {
        let symbol = format!("{upper}{}", c.to_lowercase());
        if !out.contains(&symbol) {
            out.push(symbol);
        }
    }
    if out.is_empty() {
        out.push(upper);
    }
    out
}

// one symbol per name, in strip order: the first candidate not taken by an earlier tile wins,
// when all are taken the first candidate is shared
pub fn assign_symbols<S: AsRef<str>>(names: &[S]) -> Vec<String> {
    let mut used: Vec<String> = Vec::new();
    names
        .iter()
        .map(|name| {
            let candidates = symbol_candidates(name.as_ref());
            let pick = candidates
                .iter()
                .find(|c| !used.contains(c))
                .or(candidates.first())
                .cloned()
                .unwrap_or_default();
            used.push(pick.clone());
            pick
        })
        .collect()
}

// what the strip needs to know about one pane
pub struct PaneSlot {
    pub pane: PaneId,
    pub active: usize,
    // open order key of every item
    pub orders: Vec<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StripSlot {
    pub pane: PaneId,
    pub ix: usize,
    pub bonded: bool,
}

// the bonded group first (the active item of each pane in pane order), then the reserve
// (every other item) by open order
pub fn strip_order(panes: &[PaneSlot]) -> Vec<StripSlot> {
    let mut slots: Vec<StripSlot> = panes
        .iter()
        .filter(|p| !p.orders.is_empty())
        .map(|p| StripSlot {
            pane: p.pane,
            ix: p.active.min(p.orders.len() - 1),
            bonded: true,
        })
        .collect();
    let mut reserve: Vec<(f64, StripSlot)> = Vec::new();
    for (pane, slot) in panes.iter().zip(slots.clone()) {
        for (ix, order) in pane.orders.iter().enumerate() {
            if ix != slot.ix {
                let slot = StripSlot {
                    pane: pane.pane,
                    ix,
                    bonded: false,
                };
                reserve.push((*order, slot));
            }
        }
    }
    reserve.sort_by(|a, b| a.0.total_cmp(&b.0));
    slots.extend(reserve.into_iter().map(|(_, slot)| slot));
    slots
}

pub fn bonded_count(slots: &[StripSlot]) -> usize {
    slots.iter().filter(|s| s.bonded).count()
}

// `2 bonded` and ` · 3 in reserve`, the first one is drawn apart
pub fn counter_parts(bonded: usize, reserve: usize) -> (String, String) {
    (
        format!("{bonded} bonded"),
        format!(" \u{b7} {reserve} in reserve"),
    )
}

// the position `delta` steps from `current` in a ring of `len`, the first one without a current
pub fn cycle(len: usize, current: Option<usize>, delta: isize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let from = current.unwrap_or(0) as isize;
    Some((from + delta).rem_euclid(len as isize) as usize)
}

// an order key between two neighbours
pub fn order_between(prev: Option<f64>, next: Option<f64>) -> f64 {
    match (prev, next) {
        (Some(a), Some(b)) => (a + b) / 2.,
        (Some(a), None) => a + 1.,
        (None, Some(b)) => b - 1.,
        (None, None) => 0.,
    }
}

// the key that puts `moving` at position `at` of the reserve (`len` means the end), counted
// with `moving` still in the list
pub fn reorder_key<T: PartialEq + Copy>(reserve: &[(T, f64)], moving: T, at: usize) -> f64 {
    let at = at.min(reserve.len());
    let before = reserve[..at].iter().filter(|(k, _)| *k != moving).count();
    let others: Vec<f64> = reserve
        .iter()
        .filter(|(k, _)| *k != moving)
        .map(|(_, o)| *o)
        .collect();
    order_between(
        before.checked_sub(1).map(|i| others[i]),
        others.get(before).copied(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(n: u64) -> PaneId {
        PaneId(n)
    }

    #[test]
    fn kinds() {
        let k = |t, key, path: &str| {
            let path = (!path.is_empty()).then(|| Path::new(path));
            let kind = tile_kind(t, key, path);
            (kind.label, kind.accent)
        };
        assert_eq!(k(true, None, ""), ("term".into(), Accent::Term));
        assert_eq!(
            k(true, Some("task:cargo test"), ""),
            ("task".into(), Accent::Term)
        );
        assert_eq!(
            k(true, Some("task:tests"), ""),
            ("test".into(), Accent::Term)
        );
        assert_eq!(k(false, None, "/a/osc.rs"), ("rust".into(), Accent::Rust));
        assert_eq!(
            k(false, None, "Cargo.toml"),
            ("toml".into(), Accent::Config)
        );
        assert_eq!(k(false, None, "R.MD"), ("md".into(), Accent::Markdown));
        assert_eq!(k(false, None, "a.log"), ("log".into(), Accent::Log));
        assert_eq!(k(false, None, "a.tsx"), ("ts".into(), Accent::Code));
        assert_eq!(k(false, None, "a.yml"), ("yaml".into(), Accent::Config));
        assert_eq!(k(false, None, "a.kotlin"), ("kotl".into(), Accent::Code));
        assert_eq!(k(false, None, "Makefile"), ("txt".into(), Accent::Other));
        assert_eq!(k(false, None, ""), ("txt".into(), Accent::Other));
        assert_eq!(
            k(false, Some("settings"), ""),
            ("conf".into(), Accent::Config)
        );
        assert_eq!(
            k(false, Some("diff:Unstaged:/a.rs"), "/a.rs"),
            ("diff".into(), Accent::Git)
        );
        assert_eq!(
            k(false, Some("history:/a"), ""),
            ("git".into(), Accent::Git)
        );
    }

    #[test]
    fn symbols_follow_the_rule() {
        let first = |name: &str| symbol_candidates(name).remove(0);
        assert_eq!(first("zsh"), "Zs");
        assert_eq!(first("osc.rs"), "Os");
        assert_eq!(first("cargo watch"), "Cw");
        assert_eq!(first("ROADMAP.md"), "Rd");
        assert_eq!(first(".gitignore"), "Gt");
        assert_eq!(first("x"), "X");
        assert_eq!(first("a.log"), "Al");
        assert!(symbol_candidates("").is_empty());
        assert_eq!(symbol_candidates("a1"), ["A1"]);
        assert_eq!(symbol_candidates("ease"), ["Es", "Ea", "Ee"]);
    }

    #[test]
    fn symbols_resolve_collisions_in_strip_order() {
        assert_eq!(assign_symbols(&["zsh", "zsh"]), ["Zs", "Zh"]);
        // everything taken: the first candidate is shared
        assert_eq!(assign_symbols(&["zsh", "zsh", "zsh"]), ["Zs", "Zh", "Zs"]);
        assert_eq!(
            assign_symbols(&["cargo watch", "cargo.toml", "osc.rs", "ROADMAP.md"]),
            ["Cw", "Cr", "Os", "Rd"]
        );
        assert_eq!(assign_symbols(&["os", "os.rs"]), ["Os", "Or"]);
    }

    #[test]
    fn the_strip_puts_the_bonded_group_first_then_the_reserve_by_open_order() {
        let panes = [
            PaneSlot {
                pane: p(1),
                active: 1,
                orders: vec![1., 2., 5.],
            },
            PaneSlot {
                pane: p(2),
                active: 0,
                orders: vec![3., 4.],
            },
            PaneSlot {
                pane: p(3),
                active: 0,
                orders: Vec::new(),
            },
        ];
        let slots = strip_order(&panes);
        let layout: Vec<_> = slots.iter().map(|s| (s.pane.0, s.ix, s.bonded)).collect();
        assert_eq!(
            layout,
            [
                (1, 1, true),
                (2, 0, true),
                (1, 0, false),
                (2, 1, false),
                (1, 2, false)
            ]
        );
        assert_eq!(bonded_count(&slots), 2);
        assert_eq!(
            counter_parts(2, slots.len() - 2),
            ("2 bonded".into(), " \u{b7} 3 in reserve".into())
        );
        assert!(strip_order(&[]).is_empty());
    }

    #[test]
    fn cycling_wraps_around_the_strip() {
        assert_eq!(cycle(0, None, 1), None);
        assert_eq!(cycle(3, Some(2), 1), Some(0));
        assert_eq!(cycle(3, Some(0), -1), Some(2));
        assert_eq!(cycle(3, None, 1), Some(1));
    }

    #[test]
    fn reordering_picks_a_key_between_the_neighbours() {
        let reserve = [(1, 1.), (2, 2.), (3, 3.)];
        // to the front, the middle and the end
        assert_eq!(reorder_key(&reserve, 3, 0), 0.);
        assert_eq!(reorder_key(&reserve, 3, 1), 1.5);
        assert_eq!(reorder_key(&reserve, 1, 3), 4.);
        // dropping next to itself keeps it between the same neighbours
        assert_eq!(reorder_key(&reserve, 2, 1), 2.);
        assert_eq!(reorder_key(&reserve, 2, 2), 2.);
        assert_eq!(reorder_key::<i32>(&[], 9, 0), 0.);
    }
}
