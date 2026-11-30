# Neutronium

Fast, resource efficient IDE written in Rust, macOS only. See `plan.md` for the roadmap

## Install

Download `Neutronium-<version>-arm64.dmg` from the Releases page and drag Neutronium to Applications. The app is only ad hoc signed, so the first launch is blocked by Gatekeeper: right click the app and choose Open, or run `xattr -d com.apple.quarantine /Applications/Neutronium.app`

## Build and run

Needs the Rust stable toolchain (`rustup`) and the Xcode Command Line Tools. Shaders are compiled at runtime, so full Xcode is not required

```sh
cargo run -p app -- crates/editor/src/lib.rs
```

The argument can be a file or a folder. Config is read from `~/.config/neutronium/config.toml`, every key is optional and the Settings view (cmd+,) edits the same file without touching your comments:

```toml
theme = "catppuccin-mocha"       # see Themes
ui_font_family = "SF Pro Text"   # optional, defaults to the system font
sidebar_position = "left"        # or "right", cmd+alt+b overrides it and is remembered
font_family = "Menlo"            # defaults to the bundled JetBrains Mono
font_size = 13.0
soft_wrap = false
terminal_font_family = "Menlo"   # optional, defaults to font_family
terminal_font_size = 13.0        # optional, defaults to font_size
terminal_scrollback = 10000
terminal_shell = "/bin/zsh"      # optional, defaults to $SHELL
follow_active_file = true        # reveal the focused file in the sidebar
inlay_hints = true               # inline type and parameter hints from language servers
git_auto_fetch = true
restore_session = true           # see Sessions
vim_mode = false                 # see Vim mode
```

Window state (open windows with their folders and places, recent folders and workspace files, sidebar width, visibility and side, hide ignored, recent files and commands) lives in `~/Library/Application Support/neutronium/state.json`.

## Keys

