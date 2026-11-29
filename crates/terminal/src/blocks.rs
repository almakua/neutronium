use std::{collections::HashMap, ops::Range, path::PathBuf};

// the shell integration writes OSC 133 marks and the pty reader turns the prompt and input
// ones into OSC 8 hyperlinks with a private scheme. Every cell written while a link is open
// keeps it, so the prompt and input regions follow scrolling, reflow, trimming and clearing
// without any bookkeeping, and the grid can be asked where they are

const SCHEME: &str = "neutronium-mark:";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarkKind {
    // OSC 133 A, the prompt starts
    Prompt,
    // OSC 133 B, the input starts
    Input,
    // OSC 133 C, the command starts running
    Command,
}

// the bytes that open the region of a prompt or input, none for the other marks
pub fn encode_link(kind: MarkKind, id: u32) -> Option<String> {
    let letter = match kind {
        MarkKind::Prompt => 'A',
        MarkKind::Input => 'B',
        MarkKind::Command => return None,
    };
    Some(format!("\x1b]8;;{SCHEME}{letter}:{id}\x1b\\"))
}

// the bytes that close whatever link is open
pub const END_LINK: &str = "\x1b]8;;\x1b\\";

// what a cell link says, if it is one of ours
pub fn parse_link(uri: &str) -> Option<(MarkKind, u32)> {
    let rest = uri.strip_prefix(SCHEME)?;
    let (letter, id) = rest.split_once(':')?;
    let kind = match letter {
        "A" => MarkKind::Prompt,
        "B" => MarkKind::Input,
        _ => return None,
    };
    Some((kind, id.parse().ok()?))
}

// first and last cell of a region, as (line, column)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extent {
    pub first: (i32, usize),
    pub last: (i32, usize),
}

// the regions found in the grid, by command id, fed in grid order
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extents {
    prompt: HashMap<u32, Extent>,
    input: HashMap<u32, Extent>,
}

impl Extents {
    pub fn add(&mut self, kind: MarkKind, id: u32, line: i32, col: usize) {
        let map = match kind {
            MarkKind::Prompt => &mut self.prompt,
            MarkKind::Input => &mut self.input,
            MarkKind::Command => return,
        };
        map.entry(id)
            .and_modify(|e| e.last = (line, col))
            .or_insert(Extent {
                first: (line, col),
                last: (line, col),
            });
    }
}

// what the pty reader knows about a command, times in ms since the terminal started
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkInfo {
    pub cwd: Option<PathBuf>,
    pub started_ms: Option<u64>,
    pub ended_ms: Option<u64>,
    pub exit: Option<i32>,
    // 1 based count of the commands run in the terminal, the `n` of `block n`
    pub seq: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockState {
    // only a prompt, nothing was run
    Prompt,
    Running,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub id: u32,
    // first grid line that belongs to the block, the prompt rows
    pub start: i32,
    // where the typed command starts, right after the prompt
    pub input: Option<(i32, usize)>,
    // last grid line holding the command
    pub input_end: Option<i32>,
    pub state: BlockState,
    pub exit: Option<i32>,
    pub cwd: Option<PathBuf>,
    pub started_ms: Option<u64>,
    pub ended_ms: Option<u64>,
    pub seq: Option<u32>,
    // the command opened an editor, drawn with a hollow node
    pub editor: bool,
}

impl Block {
    pub fn duration_ms(&self, now_ms: u64) -> Option<u64> {
        let start = self.started_ms?;
        Some(self.ended_ms.unwrap_or(now_ms).saturating_sub(start))
    }

    // first grid line of the output
    pub fn output_from(&self) -> i32 {
        self.input_end
            .or(self.input.map(|i| i.0))
            .unwrap_or(self.start)
            + 1
    }
}

// groups the regions by command, in grid order. Blocks that never ran anything (an empty
// enter) stay in the list so their prompt rows are known, the layout skips them
pub fn build_blocks(extents: &Extents, info: impl Fn(u32) -> Option<MarkInfo>) -> Vec<Block> {
    let mut ids: Vec<u32> = extents
        .prompt
        .keys()
        .chain(extents.input.keys())
        .copied()
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let mut blocks: Vec<Block> = ids
        .into_iter()
        .map(|id| {
            let a = extents.prompt.get(&id);
            let b = extents.input.get(&id);
            let start = a.or(b).map_or(0, |e| e.first.0);
            // the input starts where the prompt ends
            let input = match (a, b) {
                (Some(a), _) => Some((a.last.0, a.last.1 + 1)),
                (None, Some(b)) => Some(b.first),
                _ => None,
            };
            let input_end = b
                .map(|b| b.last.0)
                .filter(|end| input.is_some_and(|i| *end >= i.0));
            let known = info(id).unwrap_or_default();
            let state = match (known.started_ms, known.ended_ms) {
                (None, _) => BlockState::Prompt,
                (Some(_), Some(_)) => BlockState::Done,
                (Some(_), None) => BlockState::Running,
            };
            Block {
                id,
                start,
                input,
                input_end,
                state,
                exit: known.exit,
                cwd: known.cwd,
                started_ms: known.started_ms,
                ended_ms: known.ended_ms,
                seq: known.seq,
                editor: false,
            }
        })
        .collect();
    blocks.sort_by_key(|b| (b.start, b.id));
    blocks
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    // grid line before the first block, shown as is
    Plain,
    Meta,
    // part of the typed command, `first` carries the prompt glyph
    Command { first: bool },
    Output,
    // one row of the tether card under the command, `part` counts from 0
    Card { part: usize },
    // empty row between two blocks, the track line runs through it
    Gap,
}

// one rendered row and the grid line behind it
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub kind: RowKind,
    // index into the blocks, none for plain rows
    pub block: Option<usize>,
    pub line: i32,
    // first grid column drawn
    pub from_col: usize,
}

