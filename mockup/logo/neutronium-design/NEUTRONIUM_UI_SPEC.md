# Neutronium — UI spec (reference mockup "I")

> Start with `PROMPT_FOR_CLAUDE_CODE.md` if you are an agent implementing this.

Terminal-centric IDE written in Rust. This document describes ONE screen, pixel-level, so it can be reproduced exactly. It is framework-agnostic: use the values, not the HTML.

**Files in this package** (paths relative to this folder)
- `screenshots/neutronium-full.png` — the whole screen at 2x (1440×900 logical px). Ground truth for how it should look.
- `screenshots/detail-tab-strip.png`, `detail-terminal.png`, `detail-editor.png` — 2x crops.
- `reference/neutronium-reference.html` — the mockup as plain HTML/CSS. Open it in a browser, inspect any element to read exact values. It loads JetBrains Mono and Space Grotesk from Google Fonts; the PNGs were rendered without those fonts (fallback fonts), so glyph widths in the PNGs are slightly off. Trust the numbers in this spec for metrics.
- `assets/logo/neutronium-logo.svg` — the logo, vector source (section 4.1). Also `neutronium-logo-2048-transparent.png`, and `neutronium-logo-on-crust.svg` / `neutronium-logo-2048-on-crust.png` (same mark on `#11111b` with margin, for app icon / avatar). The mark uses semi-transparent strokes designed for dark backgrounds.

All sizes are logical px at 1x. Window reference size: **1440×900**. Theme: **Catppuccin Mocha**.

---

## 1. Design principles (what makes it recognisable)

1. **The terminal is the primary surface.** Editors are secondary and always *born from* a terminal command.
2. **Tabs are periodic-table element tiles**: atomic number, two-letter symbol, kind, name.
3. **Command blocks hang on a vertical "particle track"**: a thin line with one node per command, coloured by exit status.
4. **The only pink thing is the active prompt.** Its outline + glow says "you type here".
5. Terminal pane is **pure black (crust)**; editor pane is one step lighter (mantle).
6. Logo = atom/orbit mark (section 4.1).

Never: emoji, gradient washes, drop shadows other than the glows listed, rounded corners other than the radii listed.

---

## 2. Design tokens

### 2.1 Catppuccin Mocha

| token | hex | | token | hex |
|---|---|---|---|---|
| crust | `#11111b` | | rosewater | `#f5e0dc` |
| mantle | `#181825` | | flamingo | `#f2cdcd` |
| base | `#1e1e2e` | | **pink** | `#f5c2e7` |
| surface0 | `#313244` | | **mauve** | `#cba6f7` |
| surface1 | `#45475a` | | red | `#f38ba8` |
| surface2 | `#585b70` | | maroon | `#eba0ac` |
| overlay0 | `#6c7086` | | peach | `#fab387` |
| overlay1 | `#7f849c` | | yellow | `#f9e2af` |
| overlay2 | `#9399b2` | | green | `#a6e3a1` |
| subtext0 | `#a6adc8` | | teal | `#94e2d5` |
| subtext1 | `#bac2de` | | sky | `#89dceb` |
| text | `#cdd6f4` | | sapphire | `#74c7ec` |
| lavender | `#b4befe` | | blue | `#89b4fa` |

### 2.2 Semantic roles used on this screen

| role | value |
|---|---|
| window background / terminal pane / pane headers / gutters / status bar | crust `#11111b` |
| editor pane / prompt box / tab strip background | mantle `#181825` |
| default text | text `#cdd6f4` |
| secondary text (cwd, meta, output) | subtext0 `#a6adc8` |
| muted text (durations, hints) | overlay2 `#9399b2` |
| line numbers, ghost autosuggestion, comments | overlay1 `#7f849c` |
| hairlines / pane borders / spine line | surface0 `#313244` |
| key-cap chips background | surface0 `#313244` (text `#cdd6f4`) |
| dashed borders (tab group, new-tab tile) | surface2 `#585b70` |
| focus accent (active tile ring, tether, prompt glyph on blocks) | mauve `#cba6f7` |
| **active prompt outline, caret, prompt glyph** | **pink `#f5c2e7`** |
| bond connector between tiles | lavender `#b4befe` |
| success / branch name / added | green `#a6e3a1` |
| error / failed exit | red `#f38ba8` |
| modified / warning | yellow `#f9e2af` |