| Key | Action |
| --- | --- |
| cmd+t | empty editor as a tile of the pane files go to |
| cmd+n | new window without a root (open a folder in it with cmd+shift+o) |
| cmd+shift+w | close the window (asks about unsaved files) |
| cmd+\` / cmd+shift+\` | next / previous window |
| cmd+alt+shift+o | open recent folders and workspace files |
| cmd+w | close the tile (the last tile of a pane closes the pane) |
| ctrl+tab, cmd+shift+] / [ | next / previous tile in strip order |
| cmd+1 to cmd+9 | select the tile by its atomic number in the strip |
| cmd+\\ / cmd+shift+\\ | split right / down with a new view of the active tab (a terminal gets a new terminal, a diff is duplicated) |
| cmd+alt+arrows | focus the pane on the left, right, above or below |
| cmd+o / cmd+s / cmd+q | open / save / quit |
| cmd+shift+o | open a folder or a `.neutronium-workspace` in this window |
| cmd+b | toggle the sidebar |
| cmd+alt+b | move the sidebar to the other side (also the button in its header) |
| cmd+p | fuzzy file finder |
| cmd+shift+f | find in files (prefilled with the selection) |
| cmd+shift+p | command palette |
| cmd+, | settings |
| cmd+k cmd+t | theme picker with live preview |
| ctrl+g | go to line in the focused editor |
| cmd+shift+e | focus the sidebar and reveal the active file |
| cmd+shift+g | open the Git panel and focus the commit message |
| cmd+shift+h | open the commit history |
| cmd+alt+h | history of the file in the focused editor |
| alt+u | in a diff, toggle side by side and inline |
| alt+down, alt+up | in a diff, next and previous hunk |
| shift+wheel, trackpad sideways | in a diff, scroll long lines (line numbers and hunk buttons stay put) |
| cmd+enter | in the commit message, commit |
| ctrl+\` / cmd+shift+t | terminal in a split of the active pane to the right / as a tab of the active pane |
| shift+arrows, alt+arrows | extend selection, word moves |
| cmd+a / cmd+l | select all / line |
| cmd+d | add next occurrence of the selection |
| alt+click, alt+shift+up/down | add cursor, cursor above/below (cmd+click adds a cursor too where no language server serves the file) |
| esc | collapse to one cursor |
| cmd+z / cmd+shift+z | undo / redo |
| cmd+c / x / v | clipboard (no selection copies the line) |
| cmd+/ | toggle line comment |
| alt+z | toggle soft wrap |
| cmd+f / cmd+alt+f | find / find and replace |
| enter / shift+enter, cmd+g | next / previous match |
| cmd+alt+c / w / r | case, whole word, regex in the find bar |
| cmd+alt+enter | replace all |

## Element tiles

The strip shows every open item as a 62x42 tile with its atomic number (position in the strip), a kind (`term`, `rust`, `toml`, `md`, `log`, `diff`, `git`, `test`...), a two letter symbol and its name. The kind gets a dot for unsaved edits, `run` for a terminal with a running command, and a colored dot for a task status or a file changed on disk. The accent follows the kind. The tile of the focused pane is filled with a mauve ring, tiles visible in other panes sit in a dashed group joined by bonds (the bonded group), the rest is in reserve, in open order. Symbols are unique among the tiles: first letter plus the first letter of the next word, then following consonants, letters and digits.

Click a bonded tile to focus its pane, a reserve tile to show it in its own pane, cmd+click a reserve tile to move it into the focused pane. The close button appears on hover, middle click closes. Right click offers close, close others, close to the right, split right, reveal in file tree, copy path, and stop or rerun for tasks. Files dropped from Finder on the strip open as reserve tiles. The `+` tile opens an empty editor. The right side counts `N bonded · M in reserve` and shows the path of the focused item.

## Panes and tabs

The window is one split tree of panes holding editors, terminals, diffs and history views mixed, and one strip of element tiles above them replaces per pane tab bars. Closing the last tab of a pane removes the pane, the only pane stays and shows key hints.

Files (explorer, `neu`, cmd+p, find in files, terminal links, diffs) open as a tab of the active pane, unless it shows a terminal: then the most recently focused pane without a terminal gets them, and with none a new pane opens to the right. A file that is already open is just activated. Ctrl+\` splits the active pane to the right and puts a new terminal there, so editor then terminal gives editor left and terminal right.

A single click on a file in the explorer opens it in a preview tab (italic title) that the next single click replaces. It becomes a normal tab when you edit it, double click it (tab or tree row) or drag it. Middle click opens a normal tab in a new split to the right. Double click on the empty part of the strip opens an empty editor.

Drag a tile within the reserve to reorder it, or drop it on a pane body: the center moves it there, the outer quarter of each edge splits that pane (a translucent overlay shows the result). Rows from the explorer and files from Finder follow the same zones, except that dropped on the center of a terminal they type the quoted path.

## File manager

Each window has a workspace of folders (see Windows and workspaces), shown in the sidebar. `neutronium <dir>` and `neu <dir>` open a window for the folder, or focus the one already showing it. With only a file argument the root is the enclosing git repository, else the file's folder, and with no arguments the windows of the last session come back.

Folders are read when expanded and kept in sync by a file watcher, open editors reload when their file changes on disk (an edited buffer gets a dot in its tab instead, a deleted file strikes the title through). Only `.git` is hidden, gitignored entries are dimmed and can be hidden with the eye button. Git status colors names (modified, added or untracked, deleted, conflicted) and folders get a dot.

Click toggles folders and previews files (see Panes and tabs), double click opens a file as a normal tab or focuses the tab already showing it, middle click opens it in a split to the right, right click has the context menu (new, rename, delete to the Trash, duplicate, copy path, reveal in Finder, open in terminal, open in split). Drag rows onto a folder to move them (alt copies), onto a pane to open them as a tab or split, onto the center of a terminal to type the quoted path. Files dragged from Finder copy into a folder or open in a pane.

| Key (sidebar focused) | Action |
| --- | --- |
| up / down | move the selection |
| left / right | collapse or go to the parent / expand or go to the first child |
| enter | open the file as a normal tab, toggle the folder |
| f2 / cmd+backspace | rename / move to the Trash |
| cmd+n | new file in the selected folder |
| typing | jump to the entry starting with the typed text |
| esc | back to the editor |

## Git

Reads (status, diffs, log) use libgit2, writes and network (stage, commit, checkout, branches, fetch, pull, push) run the `git` command so hooks, signing and credential helpers behave as in a terminal. Nothing ever prompts: `GIT_TERMINAL_PROMPT=0` is set and errors show up as text.

- Git panel: icon tab next to Files. Sections Merge Conflicts, Staged Changes and Changes with hover buttons to stage, unstage and discard (with confirm), plus stage all and unstage all. Click opens the diff, double click opens the file. The commit box has an Amend toggle and shows hook failures inline
- Diff tab: side by side or inline, syntax colors, word level highlights, unchanged runs folded (click to expand). Hunk buttons stage, unstage or discard a single hunk. It refreshes when the file or the index changes
- Gutter: bars for added and modified lines and a triangle for deleted ones, computed against the index. Click a marker for revert and stage of that hunk
- History tab: virtualized commit list with lane graph, branch, tag and HEAD pills, filter by message, author or hash, current or all branches. Selecting a commit shows its message, parents and changed files, clicking a file opens its diff. File history from the Files context menu or cmd+alt+h
- Status bar: current branch with ahead and behind counters opens the branch picker (checkout, create from current, rename, delete with a second confirm for unmerged branches). The sync button pulls, pushes or fetches. Auto fetch runs every 10 minutes while the window is active, disable it with `git_auto_fetch = false` in `config.toml`
- Merge conflicts: conflicted files open in the editor with ours and theirs highlighted and accept ours, theirs or both buttons on the opening marker. The check button in the panel marks the file resolved
- Theme slots: `diff_added_bg`, `diff_removed_bg`, `diff_added_word`, `diff_removed_word`, `conflict_ours_bg`, `conflict_theirs_bg`, `graph_lane_0` to `graph_lane_7`

## Search

All pickers share one floating panel: type to filter, up and down (or ctrl+n and ctrl+p) to move, enter to accept, esc or a click outside to close.

- File finder (cmd+p): fuzzy matches on the relative path, file name hits rank higher, recently opened files come first when the query is empty. `main.rs:42:7` opens at that line and column. Enter opens in a tab (or focuses the pane already showing the file), cmd+enter in a split to the right. The `ignored` chip includes gitignored files. The index is built in the background and follows the file watcher
- Find in files (cmd+shift+f, Search tab of the sidebar): case, whole word and regex toggles (cmd+alt+c, w, r), include and exclude globs separated by commas (`*.rs, src`), results stream in grouped by file and are capped at 10000 matches. Click or enter on a match opens it selected, left and right collapse a file, tab cycles the inputs. The chevron opens the replace row: matches show the old text struck and the new one next to it, regex capture groups work (`$1`, `${name}`), the buttons replace in one file or everywhere after a confirm. Open files are edited in their buffer (undo works, save to keep), the others are written to disk
- Command palette (cmd+shift+p): every registered action with its key binding, recent commands first, runs on the element that had the focus
- Go to line (ctrl+g in an editor): `line` or `line:col`, centers the cursor

## Hot reload

`config.toml`, `keymap.toml` and everything in `themes/` are watched: saving a file applies it right away (theme colors, fonts and sizes, soft wrap, sidebar side, inlay hints, key bindings, and language server `settings` through `workspace/didChangeConfiguration`). A file with a mistake keeps the previous state and a notice above the status bar names the line, it goes away once the file is fixed. Terminal scrollback and shell apply to new terminals, a changed server `command` applies on the next server start.

## Themes

Built in: `catppuccin-mocha` (the default), `catppuccin-macchiato`, `catppuccin-frappe`, `catppuccin-latte` (light, official palettes), `dark` and `light`. `cmd+k cmd+t` opens the theme picker: moving the selection previews the theme live, enter saves the choice as the `theme` key of `config.toml`, esc brings the old one back.

A custom theme is `~/.config/neutronium/themes/<name>.toml` with an optional `base` (any built in name) and any color of the theme by field name, `ansi_black` to `ansi_bright_white`, `git_modified`, `git_added`, `git_deleted`, `git_conflict`, `diag_*`, `popover_*` and a `[syntax]` table (`keyword`, `string`, `comment`, `function`, `type`, `number`, `constant`, `variable`, `parameter`, `property`, `operator`, `punctuation`, `attribute`, `tag`, plus `italic_comments = true`). Colors are `#rrggbb` or `#rrggbbaa`.

