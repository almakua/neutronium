# Prompt for Claude Code

Copy everything below the line into Claude Code, from the root of the Neutronium repo, with this folder available (e.g. copied to `docs/design/` in the repo).

---

I'm building **Neutronium**, a terminal-centric IDE in Rust (terminal first, editor tabs opened from the terminal). I have a finished visual design and I want the UI to match it exactly.

Design package: `docs/design/neutronium-design/` (adjust the path if you find it elsewhere). Read in this order:

1. `NEUTRONIUM_UI_SPEC.md` — authoritative: colours (Catppuccin Mocha), fonts, every metric in px, component rules, behaviour, Rust theme constants and a final checklist.
2. `screenshots/neutronium-full.png` — look at it. This is how the screen must look at 1440×900. Also look at the three `detail-*.png` crops.
3. `reference/neutronium-reference.html` — open it for exact values of any element (it is only a visual reference, do NOT ship HTML/CSS).
4. `assets/logo/neutronium-logo.svg` — use this exact logo (title bar and app icon).

What to do:

1. First inspect the repo and tell me which UI/rendering stack it uses and how windows, text and panes are currently drawn. If it is ambiguous, ask me before writing code.
2. Add a `theme` module with the colour tokens and metrics from section 6 of the spec (do not invent new colours; use the tokens and the alpha steps listed).
3. Implement the screen top-down in this order, committing after each step so I can review: title bar and logo → tab strip with element tiles, bonded group and bond connector → terminal pane with command blocks, the particle-track spine, node states, tether card and the pink active prompt → editor pane with gutter, diff marks, syntax colours, diagnostic row and problems bar → status bar.
4. Wire the behaviour in section 5 of the spec as far as the existing code allows (tiles as tabs, `nv path:line` opening a bonded editor tile tethered to the originating block, focus ring and status-bar mode switching). Where something does not exist yet, leave a clearly marked stub rather than faking it.
5. When done, render the real app at 1440×900, compare it side by side with `screenshots/neutronium-full.png`, and fix every visible difference. Walk through the acceptance checklist at the end of the spec and report which items pass.

Hard constraints:
- Terminal pane is pure `#11111b`; editor pane is `#181825`; no coloured border or glow on pane cards.
- The only pink element is the active prompt (outline, glow, `❯`, caret).
- Fonts: JetBrains Mono everywhere; Space Grotesk 700 only for the wordmark and the two-letter tile symbols. Bundle the fonts with the app.
- No emoji, no extra gradients, no colours outside the spec.
- If the spec and the screenshot disagree, tell me instead of choosing silently.