Muted text on crust/mantle must stay at or above overlay1/overlay2 (contrast ≥ 4.5:1). Do not use overlay0/surface2 for text.

### 2.3 Tile accent per tab kind

| kind label | accent |
|---|---|
| `term` (shell, running job) | mauve `#cba6f7` |
| `rust` | peach `#fab387` |
| `toml` | yellow `#f9e2af` |
| `md` | blue `#89b4fa` |
| `log` | teal `#94e2d5` |

### 2.4 Typography

- **JetBrains Mono** (400, 500, 700): everything — UI, terminal, code.
- **Space Grotesk** (700 for tile symbols and wordmark): only the wordmark `neutronium` and the 2-letter tile symbols (also the small badge symbols).

| use | font | size / line-height | weight |
|---|---|---|---|
| base UI | mono | 13px | 400 |
| terminal command line | mono | 13px | 500 |
| terminal output / code | mono | 12.5px / 19px | 400 |
| block meta line (cwd, branch, exit) | mono | 11.5px | 400 |
| prompt input | mono | 14px | 500 |
| prompt ghost suggestion | mono | 14px | 400 |
| hint row, status bar, hints | mono | 11.5px | 400 |
| tile number / kind / name | mono | 11px | 400 |
| tile symbol | Space Grotesk | 20px / 20px | 700 |
| badge symbol (22×22) | Space Grotesk | 11px | 700 |
| wordmark | Space Grotesk | 15px, letter-spacing .02em | 700 |

---

## 3. Layout (1440×900)

Vertical stack, top to bottom:

| zone | height | background |
|---|---|---|
| Title bar | 40 | crust |
| Tab strip (tiles) | 76, 1px surface0 line above and below | mantle |
| Panes row | fills (≈ 738 after padding) | crust, padding 8, gap 8 |
| Status bar | 28 | crust |

Panes row, left → right:
- **Terminal pane**: fixed **744** wide.
- **Editor pane**: remaining width (≈ 664).

Both panes are cards: 1px border surface0 `#313244`, radius 10, overflow hidden. Each has a 30px header row and a body.

Unfocused-pane rule: **no glow, no coloured border on either pane.** Focus is shown only by (a) the active tile ring in the tab strip, and (b) the pink prompt box.

---

## 4. Components

### 4.1 Title bar (height 40, padding 0 16)
- Left: logo (24×24) + wordmark `neutronium` + version pill `0.3.0` (11px, overlay2 text, 1px surface0 border, fully rounded, padding 1×8). Gap 10.
- Centre: `~/dev/neutronium` (subtext0) `/` (surface2) `main` (green) `~2` (yellow) `+1` (green). 12px, gap 10.
- Right: button "Command palette" + key-cap `ctrl k`. Background mantle, 1px surface0 border, radius 8, padding 5×10, 12px, subtext0.

Logo SVG (viewBox 0 0 24 24):
```svg
<circle cx="12" cy="12" r="9" fill="none" stroke="#cba6f7" stroke-width="1.5" stroke-opacity=".5"/>
<ellipse cx="12" cy="12" rx="9" ry="3.6" fill="none" stroke="#89dceb" stroke-width="1.2" stroke-opacity=".7" transform="rotate(-30 12 12)"/>
<circle cx="12" cy="12" r="3.6" fill="#cba6f7"/>
<circle cx="19.5" cy="7.6" r="1.8" fill="#89dceb"/>
```
A nucleus (mauve), a faint outer ring, a tilted sky-blue orbit, and one electron.

### 4.2 Tab strip — element tiles
Strip: height 76, background mantle, padding 0 16, items vertically centred, gap 14.

**Tile** (a tab): 88×60, border 1.5px, radius 8, padding 5 7, column layout, `justify-content: space-between`:
1. Top row (11px, space-between): atomic number (1-based position of the tab) on the left; kind label on the right (`term`, `rust`, `toml`, `md`, `log`). Append ` ●` to the kind for a modified buffer (`rust ●`) or a running job (`run ●`).
2. Symbol (Space Grotesk 700 20px).
3. Name (11px, single line, clipped).