```toml
base = "catppuccin-mocha"
bg = "#11111b"
[syntax]
keyword = "#f5c2e7"
italic_comments = false
```

## Key bindings

The command palette (cmd+shift+p) lists every action with the binding that is active. "Open Keymap File" creates `~/.config/neutronium/keymap.toml` with a commented example. Entries are merged over the defaults:

```toml
[[bindings]]
key = "cmd-shift-d"
action = "editor::ToggleSoftWrap"   # names are the ones the palette shows without spaces
context = "Editor"                  # optional

[[bindings]]
key = "cmd-b"
action = ""                         # removes the default bindings of this key
```

A binding replaces the default one with the same keys and context, an empty `action` removes it (any context when none is given). Bad entries (unknown action, bad key or context) are skipped and reported with their line, the rest still applies.

## Settings

`cmd+,` (or "Open Settings") opens a Settings tab with Appearance (theme, interface, editor and terminal fonts, sizes), Editor (soft wrap, inlay hints, follow active file, vim mode, format on save per language), Terminal (scrollback, shell), Git (auto fetch), Layout (sidebar side) and General (restore session). Controls write `config.toml` in place with comments kept and apply immediately. "Open config.toml" is there for everything else.

## Sessions

For every workspace (a folder, a set of folders or a workspace file, see Windows and workspaces) the window layout is saved to `~/Library/Application Support/neutronium/sessions/<hash of the folder>.json` a second after changes and on quit: split tree with ratios, tabs of each pane (editor with cursor and scroll position, preview tab, terminal with its folder, diff and history views), the active pane and tab and the sidebar state. Opening the folder again restores it, terminals start a fresh shell, files that are gone are skipped, untitled buffers are not restored and the quit prompt still protects unsaved ones. `restore_session = false` turns it off.