// the live prompt, drawn in the box at the bottom
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PromptRef {
    pub block: usize,
    pub line: i32,
    pub col: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub rows: Vec<Row>,
    // rows of every shown block, gap included, with the block index
    pub spans: Vec<(usize, Range<usize>)>,
    pub prompt: Option<PromptRef>,
}

impl Layout {
    // the row that draws a grid line
    pub fn row_of_line(&self, line: i32) -> Option<usize> {
        self.rows.iter().position(|r| {
            r.line == line
                && matches!(
                    r.kind,
                    RowKind::Plain | RowKind::Command { .. } | RowKind::Output
                )
        })
    }
}

// rows of the tether card
pub const CARD_ROWS: usize = 2;

// turns blocks into rows. `top` is the first grid line, `bottom` the last one with content,
// `cards` tells which blocks carry a tether card under their command
pub fn layout(
    blocks: &[Block],
    top: i32,
    bottom: i32,
    blank: impl Fn(i32) -> bool,
    cards: impl Fn(u32) -> bool,
) -> Layout {
    let mut out = Layout::default();
    let Some(first) = blocks.first() else {
        return out;
    };
    let trimmed_end = |from: i32, to: i32| {
        let mut end = to.max(from);
        while end > from && blank(end - 1) {
            end -= 1;
        }
        end
    };
    for line in top..trimmed_end(top, first.start) {
        out.rows.push(Row {
            kind: RowKind::Plain,
            block: None,
            line,
            from_col: 0,
        });
    }
    let shown: Vec<usize> = (0..blocks.len())
        .filter(|&i| blocks[i].state != BlockState::Prompt)
        .collect();
    for (n, &bi) in shown.iter().enumerate() {
        let block = &blocks[bi];
        let begin = out.rows.len();
        out.rows.push(Row {
            kind: RowKind::Meta,
            block: Some(bi),
            line: i32::MIN,
            from_col: 0,
        });
        if let Some((line, col)) = block.input {
            let end = block.input_end.unwrap_or(line);
            for l in line..=end {
                out.rows.push(Row {
                    kind: RowKind::Command { first: l == line },
                    block: Some(bi),
                    line: l,
                    from_col: if l == line { col } else { 0 },
                });
            }
        }
        if cards(block.id) {
            for part in 0..CARD_ROWS {
                out.rows.push(Row {
                    kind: RowKind::Card { part },
                    block: Some(bi),
                    line: i32::MIN,
                    from_col: 0,
                });
            }
        }
        let from = block.output_from();
        let next_start = blocks.get(bi + 1).map_or(bottom + 1, |b| b.start);
        for line in from..trimmed_end(from, next_start) {
            out.rows.push(Row {
                kind: RowKind::Output,
                block: Some(bi),
                line,
                from_col: 0,
            });
        }
        if n + 1 < shown.len() {
            out.rows.push(Row {
                kind: RowKind::Gap,
                block: Some(bi),
                line: i32::MIN,
                from_col: 0,
            });
        }
        out.spans.push((bi, begin..out.rows.len()));
    }
    if let Some(last) = blocks.last()
        && last.state == BlockState::Prompt
    {
        let (line, col) = last.input.unwrap_or((last.start, 0));
        out.prompt = Some(PromptRef {
            block: blocks.len() - 1,
            line,
            col,
        });
    }
    out
}

