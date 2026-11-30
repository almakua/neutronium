use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use alacritty_terminal::{
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    term::{Term, TermMode, cell::Flags},
    vte::ansi::{Color, NamedColor},
};
use gpui::{
    Bounds, BoxShadow, Context, Hsla, Path as GpuiPath, PathBuilder, Pixels, Point as GpuiPoint,
    SharedString, Task, point, px, size,
};
use theme::{Theme, mix, with_alpha};

use crate::{
    blocks::{
        Block, BlockState, Extents, Layout, RowKind, build_blocks, command_name, format_duration,
        layout, parse_link, short_path, window,
    },
    pty::Proxy,
    terminal::Terminal,
};

const PAD_L: f32 = 12.;
const PAD_T: f32 = 8.;
const PAD_B: f32 = 8.;
// space between content and the right edge
const PAD_R: f32 = 14.;
const TRACK_W: f32 = 12.;
const COL_GAP: f32 = 10.;
const NODE: f32 = 10.;
const MAX_PROMPT_ROWS: usize = 6;
const PULSE: Duration = Duration::from_millis(1800);
const BLINK: Duration = Duration::from_millis(1100);
const SOLID_AFTER_KEY: Duration = Duration::from_millis(500);

// how a row is coloured when the program asked for the default colour
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Plain,
    Output,
    Command,
    Prompt,
}

// a grid line drawn on screen: where its first drawn cell sits and which columns show
#[derive(Clone, Copy)]
pub(crate) struct RowSpec {
    pub y: Pixels,
    // x of the column `from_col`
    pub x0: Pixels,
    pub line: i32,
    pub from_col: usize,
    pub tone: Tone,
}

// painted around the cells
pub(crate) enum Deco {
    Quad(gpui::PaintQuad),
    Shadow {
        bounds: Bounds<Pixels>,
        radius: Pixels,
        shadows: Vec<BoxShadow>,
    },
    Text {
        origin: GpuiPoint<Pixels>,
        text: SharedString,
        size: Pixels,
        color: Hsla,
        bold: bool,
        // origin is the right edge instead of the left one
        right: bool,
    },
    Path(GpuiPath<Pixels>, Hsla),
    // a badge symbol in the display font, centred in the bounds
    Symbol {
        bounds: Bounds<Pixels>,
        text: SharedString,
        size: Pixels,
        color: Hsla,
    },
}

pub(crate) struct BlockCache {
    version: u64,
    seq: u64,
    pub blocks: Vec<Block>,
    pub layout: Layout,
    // last grid line with content, the cursor line at least
    pub last_line: i32,
}

pub(crate) struct BlockView {
    pub cache: Option<BlockCache>,
    // rows scrolled up from the bottom
    pub scroll: usize,
    last_total: usize,
    // git branch of every block, looked up when it first shows
    branches: HashMap<u32, Option<String>>,
    pub last_key: Instant,
    pub last_render: Instant,
    // the rows drawn by the last frame, for hit testing
    pub specs: Vec<RowSpec>,
    // the last frame drew blocks
    pub drawn: bool,
    // rows that fit in the pane, the inline input included
    pub fit: usize,
    // rows the inline input takes after the last block
    pub input_rows: usize,
    // blocks whose end was already reported
    pub announced: std::collections::HashSet<u32>,
    // focus buttons of tether cards drawn by the last frame
    pub hits: Vec<(Bounds<Pixels>, u32)>,
    pub anim: Option<Task<()>>,
    // how soon the next frame is wanted, none when nothing moves
    pub anim_every: Option<Duration>,
    epoch: Instant,
}

impl Default for BlockView {
    fn default() -> Self {
        Self {
            cache: None,
            scroll: 0,
            last_total: 0,
            branches: HashMap::new(),
            last_key: Instant::now(),
            last_render: Instant::now(),
            specs: Vec::new(),
            drawn: false,
            fit: 1,
            input_rows: 0,
            announced: Default::default(),
            hits: Vec::new(),
            anim: None,
            anim_every: None,
            epoch: Instant::now(),
        }
    }
}

// everything block mode adds to a frame
pub(crate) struct Scene {
    pub specs: Vec<RowSpec>,
    pub back: Vec<Deco>,
    pub front: Vec<Deco>,
    // the prompt caret is on, in grid coordinates
    pub caret: Option<Point>,
}