## Windows and workspaces

Every window holds a workspace of zero or more folders. Each folder is a top level node of the file tree (with its branch and git status), and with several folders every feature covers all of them: cmd+p and find in files (a chip per folder narrows the search), the git panel (a header per repository, the commit box and toolbar act on the active one, picked by the focused file or by clicking its header), tasks and tests (labelled with the folder name), terminals (they start in the folder of the focused file) and language servers (a server that announces `workspaceFolders` takes the folders as one process, others get one server per folder).

Folders are added with "Add Folder to Workspace" (palette, File menu, the plus button of the tree, or by dropping a folder from Finder and choosing "Add to Workspace") and removed from the context menu of their row or with "Remove Folder from Workspace". Rows can be dragged to reorder. The root menu also toggles ignored files for that folder alone.

`File > Save Workspace As...` writes a `name.neutronium-workspace`, from then on the window follows the file when folders change:

```toml
folders = [{ path = "app" }, { path = "/work/shared/lib" }]

[settings]            # optional, applied over config.toml while this window is active
font_size = 15.0
```

Relative paths are taken against the folder of the file. Open it with cmd+shift+o, `neutronium x.neutronium-workspace`, `neu x.neutronium-workspace` or a double click in Finder. The session of such a window is keyed by the file, other windows by their set of folders (one folder keeps the key of earlier versions).

The Window menu lists the open windows by title (the workspace name, the folder, or `app + 2`). On quit the open windows (folders or workspace file, position, fullscreen) are saved in `state.json` and come back at the next launch without arguments, each with its session. Windows without folders are not restored, and opening with arguments restores nothing else. `neu <dir>` focuses the window showing that folder or opens a new one, `neu --add [dir]` adds folders (the current one by default) to the window of the terminal it runs in.

## Packaging

`scripts/make-app.sh` builds the release binaries and assembles `dist/Neutronium.app` (`neutronium`, `neu` and `nv` in `Contents/MacOS`, icon from `packaging/icon.svg`, `packaging/Info.plist` with text, folder and workspace document types for "Open With"), signs it ad hoc and makes `dist/Neutronium.dmg` with the app and an Applications link. Move the app to `/Applications`, then `neu --install` inside the bundle links its `neu` and `nv` into `/usr/local/bin` (or `~/.local/bin`). The release profile uses thin LTO and `panic = "abort"`.

