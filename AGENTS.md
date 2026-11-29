# Neutronium

Fast, resource efficient IDE in Rust for macOS, built on gpui 0.2.2 (crates.io, feature `runtime_shaders` because only Command Line Tools are installed)

## Start here

- Read `plan.md` first: roadmap, decisions, architecture, a status line per finished phase and the detailed plan of every phase. The phase marked `(current)` is the one in progress; if none is marked, the next roadmap item still needs planning
- `README.md` documents user facing features and key bindings

## Workflow

- Planning: ask the user the needed questions briefly, then write the phase plan in `plan.md` (touch no other file while planning)
- Execution: a subagent (sonnet) executes the phase from `plan.md`, without committing or editing `plan.md`
- Review: check the work against the plan, run the checks below, fix or report deviations, add a status line to `plan.md`, remove `(current)`
- Commit after each reviewed step: English, conventional subject only (`feat:`, `fix:`, `docs:`, `chore:`...), no body; list the commits in the recap to the user

## Commands

```
source ~/.cargo/env
cargo build --workspace
cargo clippy --workspace --all-targets   # must be warning free (future-incompat notes from deps are fine)
cargo test --workspace
cargo build --release                     # binaries in target/release: neutronium, neu
./scripts/make-app.sh                     # dist/Neutronium.app and dist/Neutronium.dmg
```

## Layout

Cargo workspace under `crates/`: `app` (binary, windows, root view, settings, session), `workspace` (panes, tabs, split tree), `editor` (buffer, editing, highlighting, LSP integration in `intel/`, vim glue), `terminal`, `files`, `git` and `git_ui`, `search` and `search_ui`, `lsp`, `tasks`, `vim`, `roots`, `theme`, `ipc`, `cli` (binary `neu`). Pure logic lives in gpui free crates or modules with unit tests; views map input to that logic

## Conventions

- Read gpui sources in `~/.cargo/registry/src/*/gpui-0.2.2` instead of guessing APIs
- Code comments: English, lowercase, 1 line (2 max), no dashes as punctuation or decoration, no trailing period
- Docs: English, concise, same punctuation rules

## Safety while testing

- The user often has a Neutronium instance running: never kill it, never touch the real `~/.config/neutronium` or `~/Library/Application Support/neutronium`
- Launch test instances with a fake HOME in the session scratchpad and a short socket path via `NEUTRONIUM_SOCKET` (e.g. `/tmp/neuN.sock`, removed afterwards); scratchpad paths exceed the Unix socket length limit, so keep `TMPDIR` default for unit tests
- Git write operations and file rewriting (replace, rename, format) only on fixture repos in the scratchpad, never on this repo or other user repos; never push to real remotes
- Do not install the app into `/Applications` or run `neu --install`