fn row_blank(term: &Term<Proxy>, line: i32) -> bool {
    let row = &term.grid()[Line(line)];
    (0..term.columns()).all(|c| {
        let cell = &row[Column(c)];
        (cell.c == ' ' || cell.c == '\0') && cell.bg == Color::Named(NamedColor::Background)
    })
}

// plain text of a grid line from a column on, spacers skipped
pub(crate) fn line_text(term: &Term<Proxy>, line: i32, from: usize) -> String {
    let row = &term.grid()[Line(line)];
    let mut text = String::new();
    for c in from..term.columns() {
        let cell = &row[Column(c)];
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }
        text.push(if cell.c == '\0' { ' ' } else { cell.c });
    }
    text.trim_end().to_string()
}

// the branch a directory is on, read from the nearest `.git/HEAD`
pub(crate) fn git_branch(dir: &Path) -> Option<String> {
    let mut dir = Some(dir);
    while let Some(d) = dir {
        let dot_git = d.join(".git");
        let git_dir = if dot_git.is_file() {
            let text = std::fs::read_to_string(&dot_git).ok()?;
            let target = text.strip_prefix("gitdir:")?.trim();
            let target = PathBuf::from(target);
            Some(if target.is_absolute() {
                target
            } else {
                d.join(target)
            })
        } else {
            dot_git.is_dir().then_some(dot_git)
        };
        if let Some(git_dir) = git_dir {
            let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
            let head = head.trim();
            return Some(match head.strip_prefix("ref: refs/heads/") {
                Some(name) => name.to_string(),
                None => head.chars().take(7).collect(),
            });
        }
        dir = d.parent();
    }
    None
}

impl Terminal {
    // block view is on: a shell with the integration, no full screen program, no mouse
    // reporting and at least one block to show
    pub(crate) fn blocks_active(&self) -> bool {
        self.blocks_sizing() && self.bv.cache.as_ref().is_some_and(|c| !c.blocks.is_empty())
    }

    // the pty size follows the block layout whenever blocks can be drawn, never the grid
    // content, else a prompt redraw that briefly wipes the marks would resize in a loop
    pub(crate) fn blocks_sizing(&self) -> bool {
        self.task_spec().is_none()
            && self.shared.integrated.load(Ordering::SeqCst)
            && !self
                .mode()
                .intersects(TermMode::ALT_SCREEN | TermMode::MOUSE_MODE)
    }

    // looks at the grid again when something changed since the last time
    pub(crate) fn refresh_blocks(&mut self) {
        if !self.shared.integrated.load(Ordering::SeqCst) {
            return;
        }
        let seq = self.shared.mark_seq.load(Ordering::SeqCst);
        if let Some(cache) = &self.bv.cache
            && cache.version == self.grid_version
            && cache.seq == seq
        {
            return;
        }
        let term = self.term.lock();
        let (top, bottom) = (term.topmost_line().0, term.bottommost_line().0);
        let cols = term.columns();
        let mut extents = Extents::default();
        for line in top..=bottom {
            let row = &term.grid()[Line(line)];
            for c in 0..cols {
                if let Some(link) = row[Column(c)].hyperlink()
                    && let Some((kind, id)) = parse_link(link.uri())
                {
                    extents.add(kind, id, line, c);
                }
            }
        }
        let mut blocks = build_blocks(&extents, |id| self.shared.mark_info(id));
        let tethered: Vec<u32> = self.tethers.iter().map(|t| t.block).collect();
        for block in &mut blocks {
            block.editor = tethered.contains(&block.id);
        }
        let cursor = term.grid().cursor.point.line.0;
        let mut last_line = bottom;
        while last_line > cursor && row_blank(&term, last_line) {
            last_line -= 1;
        }
        let last_line = last_line.max(cursor);
        let lay = layout(
            &blocks,
            top,
            last_line,
            |l| row_blank(&term, l),
            |id| tethered.contains(&id),
        );
        let running = blocks
            .iter()
            .rev()
            .find(|b| b.state != BlockState::Prompt)
            .filter(|b| b.state == BlockState::Running)
            .and_then(|b| {
                let (line, col) = b.input?;
                let end = b.input_end.unwrap_or(line);
                let text: Vec<String> = (line..=end)
                    .map(|l| line_text(&term, l, if l == line { col } else { 0 }))
                    .collect();
                command_name(&text.join(" "))
            });
        drop(term);
        for block in &blocks {
            self.bv
                .branches
                .entry(block.id)
                .or_insert_with(|| block.cwd.as_deref().and_then(git_branch));
        }
        if self.bv.branches.len() > 4 * blocks.len() + 64 {
            let keep: Vec<u32> = blocks.iter().map(|b| b.id).collect();
            self.bv.branches.retain(|id, _| keep.contains(id));
        }
        self.running_command = running;
        self.bv.cache = Some(BlockCache {
            version: self.grid_version,
            seq,
            blocks,
            layout: lay,
            last_line,
        });
    }