## Language servers

Servers are found on `PATH` (and in `~/.cargo/bin`, `~/go/bin`, `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin`), nothing is downloaded. One server runs per language and workspace root (a server that announces `workspaceFolders` is shared by the roots of a window), started when the first file of that language opens. Without a server the editor works as before and a dismissable notice names what was missing, once per language per session.

| Language | Command tried |
| --- | --- |
| rust | `rust-analyzer` |
| python | `pyright-langserver --stdio`, else `pylsp` |
| typescript (and javascript) | `typescript-language-server --stdio` |
| go | `gopls` |
| bash | `bash-language-server start` |
| toml | `taplo lsp stdio` |
| json | `vscode-json-language-server --stdio` |
| markdown | `marksman server` |

Override or switch off per language in `config.toml`:

```toml
inlay_hints = true

[lsp.rust]
command = ["rust-analyzer"]
format_on_save = true            # default: true for rust and go, false otherwise
enabled = true
[lsp.rust.settings.check]        # answers workspace/configuration, also sent as didChangeConfiguration
command = "clippy"
[lsp.rust.initialization_options]
```

A crashed server restarts up to 3 times with growing delays, the status bar shows it. Servers get a graceful shutdown when the app quits.

| Key | Action |
| --- | --- |
| typing, ctrl+space | completion, enter or tab accepts (snippet stops: tab and shift+tab), esc closes |
| hover 600ms, cmd+k cmd+i | hover with diagnostics, markdown docs and highlighted code |
| f12 / cmd+click | go to definition (opens in the pane following the rule above) |
| cmd+f12 / alt+f12 / shift+f12 | implementation / type definition / references (picker) |
| ctrl+- / ctrl+shift+- | back / forward through the places you jumped from |
| f2 | rename the symbol, edits open buffers (one undo step each) and other files on disk |
| cmd+. | code actions picker (the gutter bulb shows when some exist) |
| cmd+shift+i | format the document, or the selection |
| ctrl+alt+h | toggle inlay hints |
| f8 / shift+f8 | next / previous problem in the file |
| cmd+shift+. | symbols of the file |
| cmd+alt+o | symbols of the workspace |

Signature help opens on `(` and `,` above the cursor with the active parameter highlighted, up and down switch overloads. Problems get wavy underlines, a gutter mark and tint tabs and the file tree (red errors, yellow warnings); the status bar counts them (click for the list) and shows server progress with a spinner. Saving formats first when `format_on_save` applies, giving up after 2 seconds.

Theme slots: `diag_error`, `diag_warning`, `diag_info`, `diag_hint`, `inlay_hint_fg`, `inlay_hint_bg`, `popover_bg`, `popover_border`

## Terminal

Each terminal runs your login shell (`$SHELL`, zsh and bash get a small integration that reports the working directory, scripts are written to `~/Library/Application Support/neutronium/shell/` and source your own rc files first). New terminals start in the directory of the focused terminal or file, else the opened folder, else `$HOME`. A tab closes when its shell exits, and asks first if a program is still running in it.

| Key | Action |
| --- | --- |
| cmd+c / cmd+v | copy selection / paste (bracketed when the program asks) |
| cmd+a / cmd+k | select all / clear scrollback |
| cmd+f, enter / shift+enter | search scrollback, next / previous (cmd+alt+c and cmd+alt+r toggle case and regex) |
| shift+pageup / pagedown / home / end | scroll history |
| cmd+click | open the URL or file under the pointer (`path:line:col` works, files follow the pane rule above) |