// rows of a list of `total` shown in `fit` rows, scrolled `offset` rows up from the bottom
pub fn window(total: usize, fit: usize, offset: usize) -> Range<usize> {
    let end = total - offset.min(total.saturating_sub(fit));
    end.saturating_sub(fit)..end
}

const WRAPPERS: &[&str] = &[
    "sudo",
    "time",
    "env",
    "nohup",
    "command",
    "exec",
    "noglob",
    "nice",
    "caffeinate",
    "doas",
];
const SUBCOMMANDS: &[&str] = &[
    "cargo", "npm", "pnpm", "yarn", "bun", "git", "go", "docker", "kubectl", "make", "just",
    "brew", "deno", "uv", "poetry", "rustup", "gh", "swift", "dotnet",
];
const RUNNERS: &[&str] = &["run", "x", "exec"];

// short name of a command line for the tile: `cargo watch -x test` is `watch`
pub fn command_name(line: &str) -> Option<String> {
    let mut words = line.split_whitespace().filter(|w| {
        !(w.contains('=') && !w.starts_with('=') && !w.starts_with('-') && !w.contains('/'))
    });
    let mut program = words.next()?;
    while WRAPPERS.contains(&program) {
        program = words.find(|w| !w.starts_with('-'))?;
    }
    let base = program.rsplit('/').next().unwrap_or(program);
    if !SUBCOMMANDS.contains(&base) {
        return Some(base.to_string());
    }
    let mut rest = words.filter(|w| !w.starts_with('-'));
    let mut sub = rest.next();
    if matches!(base, "npm" | "pnpm" | "yarn" | "bun") && sub.is_some_and(|s| RUNNERS.contains(&s))
    {
        sub = rest.next();
    }
    Some(sub.unwrap_or(base).to_string())
}