    // the columns and rows the pty gets in block mode
    pub(crate) fn block_grid(&self, bounds: Bounds<Pixels>) -> (usize, usize) {
        let content_w = bounds.size.width - px(PAD_L + TRACK_W + COL_GAP + PAD_R);
        let cols = ((content_w / self.cell_w) as usize).max(2);
        let rows = (((bounds.size.height - px(PAD_T + PAD_B)) / self.line_h) as usize).max(1);
        (cols, rows)
    }

    // scrolls so the grid line is on screen
    pub(crate) fn block_scroll_to_line(&mut self, line: i32) {
        let Some(cache) = &self.bv.cache else {
            return;
        };
        let total = cache.layout.rows.len() + self.bv.input_rows;
        if let Some(row) = cache.layout.row_of_line(line) {
            self.bv.scroll = (total - row).saturating_sub(self.bv.fit / 2 + 1);
        }
    }

    pub(crate) fn block_scroll(&mut self, scroll: Scroll) {
        let fit = self.bv.fit.max(2);
        let current = self.bv.scroll as i32;
        self.bv.scroll = match scroll {
            Scroll::Delta(n) => (current + n).max(0) as usize,
            Scroll::PageUp => self.bv.scroll + fit - 1,
            Scroll::PageDown => self.bv.scroll.saturating_sub(fit - 1),
            Scroll::Top => usize::MAX / 4,
            Scroll::Bottom => 0,
        };
    }

    // the text typed at the prompt
    pub(crate) fn prompt_text(&self) -> Option<String> {
        let cache = self.bv.cache.as_ref()?;
        let prompt = cache.layout.prompt?;
        let term = self.term.lock();
        let cursor = term.grid().cursor.point.line.0;
        let end = cursor.max(prompt.line).min(prompt.line + 40);
        let rows: Vec<String> = (prompt.line..=end)
            .map(|l| line_text(&term, l, if l == prompt.line { prompt.col } else { 0 }))
            .collect();
        Some(rows.join(" ").trim().to_string())
    }