Command blocks: with the shell integration (zsh and bash, scripts emit OSC 133 prompt marks and keep your hooks and `PROMPT_COMMAND`, your prompt is replaced by a bare `❯` since the meta line shows folder and branch) every command becomes a block on a vertical track: a node (green for exit 0, red otherwise, a pulsing mauve one while running), a meta line with the folder, the git branch, the duration and the exit status, the command and its output. The shell prompt itself is hidden and the live input is drawn inline right after the last block, like a block of its own: a small hollow dot on the track, a `❯` and a blinking block caret in the focus color while the terminal is focused (a dim `❯` otherwise), no box. With powerlevel10k the instant prompt output is cleared once at startup and the marks are re-asserted when the theme redraws its prompt. Completion, history and line editing are still done by the shell. Zsh also gets a small history autosuggestion (accepted with right arrow or end) unless the zsh-autosuggestions plugin is loaded. Full screen programs (vim, htop, less), terminals with mouse reporting, shells without the integration (fish...) and task terminals show the plain grid full pane as before. Selection, copy, links, find and scrolling work in block view, new output sticks to the bottom unless you scrolled up. When the input starts with `nv ` or `neu `, ctrl+enter just runs it and ctrl+t appends ` -t` first. A terminal tile shows `run` and the name of the running command (`cargo watch` is `watch`) while a block runs.

Mouse: wheel scrolls history, drag selects, double and triple click select word and line, shift+click extends. Programs that ask for the mouse (vim, htop, tmux) get it, hold shift to select instead. Alt acts as meta. While a terminal is focused, cmd+k is clear, so use cmd+alt+arrows to move between panes.

## Tasks and tests

Tasks come from the manifests of the opened folder and are found again when one changes: cargo (build, run, test, clippy and check for the root and for every workspace member, plus every bin and example), `package.json` scripts (npm, pnpm, yarn or bun by lockfile), Makefile targets, justfile recipes (`just --summary` when installed), Python (`pytest`, `python3 -m pkg` for packages with a `__main__.py`) and Go (build, test, run). Your own live in `.neutronium/tasks.toml` and replace detected ones with the same label:

```toml
[[task]]
label = "serve"
command = "cargo run --release"
args = ["--", "${file}"]
cwd = ""                           # relative to the folder
env = { RUST_LOG = "debug" }
problem_matcher = "rustc"          # rustc, go, tsc, eslint, python, pytest, gcc or none
```

Variables work in the command, arguments, cwd and env: `${file}`, `${fileDirname}`, `${relativeFile}`, `${root}`, `${line}`, `${selectedText}` and `${env:NAME}`. They refer to the file in front, also while a terminal has the focus.

| Key | Action |
| --- | --- |
| cmd+shift+r | task picker (recent first, the source is the badge) |
| cmd+alt+r | run the last task again |
| cmd+alt+t | run the test at the cursor (else the module, class or describe block around it) |
| cmd+alt+shift+t | run the last test run again |

The palette also has Stop Task, Run Tests In File, Run All Tests and Show Tests. A task runs through your login shell in a terminal that opens as a new pane right of the editors, the next run of the same task reuses and clears that tab. The tab shows the label and a dot for running, success or failure (right click it to stop or rerun). Locations of the task's matcher are underlined, cmd+click opens them, and they join the problems list (source "task", replaced on every run, so f8 steps through them).

Tests are found with tree-sitter in Rust (`#[test]`, `#[tokio::test]`, `mod tests`), Python (`test_*`, `Test*` classes, unittest cases), Go (`TestXxx(t *testing.T)`) and JS and TS (`test`, `it`, `describe`). A play sign in the gutter runs one (right click for run and debug, debug comes with phase 12) and turns into a check or a cross with its last result. Commands: `cargo test -p pkg --lib path::to::test -- --exact`, `pytest file::Class::test -rA`, `go test -v ./pkg -run '^TestXxx$'`, `npx vitest run file -t name` or `npx jest file -t name` (vitest when it is in `package.json`). Results are read from the output (cargo, pytest, go) or a json report in a temp file (vitest, jest). The Tests tab of the sidebar lists them by file with status, duration and the first lines of a failure, click opens the test, the buttons run a file, a test or everything, and the filter keeps failures. All test runs share one terminal tab.

Theme slots: `task_running`, `task_success`, `task_failed`

## neu

`neu` talks to the running Neutronium through a Unix socket (`~/Library/Application Support/neutronium/neu.sock`). Integrated terminals have it (and `nv`) on `PATH` and know their instance through `NEUTRONIUM_SOCKET` and `NEUTRONIUM_TERMINAL_ID`.