Tile states (accent = colour from 2.3):
| state | border | background | text |
|---|---|---|---|
| **active** (focused pane) | accent, full | accent solid | crust `#11111b` |
| bonded (visible in split, not focused) | accent, full | accent @ 12% (`accent + 1f`) | accent |
| reserve (open, not visible) | accent @ 60% (`accent + 99`) | accent @ 12% | accent |

The **active tile also gets a focus ring**: `box-shadow: 0 0 0 3px #cba6f733, 0 0 20px #cba6f755` (mauve, always mauve regardless of tile colour).

**Bonded group**: tiles currently visible together in the split are wrapped in a container: padding 5, border 1px **dashed** surface2, radius 12, background crust. Between two bonded tiles a **bond connector**: 16×8, two 2px lines top and bottom in lavender `#b4befe` (a double chemical bond), vertically centred.

**New-tab tile**: 60×60, border 1.5px dashed surface2, transparent, centred `+` (Space Grotesk 700 20px) and `ctrl t` (11px), subtext0.

Right end of the strip (right-aligned, 11.5px/18px): line 1 `2 bonded · 3 in reserve` (`2 bonded` in lavender, rest subtext0); line 2 `tab tiles follow the focused pane` (overlay2).

**Tab symbol rule**: two characters, first letter uppercase + one distinguishing following letter, unique among open tabs. Examples: `zsh`→`Zs`, `osc.rs`→`Os`, `cargo watch`→`Cw`, `Cargo.toml`→`Cg`, `ROADMAP.md`→`Rd`. Resolve collisions by choosing another letter.

### 4.3 Terminal pane (744 wide, background crust)

**Header** (30px, crust, bottom hairline surface0, padding 0 12, gap 10, 12px): 22×22 badge (radius 5, mauve fill, crust text, symbol `Zs`), then `zsh · ~/dev/neutronium` in text colour; right-aligned `pid 48213 · 212×47` in overlay2.

**Background decoration** (behind content, pointer-events none): "cloud chamber" particle tracks, SVG covering the pane body, `viewBox="0 0 744 740"`, `preserveAspectRatio="none"`, stroke-linecap round, fill none:
```svg
<path d="M730 40 C590 70 510 190 550 340 S690 570 630 740" stroke="#cba6f7" stroke-opacity=".12" stroke-width="1.5"/>
<path d="M690 30 C630 130 590 210 470 270 S300 310 220 430" stroke="#89dceb" stroke-opacity=".09" stroke-width="1.5"/>
<path d="M744 430 C640 440 580 480 550 570" stroke="#f5c2e7" stroke-opacity=".12" stroke-width="1.5"/>
<circle cx="550" cy="340" r="38" stroke="#cba6f7" stroke-opacity=".08"/>
<circle cx="550" cy="340" r="74" stroke="#cba6f7" stroke-opacity=".05"/>
```
Keep it this faint. It must never reduce text legibility.

**Body**: padding 12 20 0 18. A list of **command blocks** (newest at the bottom), each a 2-column row, gap 14:

- Column 1 — **the track**, 12px wide, centred: a 10×10 circular node (margin-top 5) and below it a **2px line** in surface0 filling the rest of the block height (margin-top 5). The line runs through consecutive blocks so nodes look strung on one track. Last block has no line.
- Column 2 — content, `padding-bottom: 18px`:
  1. **Meta line** (11.5px, subtext0, baseline, gap 10): cwd `~/dev/neutronium`, branch (green), then right-aligned (`margin-left:auto`) duration (overlay2) and a status word.
  2. **Command line** (margin-top 4, weight 500): `❯` in mauve, space, command in text colour.
  3. **Output** (margin-top 6, 12.5px/19px, subtext0, preformatted).

**Node variants**
| block state | node |
|---|---|
| exit 0 | green fill, glow `0 0 10px #a6e3a166`; status word `exit 0` green |
| exit ≠ 0 | red fill, glow `0 0 10px #f38ba866`; status word `exit 101` red |
| spawned an editor (`nv …`) | **hollow**: fill crust, 2px mauve border; meta right side shows `instant` (overlay2) + `editor` (mauve) |
| running | mauve fill, **pulse**: animation 1.8s infinite — `box-shadow 0 0 0 0 #cba6f799` → at 60% `0 0 0 7px #cba6f700`; status word `running` mauve |