    // the text of the selection in block mode: only rows that are drawn, prompts stay out
    pub(crate) fn block_selection_text(&self) -> Option<String> {
        let cache = self.bv.cache.as_ref()?;
        let term = self.term.lock();
        let range = term.selection.as_ref()?.to_range(&term)?;
        let cols = term.columns();
        let mut out = String::new();
        for row in &cache.layout.rows {
            if !matches!(
                row.kind,
                RowKind::Plain | RowKind::Command { .. } | RowKind::Output
            ) || row.line < range.start.line.0
                || row.line > range.end.line.0
            {
                continue;
            }
            let from = if row.line == range.start.line.0 {
                range.start.column.0
            } else {
                0
            }
            .max(row.from_col);
            let to = if row.line == range.end.line.0 {
                range.end.column.0
            } else {
                cols - 1
            };
            if from > to {
                continue;
            }
            let grid_row = &term.grid()[Line(row.line)];
            let mut text = String::new();
            for c in from..=to.min(cols - 1) {
                let cell = &grid_row[Column(c)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                text.push(if cell.c == '\0' { ' ' } else { cell.c });
                text.extend(cell.zerowidth().unwrap_or_default());
            }
            let wrapped = grid_row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
            if wrapped && to == cols - 1 {
                out.push_str(&text);
            } else {
                out.push_str(text.trim_end());
                out.push('\n');
            }
        }
        while out.ends_with('\n') {
            out.pop();
        }
        (!out.is_empty()).then_some(out)
    }

    // grid cell under a window position, through the rows drawn by the last frame
    pub(crate) fn grid_point_at(&self, position: GpuiPoint<Pixels>) -> Option<(Point, Side)> {
        if !self.bv.drawn {
            let (col, row, side) = self.cell_at(position);
            let offset = self.term.lock().grid().display_offset();
            let point =
                alacritty_terminal::term::viewport_to_point(offset, Point::new(row, Column(col)));
            return Some((point, side));
        }
        let specs = &self.bv.specs;
        let spec = specs
            .iter()
            .find(|s| position.y >= s.y && position.y < s.y + self.line_h)
            .or_else(|| {
                specs.iter().min_by(|a, b| {
                    let dist = |s: &RowSpec| {
                        let mid = s.y + self.line_h / 2.;
                        f32::from((mid - position.y).abs())
                    };
                    dist(a).total_cmp(&dist(b))
                })
            })?;
        let cols = self.grid_size.0;
        let x = ((position.x - spec.x0) / self.cell_w).max(0.0);
        let col = (spec.from_col + x as usize).min(cols - 1);
        let side = if x.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        Some((Point::new(Line(spec.line), Column(col)), side))
    }

    // what moves on screen and how often a frame is wanted for it
    fn animation_interval(&self) -> Option<Duration> {
        self.bv.anim_every
    }

    // keeps a timer going while something animates, it ends by itself once nothing does
    pub(crate) fn drive_animation(&mut self, cx: &mut Context<Self>) {
        self.bv.last_render = Instant::now();
        if self.bv.anim_every.is_none() || self.bv.anim.is_some() {
            return;
        }
        self.bv.anim = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(Some(wait)) = this.read_with(cx, |t, _| t.animation_interval()) else {
                    break;
                };
                cx.background_executor().timer(wait).await;
                let again = this.update(cx, |t, cx| {
                    let hidden = t.bv.last_render.elapsed() > Duration::from_secs(2);
                    if hidden || t.animation_interval().is_none() {
                        t.bv.anim = None;
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !again.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    // rows, decorations and caret of the block view for this frame
    pub(crate) fn block_scene(
        &mut self,
        bounds: Bounds<Pixels>,
        theme: &Theme,
        focused: bool,
        cursor: Point,
    ) -> Scene {
        let (cell_w, line_h) = (self.cell_w, self.line_h);
        let fs = self.font_size;
        let small = (fs * 0.9).round();
        let small_w = |text: &str| cell_w * (small / fs) * text.chars().count() as f32;
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let now_ms = self.shared.now_ms();

        let mut scene = Scene {
            specs: Vec::new(),
            back: Vec::new(),
            front: Vec::new(),
            caret: None,
        };
        let Some(cache) = self.bv.cache.as_ref() else {
            return scene;
        };
        let lay = &cache.layout;
        let blocks = &cache.blocks;

        // the live input is drawn inline after the last block, like a block of its own
        let prompt_rows = lay.prompt.map_or(0, |p| {
            ((cursor.line.0.max(cache.last_line) - p.line + 1).max(1) as usize).min(MAX_PROMPT_ROWS)
        });
        self.bv.input_rows = prompt_rows;
        let area_top = bounds.origin.y + px(PAD_T);
        let area_bottom = bounds.origin.y + bounds.size.height - px(PAD_B);
        let fit = (((area_bottom - area_top) / line_h) as usize).max(1);
        self.bv.fit = fit;

        let blocks_total = lay.rows.len();
        let total = blocks_total + prompt_rows;
        if self.bv.scroll > 0 && blocks_total > self.bv.last_total {
            self.bv.scroll += blocks_total - self.bv.last_total;
        }
        self.bv.last_total = blocks_total;
        self.bv.scroll = self.bv.scroll.min(total.saturating_sub(fit));
        let win = window(total, fit, self.bv.scroll);

        let track_x = bounds.origin.x + px(PAD_L + TRACK_W / 2.);
        let content_x = bounds.origin.x + px(PAD_L + TRACK_W + COL_GAP);
        let row_y = |i: usize| area_top + line_h * (i - win.start) as f32;
        let font_pad = (line_h - small * 1.3) / 2.;
        let _ = font_pad;

        // cloud chamber tracks behind everything
        self.chamber(bounds, theme, &mut scene.back);

        let running_pulse = {
            let t = self.bv.epoch.elapsed().as_secs_f32() % PULSE.as_secs_f32();
            t / PULSE.as_secs_f32()
        };
        let mut animating: Option<Duration> = None;
        let mut hits: Vec<(Bounds<Pixels>, u32)> = Vec::new();

        for i in win.clone().filter(|i| *i < blocks_total) {
            let row = lay.rows[i];
            let y = row_y(i);
            match row.kind {
                RowKind::Plain | RowKind::Output => scene.specs.push(RowSpec {
                    y,
                    x0: content_x,
                    line: row.line,
                    from_col: row.from_col,
                    tone: if row.kind == RowKind::Plain {
                        Tone::Plain
                    } else {
                        Tone::Output
                    },
                }),
                RowKind::Command { first } => {
                    if first {
                        scene.front.push(Deco::Text {
                            origin: point(content_x, y),
                            text: "\u{276f}".into(),
                            size: fs,
                            color: theme.focus,
                            bold: false,
                            right: false,
                        });
                    }
                    scene.specs.push(RowSpec {
                        y,
                        x0: content_x + cell_w * 2.,
                        line: row.line,
                        from_col: row.from_col,
                        tone: Tone::Command,
                    });
                }
                RowKind::Meta => {
                    let Some(block) = row.block.map(|b| &blocks[b]) else {
                        continue;
                    };
                    // right side first: status word, then the duration before it
                    let right_edge = bounds.origin.x + bounds.size.width - px(PAD_R);
                    let (word, color) = match (block.state, block.exit) {
                        (BlockState::Running, _) => ("running".to_string(), theme.focus),
                        _ if block.editor => ("editor".to_string(), theme.focus),
                        (_, Some(0)) => ("exit 0".to_string(), theme.task_success),
                        (_, Some(code)) => (format!("exit {code}"), theme.task_failed),
                        _ => (String::new(), theme.subtle_fg),
                    };
                    let mut edge = right_edge;
                    if !word.is_empty() {
                        let w = small_w(&word);
                        scene.front.push(Deco::Text {
                            origin: point(edge, y),
                            text: word.into(),
                            size: small,
                            color,
                            bold: false,
                            right: true,
                        });
                        edge -= w + px(10.);
                    }
                    if block.state == BlockState::Done
                        && let Some(ms) = block.duration_ms(now_ms)
                    {
                        let duration = if block.editor {
                            "instant".to_string()
                        } else {
                            format_duration(ms)
                        };
                        let w = small_w(&duration);
                        scene.front.push(Deco::Text {
                            origin: point(edge, y),
                            text: duration.into(),
                            size: small,
                            color: theme.subtle_fg,
                            bold: false,
                            right: true,
                        });
                        edge -= w + px(10.);
                    }
                    // left side: cwd clipped from the left and branch, never under the right side
                    let char_w = small_w("m").max(px(1.));
                    let mut x = content_x;
                    let branch = self.bv.branches.get(&block.id).cloned().flatten();
                    let branch_w = branch.as_ref().map_or(px(0.), |b| small_w(b) + px(10.));
                    if let Some(cwd) = &block.cwd {
                        let room = edge - x - branch_w;
                        let max = (f32::from(room) / f32::from(char_w)).floor().max(0.) as usize;
                        let path = clip_left(&short_path(cwd, home.as_deref()), max);
                        if !path.is_empty() {
                            let w = small_w(&path);
                            scene.front.push(Deco::Text {
                                origin: point(x, y),
                                text: path.into(),
                                size: small,
                                color: mix(theme.subtle_fg, theme.fg, 0.35),
                                bold: false,
                                right: false,
                            });
                            x += w + px(10.);
                        }
                    }
                    if let Some(branch) = branch
                        && x + branch_w <= edge
                    {
                        scene.front.push(Deco::Text {
                            origin: point(x, y),
                            text: branch.into(),
                            size: small,
                            color: theme.task_success,
                            bold: false,
                            right: false,
                        });
                    }
                }
                RowKind::Card { part } => {
                    if part != 0 {
                        continue;
                    }
                    let Some(block) = row.block.map(|b| &blocks[b]) else {
                        continue;
                    };
                    let Some(card) = self.tethers.iter().find(|t| t.block == block.id) else {
                        continue;
                    };
                    let right = bounds.origin.x + bounds.size.width - px(PAD_R);
                    let top = y + px(3.);
                    let height = line_h * crate::blocks::CARD_ROWS as f32 - px(6.);
                    let frame = Bounds::new(point(content_x, top), size(right - content_x, height));
                    let accent = if card.closed {
                        theme.faint_fg
                    } else {
                        theme.focus
                    };
                    scene.back.push(Deco::Quad(gpui::quad(
                        frame,
                        px(8.),
                        with_alpha(accent, 0.07),
                        px(1.),
                        with_alpha(accent, 0.4),
                        gpui::BorderStyle::Solid,
                    )));
                    let mid = top + height / 2.;
                    let text_y = mid - line_h / 2.;
                    let badge = Bounds::new(
                        point(content_x + px(12.), mid - px(10.)),
                        size(px(20.), px(20.)),
                    );
                    scene.front.push(Deco::Quad(gpui::quad(
                        badge,
                        px(5.),
                        with_alpha(card.accent, 0.13),
                        px(1.),
                        card.accent,
                        gpui::BorderStyle::Solid,
                    )));
                    scene.front.push(Deco::Symbol {
                        bounds: badge,
                        text: card.badge.clone().into(),
                        size: px(10.),
                        color: card.accent,
                    });
                    let mut x = badge.origin.x + px(20. + 10.);
                    scene.front.push(Deco::Text {
                        origin: point(x, text_y),
                        text: card.place.clone().into(),
                        size: small,
                        color: theme.fg,
                        bold: false,
                        right: false,
                    });
                    x += small_w(&card.place) + px(10.);
                    scene.front.push(Deco::Text {
                        origin: point(x, text_y),
                        text: card.text.clone().into(),
                        size: small,
                        color: if card.closed {
                            theme.faint_fg
                        } else {
                            mix(theme.subtle_fg, theme.fg, 0.35)
                        },
                        bold: false,
                        right: false,
                    });
                    if !card.closed {
                        let label = "focus";
                        let w = small_w(label) + px(18.);
                        let h = small * 1.3 + px(4.);
                        let button =
                            Bounds::new(point(right - px(12.) - w, mid - h / 2.), size(w, h));
                        scene.front.push(Deco::Quad(gpui::quad(
                            button,
                            px(6.),
                            gpui::transparent_black(),
                            px(1.),
                            theme.surface2,
                            gpui::BorderStyle::Solid,
                        )));
                        scene.front.push(Deco::Text {
                            origin: point(button.origin.x + px(9.), text_y),
                            text: label.into(),
                            size: small,
                            color: theme.focus,
                            bold: false,
                            right: false,
                        });
                        hits.push((button, block.id));
                    }
                }
                RowKind::Gap => {}
            }
        }

        // the track: a line through consecutive blocks and a node per block
        let last_span = lay.spans.len().saturating_sub(1);
        for (n, (bi, span)) in lay.spans.iter().enumerate() {
            if span.end <= win.start || span.start >= win.end {
                continue;
            }
            let block = &blocks[*bi];
            let node_top = |y: Pixels| y + (line_h - px(NODE)) / 2.;
            let first_visible = span.start.max(win.start);
            let last_visible = span.end.min(win.end) - 1;
            let mut line_from = row_y(first_visible);
            if span.start >= win.start {
                line_from = node_top(row_y(span.start)) + px(NODE + 3.);
            }
            let line_to = row_y(last_visible) + line_h;
            if n < last_span && line_to > line_from {
                scene.back.push(Deco::Quad(gpui::fill(
                    Bounds::new(
                        point(track_x - px(1.), line_from),
                        size(px(2.), line_to - line_from),
                    ),
                    theme.surface0,
                )));
            }
            if span.start < win.start {
                continue;
            }
            let node = Bounds::new(
                point(track_x - px(NODE / 2.), node_top(row_y(span.start))),
                size(px(NODE), px(NODE)),
            );
            let (fill, glow) = match (block.state, block.exit) {
                (BlockState::Running, _) => (theme.focus, None),
                (_, Some(0)) => (theme.task_success, Some(theme.task_success)),
                (_, Some(_)) => (theme.task_failed, Some(theme.task_failed)),
                _ => (theme.surface2, None),
            };
            let radius = px(NODE / 2.);
            if let Some(color) = glow {
                scene.back.push(Deco::Shadow {
                    bounds: node,
                    radius,
                    shadows: vec![BoxShadow {
                        color: with_alpha(color, 0.4),
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(10.),
                        spread_radius: px(0.),
                    }],
                });
            }
            if block.state == BlockState::Running {
                // the ring grows and fades during the first 60% of the cycle
                let p = (running_pulse / 0.6).min(1.0);
                if p < 1.0 {
                    scene.back.push(Deco::Shadow {
                        bounds: node,
                        radius,
                        shadows: vec![BoxShadow {
                            color: with_alpha(theme.focus, 0.6 * (1.0 - p)),
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(0.),
                            spread_radius: px(7. * p),
                        }],
                    });
                }
                if focused || self.window_active {
                    animating = Some(Duration::from_millis(33));
                }
            }
            if block.editor {
                scene.back.push(Deco::Quad(gpui::quad(
                    node,
                    radius,
                    theme.crust,
                    px(2.),
                    theme.focus,
                    gpui::BorderStyle::Solid,
                )));
            } else {
                scene.back.push(Deco::Quad(gpui::quad(
                    node,
                    radius,
                    fill,
                    px(0.),
                    fill,
                    gpui::BorderStyle::Solid,
                )));
            }
        }

        // the inline input, no box: a track slot and `❯` then the typed text
        if let Some(prompt) = lay.prompt {
            let active = focused && self.window_active;
            let first = blocks_total.max(win.start);
            if first < win.end {
                let y = row_y(first);
                if first == blocks_total {
                    let dot = px(6.);
                    scene.back.push(Deco::Quad(gpui::quad(
                        Bounds::new(
                            point(track_x - dot / 2., y + (line_h - dot) / 2.),
                            size(dot, dot),
                        ),
                        dot / 2.,
                        gpui::transparent_black(),
                        px(1.5),
                        theme.surface2,
                        gpui::BorderStyle::Solid,
                    )));
                    scene.front.push(Deco::Text {
                        origin: point(content_x, y),
                        text: "\u{276f}".into(),
                        size: fs,
                        color: if active { theme.focus } else { theme.faint_fg },
                        bold: false,
                        right: false,
                    });
                }
            }
            for r in 0..prompt_rows {
                let ix = blocks_total + r;
                if !win.contains(&ix) {
                    continue;
                }
                scene.specs.push(RowSpec {
                    y: row_y(ix),
                    x0: content_x + cell_w * 2.,
                    line: prompt.line + r as i32,
                    from_col: if r == 0 { prompt.col } else { 0 },
                    tone: Tone::Prompt,
                });
            }
            let caret_row = (cursor.line.0 - prompt.line).clamp(0, prompt_rows as i32 - 1) as usize;
            let caret_visible = win.contains(&(blocks_total + caret_row));
            if active {
                let idle = self.bv.last_key.elapsed();
                let on = idle < SOLID_AFTER_KEY
                    || (idle - SOLID_AFTER_KEY).as_millis() % BLINK.as_millis()
                        < BLINK.as_millis() / 2;
                if on && caret_visible {
                    scene.caret = Some(cursor);
                }
                // solid right after a key, then every half period
                animating = animating.or(Some(Duration::from_millis(if idle < SOLID_AFTER_KEY {
                    (SOLID_AFTER_KEY - idle).as_millis() as u64 + 5
                } else {
                    let phase = (idle - SOLID_AFTER_KEY).as_millis() % BLINK.as_millis();
                    let half = BLINK.as_millis() / 2;
                    (if phase < half {
                        half - phase
                    } else {
                        BLINK.as_millis() - phase
                    }) as u64
                        + 5
                })));
            }
        }
        self.bv.hits = hits;
        self.bv.anim_every = animating.filter(|_| self.window_active);
        scene
    }

    // faint particle tracks stretched over the pane
    fn chamber(&self, bounds: Bounds<Pixels>, theme: &Theme, out: &mut Vec<Deco>) {
        let sx = f32::from(bounds.size.width) / 744.;
        let sy = f32::from(bounds.size.height) / 740.;
        let at = |x: f32, y: f32| point(bounds.origin.x + px(x * sx), bounds.origin.y + px(y * sy));
        let mut curve = |color: Hsla, alpha: f32, from: (f32, f32), segs: &[[(f32, f32); 3]]| {
            let mut b = PathBuilder::stroke(px(1.5));
            b.move_to(at(from.0, from.1));
            for s in segs {
                b.cubic_bezier_to(at(s[2].0, s[2].1), at(s[0].0, s[0].1), at(s[1].0, s[1].1));
            }
            if let Ok(path) = b.build() {
                out.push(Deco::Path(path, with_alpha(color, alpha)));
            }
        };
        // the second segment of the first track is an SVG `S`, its first control point
        // is the reflection of the previous one
        curve(
            theme.focus,
            0.12,
            (730., 40.),
            &[
                [(590., 70.), (510., 190.), (550., 340.)],
                [(590., 490.), (690., 570.), (630., 740.)],
            ],
        );
        curve(
            theme.diag_info,
            0.09,
            (690., 30.),
            &[
                [(630., 130.), (590., 210.), (470., 270.)],
                [(350., 330.), (300., 310.), (220., 430.)],
            ],
        );
        curve(
            theme.prompt,
            0.12,
            (744., 430.),
            &[[(640., 440.), (580., 480.), (550., 570.)]],
        );
        for (r, alpha) in [(38., 0.08), (74., 0.05)] {
            let mut b = PathBuilder::stroke(px(1.));
            let steps = 48;
            for k in 0..=steps {
                let a = k as f32 / steps as f32 * std::f32::consts::TAU;
                let p = at(550. + r * a.cos(), 340. + r * a.sin());
                if k == 0 {
                    b.move_to(p);
                } else {
                    b.line_to(p);
                }
            }
            b.close();
            if let Ok(path) = b.build() {
                out.push(Deco::Path(path, with_alpha(theme.focus, alpha)));
            }
        }
    }

    pub(crate) fn mark_grid_dirty(&mut self) {
        self.grid_version = self.grid_version.wrapping_add(1);
    }
}

// keeps the end of a path within `max` chars, with a leading ellipsis when cut
fn clip_left(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    if max < 2 {
        return String::new();
    }
    let tail: String = text.chars().skip(count - (max - 1)).collect();
    format!("\u{2026}{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("neu-branch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn branch_from_head_in_a_parent() {
        let root = temp("a");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/feature/x\n").unwrap();
        std::fs::create_dir_all(root.join("src/deep")).unwrap();
        assert_eq!(
            git_branch(&root.join("src/deep")).as_deref(),
            Some("feature/x")
        );
        std::fs::write(root.join(".git/HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(git_branch(&root).as_deref(), Some("0123456"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn branch_from_a_worktree_file() {
        let root = temp("b");
        let real = root.join("real-git");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("HEAD"), "ref: refs/heads/wt\n").unwrap();
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join(".git"), "gitdir: ../real-git\n").unwrap();
        assert_eq!(git_branch(&work).as_deref(), Some("wt"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_repository_no_branch() {
        let root = temp("c");
        assert_eq!(git_branch(&root), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn long_paths_keep_their_end() {
        assert_eq!(clip_left("~/dev/x", 10), "~/dev/x");
        assert_eq!(clip_left("/a/b/c/d", 5), "\u{2026}/c/d");
        assert_eq!(clip_left("/a/b", 1), "");
    }
}

#[cfg(test)]
mod replay {
    use super::*;
    use crate::blocks::{MarkInfo, MarkKind};
    use crate::osc::{Event, OscFilter};
    use alacritty_terminal::{
        event::VoidListener,
        term::{Config as TermConfig, test::TermSize},
        vte::ansi::Processor,
    };

    // feeds a recorded pty stream through the filter and the parser, prints the block layout
    #[test]
    #[ignore]
    fn replay_recording() {
        let Ok(path) = std::env::var("REPLAY") else { return };
        let data = std::fs::read(path).unwrap();
        let mut term = Term::new(TermConfig::default(), &TermSize::new(69, 28), VoidListener);
        let mut parser: Processor = Processor::new();
        let mut filter = OscFilter::default();
        let mut info: std::collections::HashMap<u32, MarkInfo> = Default::default();
        for chunk in data.chunks(97) {
            let mut out = Vec::new();
            for ev in filter.feed(chunk, &mut out) {
                match ev {
                    Event::Mark(MarkKind::Command, id) => {
                        info.entry(id).or_default().started_ms = Some(1)
                    }
                    Event::End { id, exit } => {
                        let e = info.entry(id).or_default();
                        e.ended_ms = Some(2);
                        e.exit = exit;
                    }
                    _ => {}
                }
            }
            parser.advance(&mut term, &out);
        }
        let (top, bottom) = (term.topmost_line().0, term.bottommost_line().0);
        let mut extents = Extents::default();
        for line in top..=bottom {
            let row = &term.grid()[Line(line)];
            let mut text = String::new();
            for c in 0..term.columns() {
                text.push(row[Column(c)].c);
                if let Some(link) = row[Column(c)].hyperlink()
                    && let Some((kind, id)) = parse_link(link.uri())
                {
                    extents.add(kind, id, line, c);
                }
            }
            if !text.trim().is_empty() {
                println!("{line:4} |{}", text.trim_end());
            }
        }
        let blocks = build_blocks(&extents, |id| info.get(&id).cloned());
        for b in &blocks {
            println!("block {} start {} input {:?} end {:?} {:?}", b.id, b.start, b.input, b.input_end, b.state);
        }
    }
}