```sh
neu src/main.rs:42:7      # tab of the editor pane, at line 42 column 7
neu -s a.rs b.rs          # split to the right of this terminal, further files split downward
neu -w COMMIT_EDITMSG     # wait until the editor is closed
export EDITOR="neu -w"    # git commit and friends
neu --install             # symlink to /usr/local/bin, or ~/.local/bin if not writable
neu ~/projects/app        # focus the window of that folder, or open one
neu --add ../lib          # add a folder to this window's workspace
```

`-t` is kept as an alias of the default. Outside Neutronium `neu` opens files in the running instance, or starts `neutronium` when none answers. A path that does not exist opens an empty buffer that is created on save. Running `neutronium <paths>` while an instance is open forwards the paths to it.

## nv and tethers

`nv` is the same binary as `neu` under another name (argv[0] decides, a link or a copy works). It sits next to `neu` on the terminal `PATH`, in the app bundle, and `neu --install` links both. Run from a terminal, `nv src/osc.rs:89` opens the file in a split next to it (bonded), `nv -t file` opens it as a tab of the editor pane instead, `-w` waits.

When the shell integration is active the editor is tethered to the command block that ran `nv`: the block gets a hollow node, `instant` and `editor` on its meta line and a card under the command with the tile badge, `file:line`, `bonded as tile N, tethered to this block` (or `opened as tile N`) and a `focus` button that shows the editor. The editor header shows a dashed chip `tethered · zsh block N`, a click focuses the terminal and scrolls to the block. Closing the editor turns the card text into `closed`. Tethers are not saved in the session. The block is the command the terminal is running when the request arrives, so nothing has to be exported by the shell.

## Test diagnostics

The output of `cargo test` (a terminal block whose command contains `test` or `nextest`, or a run from the tests panel) is read for failures: the test name, the `panicked at path:line:col` place, the message and the `left` and `right` values. Each failure becomes an error diagnostic with the source `test` in the editors of that file, also in files opened later: the line gets the red background and a card under it with `test failed`, the test name and the message, `left` and `right` values in green. They count in the problems bar and the status bar. A failure goes away when the same test passes in a later run or when its line is edited. The card is part of the editor layout (rows between lines), so scrolling, clicks, cursor movement and soft wrap treat it as part of the line above.

## Vim mode

Off by default. `vim_mode = true` in `config.toml`, the Vim mode switch in Settings or "Toggle Vim Mode" in the command palette turns it on for every editor at once (terminals and small inputs are never affected). "Vim Cheat Sheet" in the palette opens the list below as a tab

The engine lives in the `vim` crate and does not know about the ui: a state machine with a key parser (counts, registers, operators, motions, text objects), an ex command parser and the mapping resolver, driven through a small `Host` trait that the editor implements. Cmd shortcuts, arrows in insert mode and every ctrl key vim does not use keep going to the editor and the app, and typing in insert mode still goes through the input method