**Tether card** (inside the `nv` block, under the command, margin-top 8): row, gap 10, padding 8×12, 1px solid `#cba6f766`, background `#cba6f712`, radius 8, 12px. Contents: 20×20 badge of the opened tile (peach, symbol `Os`, 10px) · `osc.rs:89` · `bonded as tile 2, tethered to this block` (subtext0) · right-aligned small button `focus` (transparent, 1px surface2 border, mauve text, radius 6, padding 2×9, 11.5px).

**Output colouring**: `Finished` green bold; `ok` green; `FAILED` red; quoted strings green; `M` in `git status` yellow; `??` red; spinner `⠹` mauve; everything else subtext0.

**Active prompt (the pink element)** — bottom of the pane, outer padding 8 14 14:
- Box: 1px solid **pink `#f5c2e7`**, radius 12, background mantle `#181825`, `box-shadow: 0 0 0 4px #f5c2e71a, 0 0 32px #f5c2e726`.
- Input row: padding 12×14, gap 10, 14px weight 500, centred vertically: `❯` in **pink**, typed text in text colour, caret (8×18, **pink**, blink 1.1s `steps(1)`), then ghost autosuggestion (overlay1, weight 400) e.g. `:112`.
- Hint row: top hairline surface0, padding 8×14, gap 16, 11.5px subtext0, key-cap chips (surface0 bg, text colour, radius 4, padding 1×6): `tab` complete · `ctrl t` open as tile · `ctrl ↵` bond to split.

### 4.4 Editor pane (flex, background mantle)

**Header** (30px, background crust, bottom hairline, padding 0 12, gap 10, 12px, subtext0): 22×22 badge (peach border 1px, peach @ 13% fill, peach text, `Os`), breadcrumb `src › term › osc.rs` (separators surface2, current file in text colour), modified dot `●` yellow; right-aligned **tether chip**: 1px dashed `#cba6f766`, radius 999, padding 1×9, 11px, mauve, text `tethered · zsh block 3`.

**Code area** (12.5px/19px). Two columns:
- **Gutter**: 46 wide, crust, right-aligned numbers, padding-right 10, colour overlay1. Current line number in text colour. Diff marker = 3px bar at the gutter's right edge: yellow = modified, green = added.
- **Code**: padding-left 14.
- Cursor line: background `#313244` at ~53% (`#31324488`), block caret mauve (8×15, blink).
- Error line: background `#f38ba826`.
- **Diagnostic row** directly under the offending line, full width: background `#f38ba814`, padding 8×16, left padding 60 (aligns with code), gap 10, 12px/18px. Left: 14px red circle with crust `!`. Text: `test failed` (red) + test name (subtext0); second line subtext0 with the expected/actual strings green.

**Syntax colours (Rust)**
| token | colour |
|---|---|
| keywords (`pub fn`, `let`, `impl`, `mod`, `use`, `match`, `self`) | mauve `#cba6f7` |
| function names | blue `#89b4fa` |
| types / enum variants | yellow `#f9e2af` |
| strings | green `#a6e3a1` |
| numbers | peach `#fab387` |
| macros (`assert_eq!`, `tracing::info!`) | teal `#94e2d5` |
| comments | overlay1 `#7f849c`, italic |
| punctuation / operators | overlay2 `#9399b2` |
| identifiers | text `#cdd6f4` |

**Problems bar** (bottom of editor, 30px, crust, top hairline, padding 0 16, 11.5px): `PROBLEMS` (text, bold) · `1 error` (red) · right-aligned `● rust-analyzer ready` (green).

### 4.5 Status bar (28px, crust, 11.5px, subtext0, gap 14)
- Left: mode block — full height, mauve background, crust text, bold, padding 0 14, text `TERM`. Then `main ≡`, `● 1 error` (red dot + red text), `~2 files` (yellow).
- Right: `pty 48213 · 212×47`, `gpu metal`, `utf-8`, `2 bonded` (last one padded 16 from the edge).
- Mode block changes with focus: `TERM` (mauve) when a terminal is focused, `EDIT` (peach) when an editor is focused.

---

## 5. Behaviour the mockup implies

