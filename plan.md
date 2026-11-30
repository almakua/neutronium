# Neutronium plan

Fast, resource efficient, good looking IDE written in Rust, macOS only

## Decisions

- UI: `gpui` (Zed's framework) as git dependency pinned to a specific `zed` commit, feature `runtime_shaders` (no full Xcode installed, so no offline `metal` compiler)
- Text buffer: `ropey`
- Syntax highlighting: `tree-sitter` + language grammars (rust, toml, json, markdown, python, js/ts, go, bash to start)
- Terminal: `alacritty_terminal` (VT parsing, grid, PTY), rendered by us with gpui
- Git: `git2` (status, stage, commit, diff, log)
- LSP: own client over stdio with `lsp-types` + `serde_json`
- Search: `ignore` (gitignore aware walking) + `grep-searcher`/`grep-regex`, `nucleo` for fuzzy file finder
- Config and themes: TOML in `~/.config/neutronium/` (`config.toml`, `themes/*.toml`), hot reload via `notify`
- IPC for terminal → editor: Unix socket; each integrated terminal gets `NEUTRONIUM_SOCKET` env var and `neu` on PATH
- CLI name: `neu` (`neu file.rs` opens a split with the file next to the terminal it was run from, `neu -t file.rs` opens it in a new tab)

## Architecture

Cargo workspace:

```
crates/
  app/        binary `neutronium`, window, workspace, actions, keymap
  workspace/  tabs, split tree (pane layout), pane items trait
  editor/     buffer, cursor/selection, editing, rendering, highlighting
  terminal/   alacritty_terminal wrapper + gpui element
  files/      file manager tree
  git/        git2 wrapper + git panel, diff view, history view
  lsp/        LSP client
  search/     fuzzy finder, find in files
  theme/      theme model, config loading, hot reload
  ipc/        socket server (in app) and protocol
  cli/        binary `neu`
```

Core model: a window holds one **split tree** of **panes**; each pane has its own tab bar with an ordered list of **items** (`Editor`, `Terminal`, `DiffView`, `HistoryView`). Sidebar (left or right) switches between Files, Git, Search

## Roadmap

1. **Foundation**: toolchain, workspace, window, theme, tabs, split tree, minimal editor (open/edit/save, no highlighting)
2. **Editor**: tree-sitter highlighting, selections, undo/redo, clipboard, mouse, scroll, line numbers, find/replace in file
3. **Terminal**: terminal pane, splits with editors in the same tab, IPC + `neu` CLI
4. **File manager**: sidebar tree, double click to open, create/rename/delete, watcher
5. **Git**: status panel, stage/unstage, commit, side-by-side and inline diff, history (log graph, commit detail)
5.1 **Fixes after phase 5**: horizontal scroll in diff view, sidebar movable to the right, Catppuccin Mocha as default theme
6. **Search**: fuzzy file finder (cmd+p), find in files (cmd+shift+f), command palette (cmd+shift+p), go to line (ctrl+g)
6.1 **Pane model rework**: per pane tab bars (no window tabs), smart target pane for files and terminals, single click preview in explorer, empty editor on cmd+n and tab bar double click, tab drag and drop
7. **LSP**: completion, diagnostics, hover, go to definition, references, rename, code actions, format on save, inlay hints, signature help
8. **Polish**: keymap customization, config and theme hot reload, theme picker, Catppuccin flavors, settings UI, session restore, performance pass (startup < 200ms, idle CPU ~0), `.app` + icon + DMG
8.1 **Fixes after phase 8**: Nerd Fonts support by default, titlebar double click zooms the window
8.2 **Keys**: cmd+t new tab via target pane rule, cmd+n new window
9. **Tasks and tests**: auto detected and user defined tasks, task picker, clickable errors in output, test gutter run buttons, test panel, rerun last
10. **Vim mode**: optional modal editing (normal, insert, visual, operators and motions, text objects, registers, macros, ex commands) integrated with multi cursor, search and LSP
11. **Multi window and multi root**: full multi window management, several folders per window, saved workspace files
12. **UI redesign**: terminal centric look from `mockup/` (element tiles, command blocks on a particle track, pink prompt box, `nv` tether), bundled fonts
12.6 **License and release CI**: GPL-3.0, GitHub Actions release on `v*` tags with the DMG attached
13. **Debugger (DAP)**: breakpoints, launch and attach, stepping, variables, call stack, watches, debug console, `.neutronium/debug.toml`

Every phase ends with `cargo build` and `cargo clippy` without warnings, plus unit tests for the non UI logic

## Status

- Phase 1 done (gpui 0.2.2 from crates.io, `runtime_shaders`). UI behaviors still need a manual check
- Phase 2 done, split keys moved to cmd+\ and cmd+shift+\ (cmd+d is add next occurrence), markdown highlights block grammar only
- Phase 3 done: OSC 7 via PTY reader wrapper, terminal cursor does not blink, links only within a single row, scrollback find without whole word
- Phase 4 done: single selection only, row dropped on an editor opens a split right, watcher covers only the root, icons are single color tinted (gpui svg is a mask)
- Phase 5 done: UI in `git_ui` crate (avoids cycle with editor), diff view is one list (no text selection, long lines truncated), zero context hunks, no line level staging, graph hidden when filtering, cmd+shift+g no longer FindPrev in editor
- Phase 5.1 done: diff lines capped at 20k chars, no italic comments or parameter color (no theme slots), unknown theme falls back to catppuccin
- Phase 6 done: `nucleo-matcher` instead of `nucleo`, ctrl+g only in editor context, replaced open buffers stay dirty until saved
- Phase 6.1 done: startup shows one empty pane with hints, explorer preview keeps focus in the tree, split/terminal fill the only empty pane, new tabs open after the active tab, cmd+\ on history opens an empty editor
- Phase 7 done: cmd+click goes to definition only when a server serves the file (alt+click always adds a cursor), inlay hints off with soft wrap, back/forward only for LSP jumps, multi cursor completion inserts plain text on extra cursors
- Phase 8 done: default keymap is a snapshot of registered bindings (no single table), keymap entries accept only actions without data, settings dropdowns expand inline, startup 115 to 140ms release
- Phase 8.1 done: nerd symbols as fallback everywhere, default font first installed Nerd Font Mono, titlebar filler areas zoom on double click
- Phase 8.2 done: `neu <dir>` still opens a new window even if a rootless one exists
- Phase 9 done: tests found by tree-sitter tree walk, go test -v text parsing, task links need cmd+click, all test runs share one "tests" tab, just recipes only parsed (just not installed)
- Phase 10 done: jump labels on gs (s stays substitute), tag and argument objects text based, blockwise paste treated charwise, uppercase marks per editor, :e only existing files
- Phase 11 done: one commit box for the active repo, `neu <dir>` from a terminal focuses or opens that folder window, LSP shared across roots only once the server is ready, removing the last root leaves a rootless window
- Phase 12.1 done: fonts in `crates/theme/assets/fonts`, no rounded clipping in gpui (mantle panes bleed ~3px at the bottom corners), font size stays 13 with 1.5 line height, sidebar hidden by default
- Phase 12.2 done: `Cargo.toml` symbol is `Cr` (rule gives no `Cg`), short stems fall back to extension letters, strip spans the window above sidebar and panes, no auto scroll to the active tile, tile menu is the shared picker
- Phase 12.3 done: marks stored as private OSC 8 links on grid cells (`neutronium-mark:A|B:<id>`) instead of stream splitting, C and D only in a shared table, mouse reporting apps use the plain grid, `PROMPT_EOL_MARK` not stripped, focused prompt glow, bash and zsh autosuggest not verified live
- Phase 12.4 done: no `NEUTRONIUM_BLOCK` (tether uses the request origin and the terminal running block), `nv -t` opens a tab in the editor pane, tether only for the first newly opened file, checked live: shell prompt replaced by a bare `❯` between the marks (empty marks had no cells, long prompts wrapped the input), meta line clips the cwd, focused pane card gets a mauve border (user request, overrides spec)
- Phase 12.5 done: tiles 62×42 with 9px text, inline input replaces the prompt box (spec §4.3 dropped by user choice), p10k instant prompt leftovers cleared on the first prompt, checked live with the user's p10k config, p10k prompt builder replaced by the bare prompt (async redraws left its first line in blocks), terminal paddings 30% smaller
- Phase 12.6 done: GPL-3.0-or-later on every crate, release workflow on `v*` tags (macos-15 arm64, tag must match the workspace version), DMG unsigned beyond ad hoc, not yet run on GitHub

## Phase 12.6: License and release CI

Repo `github.com/almakua/neutronium` is public, so hosted macOS runners are free. Apple Silicon only, no notarization (ad hoc signature as today)

1. **License**: `LICENSE` with the full GPL-3.0 text (fetch the official text from https://www.gnu.org/licenses/gpl-3.0.txt, do not retype it); `license = "GPL-3.0-or-later"` in `[workspace.package]` and `license.workspace = true` in every `crates/*/Cargo.toml`
2. **Workflow** `.github/workflows/release.yml`, only on push of tags `v*`:
   - `runs-on: macos-15` (arm64), `permissions: contents: write`
   - checkout, `dtolnay/rust-toolchain@stable`, `Swatinem/rust-cache@v2`
   - fail if the tag without `v` differs from the workspace version in `Cargo.toml`
   - run `./scripts/make-app.sh`, rename the DMG to `Neutronium-<version>-arm64.dmg`
   - create the release with `gh release create "$GITHUB_REF_NAME" <dmg> --title "Neutronium <version>" --generate-notes` (`GH_TOKEN: ${{ github.token }}`)
3. `scripts/make-app.sh` must keep working locally unchanged; touch it only if CI needs it (e.g. missing `source ~/.cargo/env` is already handled)
4. **README**: new `## Install` section after the intro: download the DMG from Releases, drag to Applications, first launch is blocked by Gatekeeper because the app is only ad hoc signed, so right click > Open or `xattr -d com.apple.quarantine /Applications/Neutronium.app`; `## Releasing` (bump `version` in `Cargo.toml`, commit, `git tag vX.Y.Z && git push origin vX.Y.Z`); `## License` at the end: GPL-3.0-or-later, see `LICENSE`

### Acceptance

- `cargo build --workspace` and clippy clean, `cargo metadata` shows the license on every crate
- workflow YAML valid (`ruby -ryaml -e 'YAML.load_file(...)'` or similar), version check step tested locally as a shell snippet
- no push, no tag, no remote change by the subagent

## Phase 12.5: Adjustments after review

1. **Smaller tiles**: tiles 30% smaller (88×60 to 62×42, new tile 42×42, strip height scaled to fit with the same vertical padding, bond connector and group padding scaled); symbol 20 to 14px, number/kind/name 11 to 9px (never below 9), name still clipped. Update `metrics.rs` constants and anything derived from them
2. **No prompt box**: in block view the live input is drawn inline right after the last block, like a block of its own: a track node slot (no node, or a small hollow `surface2` dot) and a line `❯ <input>` with `❯` in `focus` color when the pane is focused, `faint_fg` otherwise, plain block caret in `focus` color (keep the blink rules), no border, no glow, no shadow, no hint row. Ghost text keeps the shell colors. Pane bottom padding 12. Remove the box code and constants, keep ctrl+t / ctrl+enter behavior
3. **powerlevel10k**: when `__p9k_instant_prompt_sourced` is set after the user's `.zshrc`, the first precmd clears the screen once (`\e[H\e[2J`) so the instant prompt leftovers do not stay above the first block; and if a theme re-sets `PS1`/`PROMPT` after our precmd (p10k async gitstatus calls `reset-prompt`), re-assert the bare mark prompt in a `zle-line-init` / `line-pre-redraw` hook before redraw so the input keeps its marks
4. README terminal section and spec deviations line updated

## Phase 12: UI redesign

Source of truth: `mockup/NEUTRONIUM_UI_SPEC.md` (values), `mockup/neutronium-full.png` and detail crops (look), `mockup/neutronium-reference.html` (exact CSS). Section numbers below (§) refer to the spec. Executed as four sub phases, each one built, reviewed and committed before the next. Deviations from the spec decided with the user:

- splits stay resizable and proportional (744px is only the default width of the terminal in the first terminal + editor split); the 8px gap between pane cards is the resize handle
- key caps show our real bindings (`cmd shift p`, `cmd t`), except terminal hints which really are ctrl keys
- the sidebar (files, git, search) stays, hidden by default, restyled as a pane card on its side
- other themes keep working: new theme slots, defined for every Catppuccin flavor, derived from existing slots for `dark`, `light` and user themes when missing
- program output keeps its own ANSI colors (no recoloring of `Finished`, `ok`, `FAILED`...)

### 12.1 Theme, fonts and chrome

1. **Fonts**: bundle JetBrains Mono (400, 500, 700, italic 400) and Space Grotesk 700 under `assets/fonts/` with their OFL licenses, loaded at startup with `text_system().add_fonts` (`include_bytes!`). Defaults: `font_family` and `ui_font_family` become `JetBrains Mono` when unset (Nerd Font symbols stay as fallback, check that icons still render); Space Grotesk only for wordmark and tile/badge symbols, through a theme or ui constant, not a setting
2. **Theme slots** (`crates/theme`): add `crust`, `mantle`, `surface0`, `surface2`, `subtle_fg` (overlay2), `faint_fg` (overlay1), `prompt` (pink), `bond` (lavender), `focus` (mauve), `tile_accents` (term, rust, config, markdown, log, code, git, other), `glow_alpha` helpers as functions not slots. Mocha values from §2; Macchiato, Frappé, Latte from their palettes with the same names; missing slots derived (`crust` from `bg`, `prompt` and `focus` from `accent`, `bond` from `accent`...). Update `syntax` of the four flavors to §4.4 (keywords mauve, functions blue, types yellow, strings green, numbers peach, macros teal, comments overlay1 italic, punctuation and operators overlay2); add a `macro` syntax slot if missing. Constants of §6 metrics go in a gpui free `ui` module (`crates/theme/src/metrics.rs`)
3. **Window layout** (§3): title bar 40, tile strip area 76 (placeholder in 12.1: the current tab bars remain until 12.2), panes row with padding 8 and gap 8 on crust, status bar 28. Every pane is a card: 1px `surface0` border, radius 10, overflow hidden, no focus border or glow
4. **Title bar** (§4.1): logo drawn with gpui paths or an svg asset (gpui svg is a mask, so draw the four shapes as separate tinted layers or paths), wordmark, version pill from `CARGO_PKG_VERSION`; centre `~`-abbreviated root (`root1 + 2` for multi root, workspace name if any), `/`, branch green, `~N` modified yellow, `+N` added green from the active repo git model; right "Command palette" button with key cap, opens the palette. Traffic lights keep their place, filler areas keep the double click zoom (8.1)
5. **Status bar** (§4.5): mode block full height: `TERM` mauve when a terminal is focused, `EDIT` peach for editors (vim mode shows `NORMAL`, `INSERT`, `VISUAL` in the same block), other items show their tile kind uppercased with its accent. Then branch with ahead/behind, `● N error(s)` red, `~N files` yellow; right side: terminal `pty <pid> · <cols>×<rows>` or editor `Ln, Col`, language, existing items, `utf-8`, `N bonded` (visible panes count). Keep current click actions (branch picker, problems)
6. **Pane headers** (30px, crust, bottom hairline): a 22×22 badge with symbol (temporary symbol = first two letters until 12.2) then for a terminal `zsh · ~/cwd` and right `pid N · cols×rows` overlay2; for an editor breadcrumb relative to its root (`src › term › osc.rs`, separators `surface2`, file in `fg`) and yellow `●` when dirty. Other items show their title
7. **Editor visuals** (§4.4): background mantle, gutter crust with min width 46 (grows with digits), numbers overlay1, current number `fg`, padding right 10, code padding left 14; git marks as a 3px bar at the gutter right edge (yellow modified, green added, red deleted triangle as today); cursor line `surface0` at 53%; lines with an error diagnostic get `red` at 15% background; caret color `focus`. **Problems bar** at the bottom of each editor (30px, crust, top hairline): `PROBLEMS` bold, `N error` red, `N warning` yellow, right `● <server> ready` green (or starting/none muted); click opens the existing problems/diagnostics list
8. **Restyle everything else with the tokens**: terminal background crust, sidebar card, git panel, diff and history views, tests panel, settings, pickers/palette/modals (mantle, 1px surface0, radius 10-12), popovers, find bars. Muted text never below overlay1 (§2.2)
9. **App icon**: regenerate `Neutronium.icns` from the logo on a crust rounded square if `scripts/make-app.sh` can do it with built in tools (`sips`, `iconutil`, a small rust or swift renderer is fine); else keep the old icon and report

### 12.2 Element tiles

Pure logic in `crates/workspace/src/tiles.rs` (gpui free, unit tested): tile kind from item (terminal, language/extension, git views, tests, tasks), kind label (`term`, `rust`, `toml`, `md`, `log`, `py`, `js`, `ts`, `go`, `json`, `yaml`, `diff`, `git`, `test`, `txt`, fallback extension up to 4 chars), accent slot, and the **symbol rule** (§4.2): first letter uppercase plus one following letter, candidates in order: first letter of the next word, following consonants, following letters, digits; first unused among open tiles wins, assigned in strip order. Tests with `zsh→Zs`, `osc.rs→Os`, `cargo watch→Cw`, `ROADMAP.md→Rd` and collisions

1. **One strip per window** (§4.2) replaces the per pane tab bars: height 76, mantle, hairlines above and below. Order: the **bonded group** first (active item of each pane, in split tree order left to right, top to bottom) wrapped in the dashed container with lavender double bonds between tiles, then **reserve** tiles (non active items of every pane) in open order, then the new tile button, then the right aligned counter `N bonded · M in reserve` and a second line with the focused item path (overlay2). Atomic number is the 1-based position in the strip
2. **Tile** 88×60 with number, kind (+ ` ●` for dirty, `run ●` for a terminal running a command, from 12.3 or the existing busy state), symbol (Space Grotesk 20), name clipped. States active (filled, mauve ring `0 0 0 3px focus@20%, 0 0 20px focus@33%`), bonded, reserve, as in the §4.2 table. Preview items (6.1) show the name in italics
3. **Interaction**: click a reserve tile activates it in its own pane and focuses that pane; cmd+click moves it into the focused pane; click a bonded tile focuses its pane; hover shows a small close × in the tile corner (replacing ` ●` like today's tabs), middle click closes; drag and drop of tiles reuses the current tab drag logic (drop on a pane zone splits or moves into that pane, drop inside the reserve reorders); dropping files from Finder on the strip opens them as reserve tiles; double click on empty strip space opens an empty editor in the target pane (6.1). Strip scrolls horizontally when tiles overflow
4. **New tile button** 60×60 dashed with `+` and the `cmd t` key cap, does cmd+t
5. Pane headers (12.1) take the real tile symbol and accent: editor badge with accent border and accent@13% fill, terminal badge filled. Everything that used the tab bar (dirty dot, disk changed state, task status colors, close confirm, context menu: close others, close to the right, split, reveal in tree, copy path) moves to the tile or its right click menu
6. Session restore, multi window, keymap actions for next/previous tab (cycle tiles in strip order) and cmd+1..9 (tile by atomic number) keep working; update workspace tests

### 12.3 Terminal command blocks

1. **Shell integration**: zsh and bash wrappers emit OSC 133 `A` (prompt start), `B` (input start), `C` (command start), `D;<exit>` (command end) besides OSC 7, also when the user has a custom prompt (hook functions, preserve user hooks, bash via `PROMPT_COMMAND` and `PS0`). Zsh gets a tiny built in history autosuggestion (POSTDISPLAY plus region_highlight in overlay1 color, right arrow or end accepts) only when zsh-autosuggestions is not loaded. Fish and other shells: no blocks, plain grid
2. **Mark capture**: extend the PTY reader wrapper (`osc7.rs` scanner) to split the byte stream at OSC 133, feed the parser up to the mark, then record the mark at the cursor absolute line (scrollback included) with a timestamp; marks are dropped or shifted when scrollback is trimmed, and cleared on `clear`/reset. Gpui free **block model** (`crates/terminal/src/blocks.rs`, unit tested): list of blocks with prompt range, command range, output range, cwd (OSC 7 at `A`), exit code, start and duration, state running/done; command text read from the grid between `B` and `C`
3. **Block view**: when integration is active and the alt screen is off, the terminal renders blocks instead of the raw grid (§4.3): track column 12 wide with 10×10 node (green exit 0, red non zero with 40% glow, mauve pulsing while running, hollow for editor blocks from 12.4) and a 2px `surface0` line through consecutive blocks; content column with meta line (cwd, branch green from a cached git lookup per cwd, right aligned duration overlay2 and `exit N` or `running`), command line (`❯` mauve + command, weight 500), output rows from the grid with the existing cell renderer at 12.5/19. The shell prompt rows (A to B) are hidden, replaced by the meta line. Body padding 12 20 0 18; PTY columns computed from the content column width
4. **Prompt box** (§4.3 active prompt): the live input (rows from the last `B` to the cursor row) is drawn inside the box at the bottom of the pane: mantle, 1px pink, radius 12, pink glow; `❯` pink, input text 14/500, block caret pink 8×18 blinking 1.1s (only while focused, solid for 0.5s after a key), ghost text keeps the color the shell sent. Hint row with key caps `tab` complete, `ctrl t` open as tile, `ctrl ↵` bond to split. Unfocused terminal: `surface1` border, no glow. Input still goes to the shell (completion, history, zle widgets all native)
5. **Keys in the box**: when the input starts with `nv ` or `neu `, ctrl+enter sends enter (default opens bonded in a split), ctrl+t appends ` -t` and sends enter (opens as reserve tile); otherwise both keys go to the shell unchanged
6. **Fallbacks and parity**: alt screen apps (vim, htop, less) and shells without marks render the plain grid full pane as today. Selection, copy, links (cmd+click), scrollback find, mouse reporting and scrolling work in block view through a mapping table from rendered rows to grid lines; scroll is by rendered rows, new output sticks to the bottom unless the user scrolled up
7. **Decorations**: cloud chamber tracks (§4.3, viewBox 744×740 stretched to the body, exact opacities) drawn behind content with gpui paths (read gpui 0.2.2 `PathBuilder` for stroke support, else flatten the béziers into thin quads); pulse and blink animations request frames only while visible, focused window and something is animating, so idle CPU stays ~0
8. Terminal tile reports `run ●` and the running command name (`cargo watch` → name `watch`) while a block is running; header shows `zsh · ~/cwd`

### 12.4 nv, tether and test diagnostics

1. **`nv`**: same binary as `neu` (argv[0] check or a symlink); installed next to `neu` in the app bundle and on the terminal PATH; README documents both
2. **Tether**: the IPC open request carries the terminal id and the current block (from env set by the integration at `C`, e.g. `NEUTRONIUM_BLOCK`). The app records a tether (terminal block → editor item); that block gets a hollow node, meta right side `instant` overlay2 + `editor` mauve, and a **tether card** under the command (§4.3): 20×20 badge of the tile, `file:line`, `bonded as tile N, tethered to this block` (or `opened as tile N` for `-t`), right `focus` button that activates and focuses the editor. Editor header shows the chip `tethered · <shell> block <n>` (click focuses the terminal and scrolls to the block). Closing the editor turns the card text into `closed` muted; tethers are not persisted in the session
3. **Test diagnostics**: gpui free parser for `cargo test` failures (`panicked at path:line:col`, assertion `left`/`right` lines, test name) run on block output at `D` and on tests tab runs (reuse phase 9 parsing where possible). Failures attach to the matching open editors (and to editors opened later while the result is fresh) as a `test` diagnostic source, cleared when the same test passes or the file is edited at that line
4. **Diagnostic row** in the editor (§4.4): an inline block row under the offending line, full width, red@8% background, padding 8×16 with left padding aligned to code, 14px red circle with crust `!`, `test failed` red + test name subtext0, second line the message with `left`/`right` strings green. Editor needs block row support in layout, scrolling, mouse hit testing and soft wrap; the line itself gets the error background. Counts into problems bar and status bar errors
5. README: new look, tiles, blocks, prompt box keys, `nv`, tether; tests for symbol rule, block model, OSC 133 scanning, cargo failure parser

### Acceptance

- §7 checklist of the spec holds with the Mocha theme at 1440×900, compared against `mockup/neutronium-full.png` with a screenshot of a test instance
- zsh and bash show blocks with correct exit nodes and durations; vim and htop in the terminal still work full pane; `nv src/x.rs:10` opens a bonded tethered editor and ctrl+t opens a reserve tile
- other themes look coherent; idle CPU ~0 with no running block; clippy clean, tests pass

## Phase 11: Multi window and multi root

A window holds a **workspace** of one or more root folders (or none). Root resolution (which root owns a path, nested roots, dedup by canonical path) and workspace file parsing in gpui free code, unit tested

1. **Workspace model**: `roots: Vec<PathBuf>` per window replaces the single root everywhere (files tree, watcher, git models, search index, find in files, tasks, LSP server roots, terminals default cwd, `neu` routing, titlebar, session). Helper `root_for(path)` picks the deepest root containing a path; files outside every root still open as today
2. **Adding folders**: "Add folder to workspace" (command palette, sidebar header button, Finder drop of a folder on the tree with a choice "add to workspace"), "Remove folder from workspace" (root row context menu); `neu --add <dir>` from a terminal adds to that window's workspace, `neu <dir>` keeps opening/focusing a window for that dir
3. **Files tree**: each root is a collapsible top level node with its name, branch pill and git status, reorderable by drag; follow active file works across roots; per root hide ignored state
4. **Git**: one git model per root that is a repo (or inside one, dedup by repo workdir); git panel groups changes by repo with a header per repo (commit box per repo, active repo chosen by the focused file or by clicking the header); status bar branch shows the repo of the focused file; history and branch picker act on the active repo
5. **Search and tasks**: cmd+p searches all roots (root name shown as a prefix when more than one), find in files searches all roots with a root filter chip, tasks detected per root (badge with root name), tests tab grouped by root
6. **LSP**: servers keyed by (language, root) as today but with roots from the workspace; add `workspaceFolders` support for servers that announce it (one server for several roots with `workspace/didChangeWorkspaceFolders` when roots are added/removed), else one server per root
7. **Workspace files**: `File > Save workspace as…` writes `<name>.neutronium-workspace` (TOML: `folders = [{ path = "relative/or/absolute" }]`, optional `[settings]` overrides applied on top of config for that window); opening such a file (cmd+shift+o accepts it, `neutronium x.neutronium-workspace`, `neu`, Finder double click via Info.plist document type) opens a window with those roots; session keyed by the workspace file path, else by the sorted roots set
8. **Multi window management**: cmd+n new window (already), cmd+shift+w close window (confirm dirty), cmd+` / cmd+shift+` cycle windows, Window menu lists open windows by title (workspace name or roots), titlebar shows workspace name or `root1 + 2`. App level registry of windows used by IPC (route to the window whose roots contain the path, else the most recent active), and by "Open recent" (cmd+alt+shift+o picker of recent folders and workspace files, persisted)
9. **Restore all windows**: on quit save the list of open windows (workspace file or roots, bounds, fullscreen) in `state.json`; on launch without args reopen them all with their sessions; windows without roots are not restored. With args, open those and restore nothing else
10. README section, palette entries, tests (root_for, workspace file round trip, IPC routing with two windows and multi root, restore of two windows)

### Acceptance

- two windows open, quit and relaunch restores both with their panes; a window with two roots shows both in the tree, git panel groups both repos, cmd+p and find in files cover both, rust-analyzer works in each
- saving and reopening a workspace file restores its roots; `neu --add` adds a root; clippy clean, tests pass

## Phase 10: Vim mode

Off by default: `vim_mode = true` in config, toggle in Settings and command palette, hot reloaded. All vim logic (mode state machine, key parser with counts/registers/operators/motions/text objects, ex command parser, mapping resolution) in a gpui free `vim` crate operating on the editor's buffer/selection model, heavily unit tested with "before|cursor / keys / after" style cases

1. **Modes**: normal, insert, replace (`R`), visual, visual line, visual block, operator pending, command line. Cursor shape per mode (block in normal/visual, beam in insert, underline in replace and operator pending), mode shown in the status bar (and `recording @q`). Esc and ctrl+[ return to normal; when not in vim mode the editor is unchanged
2. **Motions**: `h j k l`, `w W b B e E ge gE`, `0 ^ $ g_`, `gg G {count}G`, `f F t T ; ,`, `%`, `{ }`, `( )`, `H M L`, `*` `#` `n N`, `/` `?` search (reusing editor find, highlights), marks `m{a-z}` and `` ` `` `'`, jumps ctrl+o / ctrl+i (shared with the phase 7 navigation stack), `gd` `gD` (LSP definition), `K` (hover), soft wrap aware `gj gk`
3. **Operators**: `d c y > < = gu gU g~ !`(skip `!`), with motions, counts and text objects; `dd cc yy >> <<`, `D C Y`, `x X s S r`, `p P` (linewise vs charwise), `J gJ`, `u` ctrl+r undo/redo grouped like vim (one insert session is one undo step), `.` repeat (records the last change including inserted text), `~`, ctrl+a ctrl+x on numbers, `=` uses LSP format range when available
4. **Text objects**: `iw aw iW aW is as ip ap`, quotes `i" a" i' a' i` a``, brackets `i( a( ib i[ a[ i{ a{ iB i< a<`, tags `it at` (tree-sitter when available), arguments `ia aa` (tree-sitter)
5. **Registers**: unnamed, `"a-z` (uppercase appends), `"0` yank, `"1-9` delete history, `"-` small delete, `"+` `"*` system clipboard, `"_` black hole, `".` `":` `"/`; config `vim_use_system_clipboard = false` to make the unnamed register the clipboard
6. **Macros**: `q{reg}` record, `@{reg}`, `@@`, counts
7. **Visual**: all motions extend, `o` swaps ends, operators apply, visual block insert/append `I A` across lines, `gv` reselect
8. **Ex commands**: `:w :q :wq :x :q! :wa :qa :e {file} :sp :vs :bn :bp :{line} :noh`, ranges (`%`, `.`, `$`, `'<,'>`, `n,m`, `+n`, marks), `:s/pat/rep/flags` (g, i, c with confirm), `:g/pat/cmd` and `:v`, `:norm {keys}`, `:sort` (with `u`, `n`, `i`), `:d :y :m :t :>  :<`, `:set` for a few options (`wrap`, `nu` toggles a no op, `ic`), command history up/down, tab completion for commands and file paths. Rendered as a command line overlay at the bottom of the editor
9. **Surround** (vim-surround): `ys{motion}{char}`, `yss`, `cs{old}{new}`, `ds{char}`, visual `S{char}`; pairs `( ) [ ] { } < >` with the spacing convention (opening adds spaces), quotes, tags `t`
10. **Jump labels** (easymotion style): `s{char}{char}` (sneak like) or `gs` then two chars shows labels over visible matches in the focused editor; typing a label jumps (works as a motion for operators too). Theme slot for label colors
11. **User mappings**: `[vim]` section in config: `nmap`, `imap`, `vmap`, `omap` tables (e.g. `imap = { "jk" = "<esc>" }`, `nmap = { "<leader>w" = ":w<cr>" }`), `leader = " "`, timeout 300ms for ambiguous prefixes (`vim_timeout_ms`), recursive vs `noremap` variants (`nnoremap`...), mapping to palette actions with `"<action>workspace::SplitRight"`
12. **Integration**: works with multi cursor (operators and motions apply per cursor, like Zed), completion popup (insert mode only, esc closes popup first), snippets tab stops, find bar, IME in insert mode, cmd shortcuts keep working in all modes; terminal panes unaffected
13. README section and a vim cheat sheet command

### Acceptance

- typical editing sessions work: `ciw`, `dap`, `.` repeat, `ci(`, visual block insert, macros, `:%s/a/b/g`, `:g/foo/d`, `:norm A;`, surround, jump labels, `jk` mapping, leader mappings
- with `vim_mode = false` nothing changes; clippy clean; hundreds of unit tests in the `vim` crate

## Phase 9: Tasks and tests

Detection, task model, variable expansion, output problem matchers and test result parsing in a gpui free `tasks` crate, unit tested on fixture projects

1. **Task sources**: auto detection per root (cached, refreshed by the watcher when the manifest changes): Cargo (`cargo build`, `run`, `test`, `clippy`, `check`, per workspace member and per `[[bin]]`/example), `package.json` scripts (runner picked by lockfile: npm, pnpm, yarn, bun), `Makefile` targets (parse `^target:` lines skipping special/pattern targets), `justfile` recipes (`just --summary` if `just` installed), Python (`pytest`, plus `python -m <module>` for `__main__.py`), Go (`go build ./...`, `go test ./...`, `go run .` where `main` package). User tasks in `.neutronium/tasks.toml` (`[[task]] label, command, args, cwd, env, problem_matcher`) override detected ones with the same label. Variables: `${file}`, `${fileDirname}`, `${relativeFile}`, `${root}`, `${line}`, `${selectedText}`, `${env:NAME}`
2. **Running**: task picker cmd+shift+r (shared picker, recent tasks first, source shown as a badge); each task runs in a real terminal (phase 3) opened with the phase 6.1 rule as a new pane split right of the active editor pane or reusing that task's previous terminal tab when it exists (rerun clears it); the terminal title shows the task label and a status dot (running, success, failed with exit code). Rerun last task cmd+alt+r, stop running task from the tab context and command palette. Tasks run through the user's login shell so PATH matches
3. **Clickable errors**: problem matchers for rustc/cargo (`--> path:line:col`), Go, TypeScript/tsc/eslint, Python tracebacks and pytest, generic `path:line:col: message`; matched locations are underlined and clickable in the terminal (extend phase 3 link detection with task specific matchers) and collected into the diagnostics list (source "task", cleared on rerun), so F8 jumps through them
4. **Test discovery in the editor**: tree-sitter queries find tests: Rust `#[test]`/`#[tokio::test]` fns and `mod tests`, Python `test_*` functions and `Test*` classes (pytest), Go `func TestXxx(t *testing.T)`, JS/TS `test(`/`it(`/`describe(` calls. Gutter ▶ button on each (run), context menu run/debug placeholder (debug comes in phase 12); commands "Run test at cursor" (`cmd+alt+t`), "Run tests in file", "Run all tests"
5. **Test commands**: build the right command per framework: `cargo test -p <pkg> <path::to::test> -- --exact`, `pytest path::Class::test`, `go test ./pkg -run '^TestXxx$'`, vitest/jest `-t "<name>" <file>` (detect from package.json deps)
6. **Test results**: parse results when possible (cargo test output lines `test x ... ok|FAILED`, pytest `-rA` summary or `--junitxml` to a temp file, `go test -json`, vitest/jest `--reporter=json` to a temp file) and show: gutter ▶ turns into ✓/✗ with the last result, a "Tests" sidebar tab listing tests from the last runs grouped by file with status, duration and failure output (click opens location, rerun buttons, filter failed only). Rerun last test run cmd+alt+shift+t
7. Theme slots for task/test status colors; README section; command palette entries for everything

### Acceptance

- on this repo: cargo tasks detected, run in a terminal pane, rustc errors clickable and in diagnostics, ▶ on a `#[test]` runs only that test and shows ✓/✗, Tests tab lists results
- fixture projects in the scratchpad for Python (pytest), Go, JS/TS (vitest or jest if installable locally via npm in the fixture, else parsing tests only), Makefile and justfile detected and runnable where the tool exists
- clippy clean, unit tests for detection, variable expansion, matchers, command building, result parsing

## Phase 8.2: Keys

1. **cmd+t**: opens an untitled editor as a new tab in the target pane (phase 6.1 rule 3 without the already open check), same as the current cmd+n behavior
2. **cmd+n**: opens a brand new window with no root: one empty pane with key hints (including "Open folder" cmd+shift+o and cmd+p disabled until a root exists), sidebar shows an "Open folder" button; no session restore for it, closing it does not quit the app if other windows remain. Opening a folder in that window sets its root as today. Make sure everything keyed by window (IPC routing to the most recent active window, status bar, git model, watcher, LSP roots, session save) works with several windows and with a window without root
3. Update command palette names, README keys, tests (cmd+t target, new window has no root and does not break IPC routing)

## Phase 8.1: Fixes after phase 8

1. **Nerd Fonts by default**: embed `SymbolsNerdFontMono-Regular.ttf` (Nerd Fonts symbols only release, MIT; license file next to it, credit in README) under `crates/theme/assets/fonts`, load it at startup with `cx.text_system().add_fonts`, and add it as a font fallback (gpui `FontFallbacks`) for editor, terminal, UI and file tree text, so icons render with any primary font. Default `font_family`/`terminal_font_family` when unset: first installed of `JetBrainsMono Nerd Font Mono`, `Hack Nerd Font Mono`, `FiraCode Nerd Font Mono`, `MesloLGS Nerd Font Mono`, else `Menlo` (detect with the gpui text system font list once at startup). Terminal: nerd glyphs keep the cell grid (no shifting of following cells), wide icon glyphs may overflow into the next cell when it is empty like other terminals do. Test with powerline/starship style prompts (e.g. `printf` of U+E0B0, U+F418, U+E718 in the terminal) and in the editor
2. **Titlebar double click**: double click on empty titlebar area (not on buttons, root name or branch pill) calls `window.titlebar_double_click()` so it honors the macOS setting (zoom or minimize). Also make the empty pane tab bar area double click keep opening an empty editor (unchanged), only the titlebar strip zooms
3. Tests: font family resolution order, fallback present in the font used by editor/terminal; clippy clean

## Phase 8: Polish

1. **Keymap**: `~/.config/neutronium/keymap.toml` with entries `{ key = "cmd-shift-k", action = "editor::DeleteLine", context = "Editor" }` and `action = ""` to unbind; merged over the built in defaults (keep defaults in one table in code so README, palette and keymap share it). Invalid entries produce a notice with the line, never a crash. Command palette shows the effective bindings. Command "Open keymap file" creates the file with a commented example
2. **Hot reload**: watch `config.toml`, `keymap.toml` and `themes/` with `notify`; on change reparse and apply live (theme colors, fonts, sizes, soft wrap, sidebar position, inlay hints, LSP settings via `workspace/didChangeConfiguration`, keymap rebinding). Parse errors keep the previous config and show a notice
3. **Themes**: add built in Catppuccin Latte, Frappé, Macchiato (official palettes, same mapping as Mocha, Latte as light). Theme picker `cmd+k cmd+t` in the shared picker with live preview while moving the selection, enter persists the choice to `config.toml` (edit only the `theme` key preserving the rest of the file with `toml_edit`), esc restores. Add the missing slots from 5.1 (italic comments flag, parameter color) and use them
4. **Settings UI**: command "Settings" (cmd+,) opens a settings item in the target pane: sections Appearance (theme, UI font, editor font family/size, terminal font), Editor (soft wrap, inlay hints, format on save per language, follow active file), Terminal (scrollback, shell), Git (auto fetch), Layout (sidebar position). Controls write to `config.toml` via `toml_edit` (comments preserved) and hot reload applies them; button "Open config.toml" for the rest. Keep it simple and pretty: toggles, dropdowns, number steppers
5. **Session restore**: per root, save the pane tree (split axes and ratios), each pane's tabs (editor path, scroll and cursor position, preview flag; terminal cwd; diff/history views with their args), active pane/tab, sidebar state, to `~/Library/Application Support/neutronium/sessions/<hash of root>.json` on change (debounced 1s) and on quit. Restore on launch for the root (terminals start a fresh shell in the saved cwd; untitled and dirty buffers: keep it simple, untitled buffers are not restored, quit confirm still protects dirty ones). Missing files are skipped. Config `restore_session = true`
6. **Performance pass**: measure and report startup to first frame (target < 200ms release), memory with a big repo open, idle CPU with editor + terminal + LSP open, typing latency in a 50k line file, scrolling. Fix hotspots found (profiling with `cargo flamegraph` or `samply` if available, else timing logs removed afterwards). Release profile: `lto = "thin"`, `codegen-units = 1`, `opt-level = 3`, `strip = true`, `panic = "abort"` if nothing relies on unwinding
7. **Packaging**: app icon (original design: a stylized neutron/atom mark in Catppuccin mauve on a dark rounded square, made as SVG, rendered to `.icns` with `sips`/`iconutil`), `Info.plist` (bundle id `me.mbianchi.neutronium`, version from Cargo, document types for text files so "Open with" works, high resolution), script `scripts/make-app.sh` that builds release, assembles `Neutronium.app` with `neutronium` and `neu` inside (`Contents/MacOS`), ad hoc codesign (`codesign -s -`), and creates `dist/Neutronium.dmg` with `hdiutil` (app + Applications symlink). `neu --install` must work from inside the bundle. `dist/` in .gitignore
8. README: keymap, themes, settings, session, packaging

### Acceptance

- editing config/keymap/theme files applies live; theme picker previews and persists; settings UI changes persist and keep comments in config.toml
- relaunching restores panes, tabs, cursors and terminal cwds
- startup < 200ms in release, numbers reported; `scripts/make-app.sh` produces a working `.app` and `.dmg` that launch from Finder
- clippy clean, tests pass (keymap merge, config edit preserving comments, session serialize/restore, theme lookup)

## Phase 7: LSP

Servers found on PATH, no automatic downloads. Protocol, document sync, position encoding and response handling in the gpui free `lsp` crate, tested against a fake server (scripted stdio process)

1. **Server registry**: built in defaults per language: rust `rust-analyzer`, python `pyright-langserver --stdio` (fallback `pylsp`), typescript/javascript `typescript-language-server --stdio`, go `gopls`, bash `bash-language-server start`, toml `taplo lsp stdio`, json `vscode-json-language-server --stdio`, markdown `marksman server`. Override or add in `config.toml` (`[lsp.<language>] command = [...]`, `initialization_options`, `settings`, `format_on_save = bool`, `enabled = bool`). Missing binary: one dismissable notice per language per session, editor works without LSP
2. **Client**: one server per (language, workspace root), started lazily on first opened file, JSON RPC over stdio on background threads, request ids, cancellation (`$/cancelRequest` when superseded), timeouts, `workspace/configuration`, `window/showMessage` and `$/progress` (status bar spinner with server name). Crash: restart with backoff (max 3), status bar indicator; graceful shutdown on quit. Position encoding negotiate utf-8 or utf-16 and convert from rope char offsets correctly
3. **Document sync**: didOpen/didClose per buffer (shared buffers count once), incremental didChange from the buffer edit stream (fallback full), didSave; watched files notifications from the phase 4 watcher
4. **Diagnostics**: squiggly underlines (error red, warning yellow, info/hint subtle) from theme slots, gutter icons, hover tooltip with message and source, status bar counts (click opens a diagnostics list picker for the workspace), F8/shift+F8 next/prev diagnostic. File tree and tabs tint files with errors
5. **Completion**: triggered by trigger characters and identifier typing (debounced 50ms), popup under the cursor with kind icons, label, detail, fuzzy filtered client side while typing, documentation side panel for the selected item (resolve on select), enter/tab accept, esc closes, ctrl+space manual trigger. Apply text edits and additional edits, snippets with tab stops ($1, $2, ${1:default}, $0) navigated by tab/shift+tab. Works with multi cursor for simple insertions
6. **Hover**: cmd held hover or after 600ms mouse rest shows a popover with markdown rendered (headings, code blocks highlighted with tree-sitter, inline code, links); keyboard `cmd+k cmd+i`
7. **Navigation**: F12 or cmd+click go to definition (opens in the target pane per phase 6.1, jumps to range), cmd+F12 go to implementation, shift+F12 find references in a picker with preview line, alt+F12 type definition; back/forward navigation stack ctrl+- / ctrl+shift+-
8. **Rename**: F2 opens an inline input at the symbol (prepareRename when supported), applies the workspace edit across files: open buffers edited as one undo step each, other files written to disk; summary notice
9. **Code actions**: lightbulb in the gutter on the cursor line when actions exist (requested on cursor rest, debounced), cmd+. opens a picker with quick fixes and refactors; apply workspace edits and run commands (`workspace/executeCommand`)
10. **Formatting**: cmd+shift+i formats the document (or selection with range formatting), format on save per language (default on for rust and go, off otherwise, configurable), with a timeout so saving never hangs
11. **Inlay hints**: type and parameter hints rendered inline in muted style, refreshed on visible range changes and edits (debounced), toggle with ctrl+alt+h and config `inlay_hints = true`
12. **Signature help**: popup above the cursor while typing call arguments (trigger chars `(` `,`), active parameter highlighted, up/down for overloads
13. **Symbols**: `cmd+alt+o` workspace symbols and `cmd+shift+.` document symbols in the shared picker (cmd+t and cmd+shift+o are already taken)
14. Theme slots for diagnostics, inlay hints, popovers; README section on LSP setup and keys

### Acceptance

- with rust-analyzer on this repo: diagnostics, completion with snippets, hover, go to definition/references, rename across files, code actions, format on save, inlay hints, signature help all work
- typing stays smooth while the server is busy (no UI blocking), server crash recovers, missing server shows a single notice
- unit tests with the fake server for sync, encoding conversion, completion edit application, snippet parsing, workspace edit application, restart logic; clippy clean, idle CPU ~0 with servers idle

## Phase 6.1: Pane model rework

The window becomes one split tree of panes; each pane owns a tab bar with an ordered list of items (editors, terminals, diff, history mixed) and an active item. Window level tabs are removed. Keep the model (pane list ops, target pane rule, preview replacement, drop zone math) gpui free and unit tested

1. **Model**: `Workspace { tree: SplitTree, panes: HashMap<PaneId, Pane>, active_pane, focus_history }`, `Pane { items: Vec<ItemHandle>, active: usize, preview: Option<usize> }`. Pane MRU history kept for the target rule. Titlebar keeps traffic lights and shows the root name (and branch) centered; each pane renders its own tab bar on top (same look as today: middle click closes, close button on hover, dirty dot, horizontal scroll, active pane tab bar slightly highlighted)
2. **Closing**: cmd+w and middle click close a tab (dirty and busy terminal confirms as today); closing the last tab of a pane removes the pane and collapses the split, unless it is the only pane, which then shows an empty state with key hints. Terminal shell exit closes its tab
3. **Target pane rule for files** (explorer, `neu`, cmd+p, find in files, terminal cmd+click links, git diff/history views): if the file is already open in a pane, activate that tab and focus it; else the active pane if its active item is not a terminal; else the most recently focused pane whose active item is not a terminal; else split right of the active pane with a new pane. The file opens as a new tab in that pane (or replaces its preview tab, see 5)
4. **Terminals**: ctrl+` splits the active pane to the right and puts a new terminal in the new pane, whatever the active pane holds (so editor then terminal gives editor left, terminal right; a second ctrl+` from the terminal splits the terminal pane). cmd+shift+t adds a terminal as a new tab in the active pane
5. **Explorer**: single click on a file opens it in a **preview tab** (italic title) in the target pane, replacing that pane's existing preview tab; it becomes a normal tab on edit, double click on the tab or on the tree row, or when dragged. Single click on a dir toggles it. Middle click on a file opens it as a normal tab in a new split right of the target pane. Keyboard enter opens as normal tab
6. **Empty editors**: cmd+n opens an untitled editor as a new tab in the target pane (rule 3 without the already open check); double click on the empty area of a pane tab bar opens it in that pane; cmd+t opens it in the active pane
7. **Tab drag and drop**: drag a tab to reorder within its bar, drop on another pane's tab bar to move it there (insertion indicator), drop on a pane body to move (center zone) or split (edge zones, outer 25% left/right/top/bottom) with a translucent overlay showing the result; dragging out the last tab of a pane removes that pane. Dropping tree rows and Finder files on pane zones follows the same zones (opens as tab or split)
8. **Splits and focus**: cmd+\ and cmd+shift+\ split the active pane moving a new view of the active item (editor: same buffer, terminal: new terminal in the same cwd, others: duplicate) into the new pane; cmd+alt+arrows move focus between panes by geometry (left/right/up/down), ctrl+tab and cmd+shift+[ ] cycle tabs within the active pane, cmd+1..9 select tab by index in the active pane
9. **`neu`**: default follows rule 3 (opens the file as a tab in the editor pane, not a split); new flag `neu -s` opens in a split right of the origin terminal; `-t` kept as an alias of the default for compatibility; `-w` unchanged. Update usage and README
10. Update everything that used window tabs (IPC routing, focus_path, view_key reuse, follow active file, status bar, dirty quit confirm, command palette actions) and the README keys

### Acceptance

- the user's scenario: editor open, ctrl+` gives editor left and terminal right as separate panes; ctrl+` with the editor focused splits the editor, with the terminal focused splits the terminal; opening a file from explorer or `neu` in the terminal adds a tab on top of the editor pane
- single click preview works and is replaced by the next single click; cmd+n and double click on empty tab bar give an empty editor; closing the last tab removes the pane
- tab drag reorder/move/split works; clippy clean, tests pass (target rule, preview replace, pane removal, drop zones, geometric focus)

## Phase 6: Search

Matching, ranking, search engine and replace logic in the gpui free `search` crate, unit tested

1. **Modal picker component** (shared by finder, palette, go to line, later LSP pickers): centered floating panel near the top, input + virtualized result list, up/down/ctrl+n/ctrl+p, enter accepts, esc closes, click outside closes, matched chars highlighted, theme styled with shadow and rounded corners
2. **Fuzzy file finder** (cmd+p): file index of the root built in background with `ignore` (respects gitignore, hides ignored by default, toggle to include), kept fresh by the phase 4 watcher; matching with `nucleo` on the relative path (filename matches ranked higher), recently opened files first when the query is empty. Shows icon, filename, dir. Supports `file:line:col`. Enter opens in a new tab (or focuses the existing pane), cmd+enter opens in a split right. Fast on 100k files (first results < 50ms after typing)
3. **Find in files** (cmd+shift+f): sidebar tab "Search" next to Files and Git. Query input with toggles case, whole word, regex; include and exclude glob inputs; uses `grep-searcher`/`grep-regex` + `ignore` walker in parallel on background threads, streaming results, cancel on new query (debounce 150ms), cap at 10k matches with a notice. Results grouped by file (collapsible, match count), each line with the match highlighted; click opens the file at the match and selects it; selected text in the focused editor prefills the query
4. **Replace in files**: replace input (toggle), regex capture groups supported, preview per match (strike old, show new), replace in file / replace all with confirm; edits go through open buffers when the file is open (undoable there), else written to disk; refresh results after
5. **Command palette** (cmd+shift+p): lists all registered actions with human names and their key bindings, fuzzy matched, recent commands first; runs the action on the previously focused element
6. **Go to line** (ctrl+g): small picker accepting `line` or `line:col`, moves the cursor and centers it
7. README keys, idle CPU ~0, clippy clean, tests for ranking, `file:line` parsing, glob filters, replace with captures, streaming cancel

## Phase 5.1: Fixes after phase 5

1. **Diff horizontal scroll**: long lines in `DiffView` are no longer truncated. Horizontal trackpad/shift+wheel scroll moves the line content; reuse the editor `AxisLock` (move `scroll_lock.rs` somewhere shared or expose it) so gestures do not go diagonal. Side-by-side: one shared `scroll_x` for both halves, gutters (line numbers, +/- column) stay fixed, each half clips its own content; inline mode same. Clamp to the longest visible line width plus some padding. Keep hunk buttons fixed (not scrolled)
2. **Sidebar on the right**: `sidebar_position = "left" | "right"` in `config.toml` (default left), plus an action "Toggle sidebar position" (cmd+alt+b) and an entry in the sidebar header menu or context menu; the choice is persisted in `state.json` and overrides config once toggled. Resize handle, borders and drag behavior mirror correctly; titlebar traffic lights and tab bar layout stay right in both positions
3. **Catppuccin Mocha default**: built in theme `catppuccin-mocha` using the official palette (rosewater f5e0dc, flamingo f2cdcd, pink f5c2e7, mauve cba6f7, red f38ba8, maroon eba0ac, peach fab387, yellow f9e2af, green a6e3a1, teal 94e2d5, sky 89dceb, sapphire 74c7ec, blue 89b4fa, lavender b4befe, text cdd6f4, subtext1 bac2de, subtext0 a6adc8, overlay2 9399b2, overlay1 7f849c, overlay0 6c7086, surface2 585b70, surface1 45475a, surface0 313244, base 1e1e2e, mantle 181825, crust 11111b). Follow Catppuccin's style guide for mappings: editor bg base, panels/sidebar mantle, tab bar and titlebar crust, borders surface0, selection overlay2 at ~25% alpha, cursor rosewater, accent mauve; syntax keyword mauve, string green, number/constant peach, function blue, type yellow, comment overlay2 italic, operator sky, punctuation overlay2, property/variable member lavender, attribute yellow, tag mauve, parameter maroon if a slot exists; git modified yellow, added green, deleted red, conflict peach; diff bgs green/red at low alpha; ANSI colors from Catppuccin's terminal spec; graph lanes from the accent colors. Make it the default when `theme` is unset; existing dark and light stay available. Credit Catppuccin (MIT) in README
4. Unit tests where logic is involved (scroll clamp, position persistence, theme lookup default)

## Phase 5: Git client

Reads (status, diff, log, blobs) via `git2` for speed; writes and network (stage/unstage, hunk staging, commit, checkout, branch ops, fetch/pull/push) via the `git` CLI so hooks, signing, credential helpers, ssh-agent and user config just work. All git work on background tasks, UI never blocks. Diff/hunk/graph logic gpui free and unit tested (fixture repos in temp dirs)

### Steps

1. **`git` crate API**: `Repo` (discover from root), `status()` (reuse phase 4 provider), `diff_file(path, Staged|Unstaged|Commit(oid))` returning hunks with line numbers both sides, `log(range, limit, skip)` paged, `commit_detail(oid)` (message, author, date, parents, changed files with stats), `branches()`, `head()`, ahead/behind of upstream. CLI runner with streaming stderr, error surfaced as text
2. **Git panel** (sidebar tab next to Files, cmd+shift+g; sidebar header gets icon tabs Files / Git): sections Staged and Changes (plus Conflicts when present), rows with icon, name, dir, status letter in theme git colors. Hover buttons: stage/unstage, discard (confirm). Section buttons stage all / unstage all. Click opens the diff, double click opens the file
3. **Commit box** on top of the panel: multiline message editor (reuse `Editor` in a small mode or `LineInput` multiline), placeholder with branch name, cmd+enter commits, "amend" toggle (prefills last message), commit disabled when nothing staged or message empty; errors (e.g. hook failure) shown inline. After commit refresh everything
4. **Diff view item** (`DiffView` implements `Item`, opens in a new tab or focuses the existing one for that file/mode): side-by-side by default, two read only editors sharing one vertical scroll (synced rows with filler blank rows for added/removed blocks), syntax highlighting reused from editor, added/removed line backgrounds plus word level intra line highlights (diff of changed line pairs), line numbers both sides, collapsed unchanged regions with "expand" (3 lines context default). Toggle inline/unified with a button and alt+u. Next/prev hunk alt+down/up. Toolbar: file path, mode (staged/unstaged/commit), stats. Live refresh when the file or index changes
5. **Hunk staging**: in unstaged diff each hunk has "Stage hunk" and "Discard hunk" (confirm); in staged diff "Unstage hunk". Implemented by building a patch for the hunk and `git apply --cached` (or `--reverse`, or apply to worktree for discard). Also stage selected lines when a selection spans part of a hunk if feasible, else hunk only
6. **Gutter markers**: in the editor gutter thin colored bars for added/modified lines and a small triangle for deleted lines, computed against the index on a background task (debounced 200ms after edits, via in memory diff of buffer text vs index blob with `similar` or git2 diff of buffers). Click a marker shows the hunk inline popover with revert and stage buttons
7. **History view item** (cmd+shift+h or button in git panel, opens in a tab): virtualized commit list (paged loading while scrolling, fast on 100k commit repos), columns graph, message (with branch/tag/HEAD pills), author, relative date, short sha. Graph lanes computed incrementally (gpui free algorithm, unit tested on merges and multiple branches), drawn as colored lines and dots with a palette from theme. Select a commit shows a detail pane below/right: full message, author, date, parents (clickable), changed files list; click a file opens its commit diff. Filter box by message/author/sha, toggle "current branch only"/"all branches". History for a single file from the file tree/editor context menu ("File history")
8. **Branches**: status bar shows current branch and ahead/behind counters; clicking opens a picker popover (fuzzy filter, local and remote branches, recent first): checkout (warn on dirty tree conflicts using git's own error), create from current, rename, delete (confirm, force delete if unmerged after second confirm)
9. **Fetch/pull/push**: buttons in the git panel header and status bar sync button; pull uses user's config (`git pull`), push sets upstream automatically for new branches (`git push -u origin <branch>`), progress spinner, errors in a dismissable notice. Auto fetch every 10 min when the window is active (config `git_auto_fetch = true`), never prompting (use `GIT_TERMINAL_PROMPT=0`)
10. **Conflicts**: conflicted files listed in their section, open them in the editor with conflict markers highlighted (ours/theirs backgrounds) and "accept ours/theirs/both" code lenses; mark resolved stages the file
11. Theme slots: `diff_added_bg`, `diff_removed_bg`, `diff_added_word`, `diff_removed_word`, `graph_lanes` (palette), conflict colors; dark and light
12. README: git keys and features

### Acceptance

- in a real repo: stage/unstage files and hunks, discard with confirm, commit (with hooks and signing if configured), amend; diff side-by-side/inline correct and readable with word highlights; gutter markers update while typing
- history with graph renders correctly on a repo with merges, scrolls smoothly on a large repo (generate one with many commits in the scratchpad), commit detail and commit diffs work, file history works
- branch picker checkout/create/delete; fetch/pull/push work with the user's credentials (test push only against a local bare repo in the scratchpad)
- idle CPU ~0, clippy clean, unit tests for hunk parsing, patch building, intra line diff, side-by-side row alignment, graph lanes

## Fix: diagonal horizontal scroll (done)

Bug: in the editor (soft wrap off) a horizontal trackpad/mouse scroll also moves the text vertically. Cause: the `on_scroll_wheel` in `crates/editor/src/render.rs` applies `delta.x` while the inner `uniform_list` applies `delta.y` of the same event

1. Replace that bubble handler with a `window.on_mouse_event::<ScrollWheelEvent>` registered in the editor canvas paint, `DispatchPhase::Capture`, only when the mouse is inside the editor bounds
2. Axis lock per gesture: on `TouchPhase::Started` reset the lock, on the first event with a non zero delta lock to the dominant axis (|x| > |y| means horizontal), reset on `Ended`; events without a touch phase (plain mouse wheel, always `Moved`) use the dominant axis of each event. Shift+wheel counts as horizontal
3. Horizontal lock: update `scroll_x` (clamped as now), `cx.stop_propagation()` so the list does not scroll vertically, notify. Vertical lock: ignore `delta.x` and let the event through. With soft wrap on keep today's behavior (vertical only)
4. Unit test the axis lock logic as a small gpui free struct; check the terminal and file tree do not have the same issue

## Phase 4: File manager

Keep tree model, sorting, path ops and git status mapping gpui free and unit tested

### Steps

1. **Workspace root**: `neutronium <dir>`, `neu <dir>` (replaces the phase 3 error: inside a terminal opens/focuses that root in the current window, outside opens a new window) and cmd+shift+o (folder dialog) set the window root. With only a file argument the root is the enclosing git repo, else the file's dir. Each window has one root; last root restored on launch without args (`~/Library/Application Support/neutronium/state.json`)
2. **`files` crate, model**: lazy tree, a directory is read only when expanded (`std::fs::read_dir` on a background task). Sort dirs first, then case insensitive natural order. Hide only `.git`; everything else shown, gitignored entries (via `ignore` crate gitignore matcher) dimmed; toggle "hide ignored" (persisted in state.json). Flatten visible rows into a list for rendering, keep expansion state across refreshes
3. **Watcher**: `notify` with FSEvents on the root, debounce 100ms, refresh only affected expanded dirs; open editors whose file changed on disk reload if not dirty (dirty: show a "changed on disk" marker in the tab, no auto reload), deleted files mark the tab title as deleted
4. **View**: sidebar on the left, toggle with cmd+b, resizable by dragging its edge (width persisted), `uniform_list` rows with indent guides, chevrons, hover/selected/focused styles in theme colors, root name as header with buttons new file, new folder, collapse all, refresh. Smooth even on a 100k files repo (only visible rows rendered)
5. **Icons**: small colored icons by extension and well known names (rust, toml, json, md, py, js, ts, go, sh, yaml, html, css, lock, git files, images, folder open/closed) as embedded SVGs in `crates/files/assets/icons` rendered with gpui `svg()`; simple consistent minimal style, own drawings (no copied icon packs with incompatible licenses; MIT/ISC sets like Lucide are fine with attribution in README)
6. **Mouse**: single click selects (and toggles dirs), **double click on a file opens it** in a new tab, or focuses the pane already showing it. Middle click opens it in a split right of the focused pane. Right click context menu: New file, New folder, Rename, Delete, Duplicate, Copy path, Copy relative path, Reveal in Finder, Open in terminal (terminal split cwd = that dir), Open in split right
7. **Keyboard** (when sidebar focused): up/down, left/right collapse/expand, enter opens files and toggles dirs, F2 rename, cmd+backspace delete, cmd+n new file in selected dir, type to jump to entry by prefix. cmd+shift+e focuses the sidebar and reveals the active file
8. **File ops**: inline rename/new entry editor inside the row (validation for empty names, `/`, existing names); delete moves to macOS Trash (`trash` crate) after a confirm dialog; duplicate creates `name copy.ext`. Renaming or moving an open file updates its editor path and tab title
9. **Drag & drop**: drag files/dirs onto a dir to move them (drop target highlight, auto expand dir after hovering 600ms, refuse moving a dir into itself); alt while dropping copies. Dropping a tree row onto an editor/terminal pane opens it there (terminal: inserts the quoted path). Files dragged in from Finder onto the tree copy them, onto a pane open them
10. **Follow active file**: when the focused editor changes, expand ancestors, select and scroll its row into view (toggle `follow_active_file` in config, default true)
11. **Git status**: `git2` status on the root repo (background task, refreshed by the watcher and on focus), colors: modified (yellow), added/untracked (green), deleted (red), conflicted, ignored (dimmed); parent dirs inherit the strongest child status (dot). Add theme slots `git_modified`, `git_added`, `git_deleted`, `git_conflict`. Expose the status provider from the `git` crate so phase 5 reuses it
12. README: sidebar keys, root handling

### Acceptance

- open a folder, browse, double click opens files, middle click opens in new tab; create, rename, delete (to Trash), duplicate, drag and drop move/copy work and the tree updates by itself on external changes
- git colors match `git status`, ignored dimmed, follow active file works
- 100k files repo (e.g. clone of a large project into the scratchpad) stays smooth, memory bounded, idle CPU ~0 with watcher running
- clippy clean, unit tests for sorting, flattening, path validation, move rules, status propagation

## Phase 3: Terminal

### Steps

1. **`terminal` crate**: wrap `alacritty_terminal` (`Term`, `EventLoop`, `tty::new`) with the user's `$SHELL` as login shell (fallback `/bin/zsh`), cwd from the context (see 7), `TERM=xterm-256color`, `COLORTERM=truecolor`, scrollback 10k lines (`terminal_scrollback` in config). PTY events wake the view through a channel; coalesce redraws to at most one per frame, zero work when idle
2. **Rendering**: own gpui element painting only the visible grid: batch runs of cells with the same style into one shaped text run, backgrounds as merged quads, cursor shapes (block/beam/underline, hollow when unfocused), bold/italic/dim/underline/strikethrough/inverse, 256 and true colors, ANSI palette from theme (add 16 `ansi_*` slots to `Theme`, dark and light). Same font as editor unless `terminal_font_family`/`terminal_font_size` set. Resize the PTY on layout change (cols/rows from cell size)
3. **Input**: keys to escape sequences (arrows, function keys, ctrl/alt combos, alt as meta, app cursor mode), text via input handler (IME), bracketed paste, cmd+c copies selection, cmd+v pastes, cmd+k clears. App keybindings (cmd+t, cmd+w, cmd+\, focus moves...) keep working while the terminal is focused
4. **Mouse and scroll**: wheel scrolls scrollback (or sends to app when mouse mode/alt screen), drag selects, double click word, triple click line, shift+click extends; mouse reporting (SGR) for apps like vim/htop
5. **Links**: detect URLs and `path[:line[:col]]` under the cursor on cmd hover (underline, pointer cursor), cmd+click opens URLs with `open`, files in an editor split to the right of the terminal (relative paths resolved against the terminal cwd), jumping to line/col
6. **Search in scrollback**: cmd+f opens a find bar like the editor one (reuse its view if practical, else same look), case/regex toggles, enter/shift+enter, highlights matches, scrolls to the current one
7. **Shell integration**: track cwd via OSC 7; inject it automatically for zsh and bash (ZDOTDIR wrapper for zsh, `--rcfile` wrapper for bash, both sourcing the user's own rc files first, scripts embedded in the binary and written to `~/Library/Application Support/neutronium/shell/`). Window title from OSC 0/2 becomes the item title (fallback: cwd basename). New terminal cwd: focused terminal cwd, else focused editor file dir, else workspace root, else `$HOME`
8. **Workspace integration**: `Terminal` implements `Item`. ctrl+` opens a terminal split to the right of the focused pane; cmd+shift+t opens a terminal in a new tab. Closing: when the shell exits the pane closes; closing a pane with a running foreground child (not just the idle shell) asks for confirmation. Dirty dot not used for terminals
9. **IPC (`ipc` crate)**: the app listens on a Unix socket `~/Library/Application Support/neutronium/neu.sock` (remove stale socket on start, single instance: if another instance answers, forward argv to it and exit). Protocol: newline delimited JSON, `{"cmd":"open","paths":[{"path","line","col"}],"mode":"split"|"tab","origin":"<terminal id>"|null,"wait":bool}`, reply `{"ok":true}` or error. Each terminal gets env `NEUTRONIUM_SOCKET` and `NEUTRONIUM_TERMINAL_ID`, and the dir of the `neu` binary prepended to `PATH`
10. **`neu` CLI (`cli` crate, binary `neu`)**: `neu [-t] [-w] <path[:line[:col]]>...`. Inside a terminal (env set): default opens the first file in a split to the right of the origin terminal and further files split that pane downward, `-t` opens in a new tab. Outside: opens in a new tab of the running instance, or launches `neutronium` with the paths if no instance answers. `-w` waits until the opened editors are closed (so `EDITOR="neu -w"` works for git commit). Non existing paths create a new unsaved buffer at that path. `neu --install` symlinks itself to `/usr/local/bin/neu` (or `~/.local/bin` if not writable, printing a PATH hint)
11. README: terminal keys, `neu` usage and install

### Acceptance

- zsh with prompt themes (oh-my-zsh/starship), vim, htop, less, git log pager render and behave correctly; colors and resize are right
- `cat` of a large file (100MB) does not freeze the UI and memory stays bounded by scrollback
- `neu file.rs:10` from an integrated terminal opens a split to the right at line 10; `neu -t` opens a tab; `neu` from iTerm opens a tab in the running app or launches it; `git commit` with `EDITOR="neu -w"` waits
- cmd+click links, scrollback search and OSC 7 cwd tracking work
- idle CPU ~0 with terminals open, clippy clean, unit tests for key encoding, link detection, path:line parsing, IPC protocol

## Phase 2: Editor

Keep editing logic (buffer, selections, edits, undo, find) in plain Rust modules unit tested without gpui; the view only maps input to commands and renders

### Steps

1. **Shared buffers**: buffer becomes an `Entity<Buffer>` shared by all editors on the same path (open registry in `Workspace` keyed by canonical path). Split and new tab with a focused file editor open a second view on the same buffer; edits and dirty state propagate to every view
2. **Selections and multi cursor**: `Vec<Selection { anchor, head }>` kept sorted and merged when overlapping, offsets in chars adjusted after every edit. Shift+arrows/home/end/cmd+arrows extend; alt+left/right word moves (with shift extends); cmd+a select all; cmd+l select line. Multi cursor: cmd+click adds a cursor, cmd+d adds the next occurrence of the selection (or selects the word), alt+shift+up/down adds a cursor on the line above/below, esc collapses to one cursor. Every edit applies to all selections
3. **Mouse**: click places cursor, drag selects, double click selects word, triple click selects line, shift+click extends, autoscroll while dragging outside the view
4. **Scroll**: horizontal scroll (trackpad and shift+wheel) when soft wrap is off, keep the primary cursor visible after moves, smooth trackpad scrolling
5. **Soft wrap**: toggle with alt+z, default from `config.toml` (`soft_wrap = false`). Wrap at the viewport width, cache wrapped rows per line and invalidate on edit/resize, gutter shows the number only on the first visual row, up/down move by visual row
6. **Undo/redo**: cmd+z, cmd+shift+z. Transactions store edits plus selections before/after; consecutive typing groups until a pause of 300ms, cursor jump or non insert edit
7. **Clipboard**: cmd+c/x/v via gpui clipboard; empty selection copies/cuts the whole line; with N cursors and N clipboard lines paste one per cursor
8. **Highlighting**: tree-sitter with grammars rust, toml, json, markdown, python, javascript, typescript/tsx, go, bash (language picked from extension). Use the grammars' `highlights.scm` queries, map capture names to theme syntax slots (keyword, function, type, string, number, comment, constant, variable, property, operator, punctuation, attribute, tag). Incremental reparse with `InputEdit` after each edit, run parsing on a background task and only highlight visible rows. Extend `Theme` syntax slots as needed
9. **Brackets**: highlight the matching bracket of the one next to the cursor (tree-sitter aware or simple scan skipping strings/comments when no grammar). Auto close `() [] {} "" ''` (skip quotes inside words), typing a closing char over an auto inserted one moves past it, backspace between an empty pair deletes both, wrap the selection when typing an opening char
10. **Comment toggle**: cmd+/ toggles line comments for all lines touched by the selections, comment token per language (`//`, `#`, none for json; markdown uses `<!-- -->` as block)
11. **Find/replace in file**: cmd+f opens a bar on top of the editor (query, case sensitive, whole word, regex toggles, match counter), enter/shift+enter next/prev, highlight all visible matches, cmd+alt+f shows replace with replace one / replace all (single undo transaction), esc closes
12. **Cursor blink**: blink only when the window is active and the editor focused, period 500ms, pause blinking while typing and stop (solid) after 10s of inactivity so idle CPU goes back to 0
13. **Carried from phase 1**: confirm dialog (save, discard, cancel) when closing a dirty pane/tab or quitting with dirty buffers, the last view of a buffer is the one that asks. Load `~/.config/neutronium/themes/<name>.toml` (partial overrides on top of the built in dark theme), plus a built in light theme
14. Current line highlight and current line number in the gutter in accent color, selection color with rounded corners if gpui makes it easy

### Acceptance

- all items above work manually; unit tests for selections merge, multi cursor edits, undo grouping, word motions, soft wrap row mapping, bracket matching, comment toggle, find/replace
- opening a 50k line file stays smooth (scrolling and typing), highlighting does not block typing
- idle CPU back to ~0 after 10s, clippy clean, README keys updated

## Phase 1: Foundation

### Steps

1. Install Rust with rustup (stable, `rustup component add clippy rustfmt`). `git init`, `.gitignore` (`/target`)
2. Create the workspace with the crates `app`, `workspace`, `editor`, `theme` (others come later). Root `Cargo.toml` with `[workspace.dependencies]`, edition 2024
3. Add `gpui` from `https://github.com/zed-industries/zed` pinned with `rev` to a recent commit that builds, feature `runtime_shaders`. Verify a hello world window opens before going on. If gpui is published on crates.io in a buildable version, prefer that
4. `theme` crate: `Theme` struct (bg, panel bg, border, fg, muted fg, accent, tab active/inactive, selection, cursor, plus syntax slots for later). One built in dark theme, polished (Zed One Dark / Tokyo Night style palette). Load `~/.config/neutronium/config.toml` with `theme` and `font_family`/`font_size` fields, defaults when missing. Font default: `Menlo` (system), UI font system default
5. `workspace` crate:
   - `SplitTree`: enum `Leaf(PaneId)` / `Split { axis, ratio, a, b }`; ops: split pane (horizontal/vertical), close pane (collapse parent), focus next/prev, resize by dragging the divider. Unit test the tree logic
   - `Pane`: holds one item implementing an `Item` trait (`title()`, `is_dirty()`, render via gpui `Render`)
   - `Tab`: title from focused pane item, owns a `SplitTree`
   - Tab bar: click to switch, **middle click closes**, close button on hover, dirty dot, horizontal scroll when overflowing, cmd+t new tab, cmd+w close focused pane (closing the last pane closes the tab), ctrl+tab / cmd+shift+[ ] cycle
6. `editor` crate, minimal: `ropey` buffer, single cursor, typing, backspace/delete, enter, arrows, home/end, page up/down, vertical scroll with mouse wheel, line numbers gutter, monospaced rendering via gpui text shaping (only render visible lines), open from path, cmd+s save, dirty tracking
7. `app` crate: window with custom titlebar (transparent, traffic lights), tab bar, split area, empty sidebar placeholder, status bar (file path, cursor line:col). Actions: cmd+d split right, cmd+shift+d split down, cmd+o open file (native dialog), cmd+q quit. `neutronium [path]` opens the file or folder from the CLI arg
8. Look: 1px borders, rounded 6px on floating elements, subtle hover states, no visual clutter, 60fps scrolling

### Acceptance

- `cargo run -p app -- crates/editor/src/lib.rs` opens the window with the file in an editor
- tabs: new, switch, middle click close work; splits right/down, focus, resize, close work
- edit and save a file, dirty indicator appears and clears
- idle CPU ~0% (no busy redraw loop), `cargo clippy --workspace` clean, tests pass
- short `README.md` with build/run instructions