// `0.03s`, `4.8s`, `23s`, `2m 14s`
pub fn format_duration(ms: u64) -> String {
    let secs = ms as f64 / 1000.0;
    if ms < 1000 {
        format!("{secs:.2}s")
    } else if ms < 10_000 {
        format!("{secs:.1}s")
    } else if ms < 60_000 {
        format!("{}s", ms / 1000)
    } else {
        format!("{}m {}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

// the cwd with the home directory as `~`
pub fn short_path(path: &std::path::Path, home: Option<&std::path::Path>) -> String {
    if let Some(home) = home
        && let Ok(rest) = path.strip_prefix(home)
    {
        return if rest.as_os_str().is_empty() {
            "~".to_string()
        } else {
            format!("~/{}", rest.display())
        };
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extents(cells: &[(MarkKind, u32, i32, usize)]) -> Extents {
        let mut out = Extents::default();
        for &(kind, id, line, col) in cells {
            out.add(kind, id, line, col);
        }
        out
    }

    #[test]
    fn links_round_trip() {
        let bytes = encode_link(MarkKind::Prompt, 42).unwrap();
        assert_eq!(bytes, "\x1b]8;;neutronium-mark:A:42\x1b\\");
        assert_eq!(
            parse_link("neutronium-mark:A:42"),
            Some((MarkKind::Prompt, 42))
        );
        assert_eq!(
            parse_link("neutronium-mark:B:7"),
            Some((MarkKind::Input, 7))
        );
        assert_eq!(encode_link(MarkKind::Command, 1), None);
    }

    #[test]
    fn foreign_links_are_ignored() {
        assert_eq!(parse_link("https://example.com"), None);
        assert_eq!(parse_link("neutronium-mark:C:1"), None);
        assert_eq!(parse_link("neutronium-mark:A:x"), None);
    }

    fn info(id: u32) -> Option<MarkInfo> {
        match id {
            1 => Some(MarkInfo {
                cwd: Some("/a".into()),
                started_ms: Some(100),
                ended_ms: Some(150),
                exit: Some(0),
                seq: Some(1),
            }),
            2 => Some(MarkInfo {
                started_ms: Some(200),
                ..Default::default()
            }),
            _ => None,
        }
    }

    // prompt "$ " at columns 0 and 1, the command after it
    fn sample() -> Extents {
        use MarkKind::{Input, Prompt};
        extents(&[
            (Prompt, 1, 0, 0),
            (Prompt, 1, 0, 1),
            (Input, 1, 0, 2),
            (Input, 1, 0, 3),
            // an empty enter, never ran
            (Prompt, 9, 4, 0),
            (Prompt, 9, 4, 1),
            (Prompt, 2, 5, 0),
            (Prompt, 2, 5, 1),
            (Input, 2, 5, 2),
            (Prompt, 3, 9, 0),
            (Prompt, 3, 9, 1),
        ])
    }

    #[test]
    fn blocks_follow_the_regions() {
        let blocks = build_blocks(&sample(), info);
        let ids: Vec<_> = blocks.iter().map(|b| (b.id, b.state)).collect();
        assert_eq!(
            ids,
            [
                (1, BlockState::Done),
                (9, BlockState::Prompt),
                (2, BlockState::Running),
                (3, BlockState::Prompt)
            ]
        );
        assert_eq!(blocks[0].exit, Some(0));
        assert_eq!(blocks[0].input, Some((0, 2)));
        assert_eq!(blocks[0].input_end, Some(0));
        assert_eq!(blocks[0].output_from(), 1);
        assert_eq!(blocks[0].duration_ms(999), Some(50));
        assert_eq!(blocks[2].duration_ms(260), Some(60));
        assert_eq!(blocks[0].cwd, Some("/a".into()));
        // nothing typed yet: the input would start after the prompt
        assert_eq!(blocks[3].input, Some((9, 2)));
        assert_eq!(blocks[3].input_end, None);
    }

    #[test]
    fn a_right_prompt_does_not_move_the_input() {
        use MarkKind::{Input, Prompt};
        let cells = extents(&[
            (Prompt, 1, 3, 0),
            (Prompt, 1, 3, 1),
            // right prompt text written under the input link, far to the right
            (Input, 1, 3, 70),
            (Input, 1, 3, 71),
        ]);
        let block = &build_blocks(&cells, |_| None)[0];
        assert_eq!(block.input, Some((3, 2)));
    }

    #[test]
    fn layout_hides_prompts_and_trims_blank_rows() {
        let blocks = build_blocks(&sample(), info);
        // lines 1 and 2 are output of block 1, 3 is blank, 6 to 8 are output of block 2
        let blank = |l: i32| l == 3 || l == 8;
        let layout = layout(&blocks, 0, 9, blank, |_| false);
        let kinds: Vec<_> = layout.rows.iter().map(|r| (r.kind, r.line)).collect();
        assert_eq!(
            kinds,
            [
                (RowKind::Meta, i32::MIN),
                (RowKind::Command { first: true }, 0),
                (RowKind::Output, 1),
                (RowKind::Output, 2),
                (RowKind::Gap, i32::MIN),
                (RowKind::Meta, i32::MIN),
                (RowKind::Command { first: true }, 5),
                (RowKind::Output, 6),
                (RowKind::Output, 7),
            ]
        );
        assert_eq!(layout.rows[1].from_col, 2);
        assert_eq!(layout.spans.len(), 2);
        assert_eq!(layout.spans[0], (0, 0..5));
        assert_eq!(layout.spans[1].0, 2);
        let prompt = layout.prompt.unwrap();
        assert_eq!((prompt.line, prompt.col, prompt.block), (9, 2, 3));
    }

    #[test]
    fn tethered_blocks_get_card_rows_after_the_command() {
        let blocks = build_blocks(&sample(), info);
        let layout = layout(&blocks, 0, 9, |l| l == 3 || l == 8, |id| id == 1);
        let kinds: Vec<_> = layout.rows.iter().map(|r| r.kind).collect();
        assert_eq!(kinds[1], RowKind::Command { first: true });
        assert_eq!(kinds[2], RowKind::Card { part: 0 });
        assert_eq!(kinds[3], RowKind::Card { part: 1 });
        assert_eq!(kinds[4], RowKind::Output);
        // the span of the block grew by the card, the other block is unchanged
        assert_eq!(layout.spans[0], (0, 0..7));
        assert_eq!(
            kinds
                .iter()
                .filter(|k| matches!(k, RowKind::Card { .. }))
                .count(),
            CARD_ROWS
        );
    }

    #[test]
    fn rows_before_the_first_block_are_plain() {
        use MarkKind::{Input, Prompt};
        let cells = extents(&[(Prompt, 1, 3, 0), (Prompt, 1, 3, 1), (Input, 1, 3, 2)]);
        let blocks = build_blocks(&cells, |_| {
            Some(MarkInfo {
                started_ms: Some(1),
                ..Default::default()
            })
        });
        let layout = layout(&blocks, 0, 4, |l| l == 2, |_| false);
        let plain: Vec<_> = layout
            .rows
            .iter()
            .filter(|r| r.kind == RowKind::Plain)
            .map(|r| r.line)
            .collect();
        assert_eq!(plain, [0, 1]);
        assert_eq!(layout.row_of_line(1), Some(1));
        assert_eq!(layout.prompt, None);
    }

    #[test]
    fn multi_row_commands_continue_below_the_prompt_glyph() {
        use MarkKind::{Input, Prompt};
        let cells = extents(&[
            (Prompt, 1, 0, 0),
            (Prompt, 1, 0, 1),
            (Input, 1, 0, 2),
            (Input, 1, 1, 5),
        ]);
        let blocks = build_blocks(&cells, |_| {
            Some(MarkInfo {
                started_ms: Some(1),
                ..Default::default()
            })
        });
        let layout = layout(&blocks, 0, 3, |_| false, |_| false);
        assert_eq!(layout.rows[1].kind, RowKind::Command { first: true });
        assert_eq!(layout.rows[2].kind, RowKind::Command { first: false });
        assert_eq!(layout.rows[2].from_col, 0);
        assert_eq!(layout.rows[3].line, 2);
    }

    #[test]
    fn window_sticks_to_the_bottom() {
        assert_eq!(window(10, 4, 0), 6..10);
        assert_eq!(window(10, 4, 3), 3..7);
        assert_eq!(window(10, 4, 99), 0..4);
        assert_eq!(window(2, 4, 5), 0..2);
    }

    #[test]
    fn command_names() {
        assert_eq!(
            command_name("cargo watch -x test").as_deref(),
            Some("watch")
        );
        assert_eq!(command_name("sleep 30").as_deref(), Some("sleep"));
        assert_eq!(
            command_name("FOO=1 sudo -E ./run.sh x").as_deref(),
            Some("run.sh")
        );
        assert_eq!(command_name("npm run dev").as_deref(), Some("dev"));
        assert_eq!(command_name("git").as_deref(), Some("git"));
        assert_eq!(command_name("/usr/bin/vim a").as_deref(), Some("vim"));
        assert_eq!(command_name("   "), None);
    }

    #[test]
    fn durations_and_paths() {
        assert_eq!(format_duration(30), "0.03s");
        assert_eq!(format_duration(4800), "4.8s");
        assert_eq!(format_duration(23_400), "23s");
        assert_eq!(format_duration(134_000), "2m 14s");
        let home = std::path::Path::new("/Users/me");
        assert_eq!(short_path("/Users/me/dev".as_ref(), Some(home)), "~/dev");
        assert_eq!(short_path("/Users/me".as_ref(), Some(home)), "~");
        assert_eq!(short_path("/tmp".as_ref(), Some(home)), "/tmp");
    }
}