- Tabs are uniform "tiles"; a terminal and an editor are the same kind of object.
- `nv path[:line]` typed in the terminal opens that file as a new tile, **bonded** (shown in the split next to the terminal) and **tethered** to the block that spawned it. The block gets a hollow node and a tether card; the editor header shows `tethered · <session> block <n>`.
- Tiles shown together in the split form the bonded group. Ctrl+Enter on a completion bonds the file to the current split; Ctrl+T opens it as a tile without bonding.
- Focus ring + filled tile = pane that has keyboard focus. Moving focus to the editor moves the ring and fill to the editor's tile and switches the status-bar mode to `EDIT`. The pink prompt box is only drawn in the focused terminal; in an unfocused terminal the prompt box uses a neutral `#45475a` border and no glow.
- Failed commands show a red node; a test failure can surface a diagnostic row in the related open editor.
- Ghost autosuggestion appears after the caret in overlay1.

---

## 6. Rust theme constants

```rust
// Catppuccin Mocha
pub const CRUST: u32 = 0x11111b;
pub const MANTLE: u32 = 0x181825;
pub const BASE: u32 = 0x1e1e2e;
pub const SURFACE0: u32 = 0x313244;
pub const SURFACE1: u32 = 0x45475a;
pub const SURFACE2: u32 = 0x585b70;
pub const OVERLAY1: u32 = 0x7f849c;
pub const OVERLAY2: u32 = 0x9399b2;
pub const SUBTEXT0: u32 = 0xa6adc8;
pub const TEXT: u32 = 0xcdd6f4;
pub const LAVENDER: u32 = 0xb4befe;
pub const PINK: u32 = 0xf5c2e7;
pub const MAUVE: u32 = 0xcba6f7;
pub const RED: u32 = 0xf38ba8;
pub const PEACH: u32 = 0xfab387;
pub const YELLOW: u32 = 0xf9e2af;
pub const GREEN: u32 = 0xa6e3a1;
pub const TEAL: u32 = 0x94e2d5;
pub const SKY: u32 = 0x89dceb;
pub const BLUE: u32 = 0x89b4fa;

pub enum TabKind { Terminal, Rust, Toml, Markdown, Log }

impl TabKind {
    pub fn accent(self) -> u32 {
        match self {
            TabKind::Terminal => MAUVE,
            TabKind::Rust => PEACH,
            TabKind::Toml => YELLOW,
            TabKind::Markdown => BLUE,
            TabKind::Log => TEAL,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            TabKind::Terminal => "term",
            TabKind::Rust => "rust",
            TabKind::Toml => "toml",
            TabKind::Markdown => "md",
            TabKind::Log => "log",
        }
    }
}

// Metrics (logical px)
pub const TITLEBAR_H: f32 = 40.0;
pub const TABSTRIP_H: f32 = 76.0;
pub const STATUSBAR_H: f32 = 28.0;
pub const PANES_PAD: f32 = 8.0;
pub const PANES_GAP: f32 = 8.0;
pub const TERMINAL_W: f32 = 744.0;
pub const PANE_HEADER_H: f32 = 30.0;
pub const PANE_RADIUS: f32 = 10.0;
pub const TILE_W: f32 = 88.0;
pub const TILE_H: f32 = 60.0;
pub const TILE_RADIUS: f32 = 8.0;
pub const PROMPT_RADIUS: f32 = 12.0;
pub const CODE_LINE_H: f32 = 19.0;
pub const GUTTER_W: f32 = 46.0;
```
Alpha helpers used above: `+1f` ≈ 12%, `+99` ≈ 60%, `+66` ≈ 40%, `+33` ≈ 20%, `+1a` ≈ 10%, `+26` ≈ 15%.

---

## 7. Acceptance checklist

- [ ] Terminal pane is pure `#11111b`; editor pane is `#181825`.
- [ ] No coloured border or glow on either pane card.
- [ ] Active prompt box has a **pink** outline and pink glow; `❯` and caret are pink.
- [ ] Block spine: 2px surface0 line, 10px nodes: green / red / hollow mauve / pulsing mauve.
- [ ] Tiles are 88×60 with number, symbol, kind and name; active tile is filled and ringed in mauve.
- [ ] Bonded tiles sit in a dashed group joined by a double lavender bond.
- [ ] Logo matches the SVG exactly.
- [ ] Wordmark and tile symbols use Space Grotesk 700; everything else JetBrains Mono.
- [ ] Syntax colours follow section 4.4.
- [ ] Layout at 1440×900 matches `neutronium-full.png`.