- Modes: normal, insert, replace (`R`), visual (`v`), visual line (`V`), visual block (`ctrl-v`), operator pending and the command line. The caret is a block in normal and visual, a beam in insert and an underline in replace and operator pending. The status bar shows the mode, pending keys and `recording @q`. A selection made with the mouse or cmd+d enters visual mode
- Motions: `h j k l`, `w W b B e E ge gE`, `0 ^ $ g_ |`, `gg G {n}G`, `f F t T ; ,`, `% { } ( )`, `H M L`, `* # n N`, `/` and `?` (matches are highlighted, `:noh` clears them), marks `m{a-z}` `` ` `` `'`, `ctrl-o` and `ctrl-i` (at the end of the local jump list they use the language server navigation stack), `gd gD K`, `gj gk` for soft wrapped rows, scrolling with `ctrl-d u f b e y` and `zz zt zb`
- Operators: `d c y > < = gu gU g~` with motions, counts and text objects, `dd cc yy >> <<`, `D C Y`, `x X s S r`, `p P gp gP`, `J gJ`, `~`, `ctrl-a` and `ctrl-x` on numbers, `u` and `ctrl-r`, `.` which repeats the last change including the text typed. One insert session, a `:g` or a `:normal` run is one undo step. `=` formats the range with the language server when one serves the file
- Text objects: `iw aw iW aW`, `is as`, `ip ap`, quotes `i" a" i' a' i` a``, brackets `i( a( ib`, `i[ a[`, `i{ a{ iB`, `i< a<`, tags `it at` and arguments `ia aa` (found in the text, tree-sitter is not used)
- Registers: unnamed, `"a-z` (uppercase appends), `"0` yank, `"1-9` delete history, `"-` small delete, `"+` and `"*` system clipboard, `"_` black hole, `".` `":` `"/`. `vim_use_system_clipboard = true` makes the unnamed register the clipboard
- Macros: `q{reg}`, `@{reg}`, `@@`, counts. Macros are stored as text in the register, so `"ap` shows them
- Visual: all motions extend, `o` and `O` swap ends, operators apply, `I` and `A` insert or append on every line of a block (short lines are skipped or padded), `gv` reselects
- Ex commands: `:w :q :wq :x :q! :wa :qa :e {file} :sp :vs :bn :bp :noh :{line}`, ranges (`%`, `.`, `$`, `'<,'>`, `n,m`, `+n`, marks, `/pat/`), `:s/pat/rep/flags` (`g i I c n`, `&`, `\1`, `\u \U \e`), `:g/pat/cmd` and `:v`, `:norm {keys}`, `:sort` with `u n i`, `:d :y :m :t :> :< :j`, `:set ic scs hls wrap`. The command line is drawn at the bottom of the editor, it has history on up and down, `ctrl-r {reg}`, `ctrl-w`, `ctrl-u` and tab completion of commands and paths. Patterns use vim syntax (`\(  \)`, `\<`, `\v`, `\c`)
- Surround (vim-surround): `ys{motion}{char}`, `yss`, `cs{old}{new}`, `ds{char}`, visual `S{char}`, with the spacing convention (`(` adds spaces, `)` does not), quotes and `t` for tags (type the tag, `>` or enter)
- Jump labels: `gs{c}{c}` shows a label over every matching pair of chars in the visible lines, type the label to jump. It works after an operator too (`dgsab{label}`). The plain `s` stays vim's substitute
- Several cursors: motions and operators run per cursor, insert mode types at all of them, escape in normal mode collapses to the primary one
- Completion: insert mode only, escape closes the popup first. Cmd+click, find bar, hover and the language server features work in every mode

User mappings go in the `[vim]` table of `config.toml`, hot reloaded. `nmap`, `imap`, `vmap` and `omap` expand recursively, the `noremap` variants (`nnoremap`, `inoremap`, `vnoremap`, `onoremap`) do not. Keys use the vim notation (`<esc> <cr> <bs> <tab> <space> <c-x> <leader>`), a right hand side of `<action>workspace::SplitRight` runs a palette action:

```toml
vim_mode = true
vim_use_system_clipboard = false
vim_timeout_ms = 300             # how long an ambiguous prefix waits for the next key

[vim]
leader = " "
imap = { "jk" = "<esc>" }
nmap = { "<leader>w" = ":w<cr>" }
nnoremap = { "<leader>s" = "<action>workspace::SplitRight" }
```

Theme slots: `vim_label_bg`, `vim_label_fg`

## Credits

The default theme uses the [Catppuccin](https://github.com/catppuccin/catppuccin) Mocha palette (MIT)

The bundled `Symbols Nerd Font Mono` from [Nerd Fonts](https://github.com/ryanoasis/nerd-fonts) (MIT, license in `crates/theme/assets/fonts`) is a fallback for every text, so icons and powerline glyphs render with any font. JetBrains Mono and Space Grotesk (OFL, licenses in the same folder) are bundled too

## Checks

```sh
cargo clippy --workspace --all-targets
cargo test --workspace
```

## Releasing

Bump `version` in `Cargo.toml`, commit, then `git tag vX.Y.Z && git push origin vX.Y.Z`. The release workflow builds the DMG and publishes it

## License

GPL-3.0-or-later, see `LICENSE`
