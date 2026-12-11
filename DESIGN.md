# Orion Design System

Extracted from the shipped client (`crates/orion-ui/src/theme.rs`, `src/components/*`), not invented. The machine
copy of every token is the `:root` block in `crates/orion-ui/src/theme.rs`; every table below mirrors it value for
value. When a component needs a value that is not here, add it to both first.

## 1. Atmosphere & Identity

The base world is Orca Neutral: a chat surface first, an operations console second. The tokens
live in `crates/orion-ui/src/theme.rs` (the generated table in §2 mirrors them and drift tests
fail when the two disagree): near-black neutral ground `#0a0a0b` in dark with flat gray panels,
the derived neutral paper in light, and porcelain text `#ececec` in dark. There is no chrome
accent hue. Primary actions are near-white on near-black (inverted in light), and focus rings,
selection fills and the terminal cursor are neutral grays. Agent states carry the only saturated
colors — Working is a neutral-white pulse, Needs input a single amber, Done green, Error ruby,
Idle faint gray, never green — and the state word always stays in visible text or an accessible
name, never color alone. The user's chat turns stay neutral raised cards, so a long thread never
turns into a wall of color. Dark is the default, light follows the same hierarchy, and
comfortable or compact density changes scale without changing information architecture.

The sidebar is one grid: a leading cell that says who or what a row is (the coding agent's brand
mark, else the place's own glyph), a title, and a trailing cell that says how it is. Projects and
their threads come first, then workspaces and their panes; sections are parted by space and a dim
head. Hover and selection share one neutral fill; the chosen row takes it flat, with no colored
rail. Brand marks are the only other color there. At narrow widths the sidebar collapses to a
rail: a row keeps its leading mark and its state as one dot, and its title, tokens and row
actions wait for the full sidebar. One full-width titlebar sits across the top of the window
(P2: the sidebar carries no titlebar of its own — Search sits directly under the app header);
the sidebar's own bottom-left keeps the gear and help controls. The right column is the agent's
own panel — transcript by default, one cycle-click to Review or Source Control (P4) — headed by
the focused agent's name and model, and the window's bottom edge is one full-width status bar:
working/host counts and panes on the left with honest unavailable fallbacks, branch count and
usage on the right, version at the very end. It is the only place counts live; no column repeats
them.

Messages say only what the person needs now, not everything the app knows:
- Something to do: one sentence and the control that does it ("Couldn't attach [Try again]").
- Only waiting: one muted phrase, in one place ("Connecting…"); never the same state twice on screen.
- Causes, internals and conditions stay folded away (a Details toggle) or appear only when they
  apply. A known cause is the sentence ("PC disk is full"); a generic fallback never pushes it aside.
- One situation, one message, one place.
- The resting screen is calm: a destructive control looks neutral until it asks to confirm;
  danger color is for the moment of risk.

## 2. Colors

### Palette

All colors are authored in `crates/orion-ui/src/theme.rs` as three token groups kept in lockstep
over one neutral ramp: the legacy tokens (`surface_base`…, `accent`, `status_*`), the
Herd-reference additions (`surface_canvas`…, `diff_*`, badges, chips), and the `restyle_*` tokens
the shell actually paints with. A value changes in all three groups or seams mismatch. Dark is
the Orca Neutral ramp — ground `#0a0a0b`, panel `#131315`, elevated `#1c1c1f`, hover `#212124`,
selected `#2a2a2e`, input `#101012`, borders `#26262a` / subtle `#1e1e21` / strong `#3a3a3e`,
text `#ececec` / muted `#a1a1aa` / faint `#71717a`. Light is its derived neutral counterpart
(paper `#fafafa`, ink `#18181b`, the same faint gray). There is no saturated chrome accent:
primary/send is a near-white fill with a near-black label (inverted in light), the focus ring is
`#d4d4d8`, selection is a neutral fill, and the terminal cursor is `#e4e4e7`. Agent status is
the only saturated color left — Working neutral-white, Needs input a single amber `#e5b84b`,
Done green `#3fb950`, Error ruby `#f85149`, Idle faint `#71717a` — always with its word in text
or accessible name, never color alone.

The table between the markers is mirrored value-for-value: the drift tests in theme.rs
(`cargo test -p orion-ui --lib theme`) parse it and fail when code and table disagree. Change a
value in theme.rs and in the table together, never one alone.

<!-- BEGIN GENERATED THEMES -->
| Role | Token | Dark | Light |
|------|-------|------|-------|
| Surface/base | `--bg` | `#0a0a0b` | `#fafafa` |
| Surface/panel | `--bg-panel` | `#131315` | `#ffffff` |
| Surface/elevated | `--bg-elevated` | `#1c1c1f` | `#f4f4f5` |
| Surface/hover | `--bg-hover` | `#212124` | `#ececee` |
| Surface/input | `--bg-input` | `#101012` | `#ffffff` |
| Border | `--border` | `#26262a` | `#e4e4e7` |
| Border/strong | `--border-strong` | `#3a3a3e` | `#d4d4d8` |
| Chat bubble edge | `--bubble-border` | `var(--border)` | `var(--border)` |
| Text/primary | `--text` | `#ececec` | `#18181b` |
| Text/dim | `--text-dim` | `#a1a1aa` | `#52525b` |
| Text/strong | `--text-strong` | `#ffffff` | `#09090b` |
| Accent | `--accent` | `#d4d4d8` | `#18181b` |
| Accent/tint | `--accent-tint` | `rgba(212, 212, 216, 0.12)` | `rgba(24, 24, 27, 0.1)` |
| Primary | `--primary` | `#f4f4f5` | `#18181b` |
| Primary/hover | `--primary-hover` | `#e4e4e7` | `#27272a` |
| Primary/text | `--primary-text` | `#0a0a0b` | `#fafafa` |
| Primary/tint | `--primary-tint` | `rgba(244, 244, 245, 0.16)` | `rgba(24, 24, 27, 0.14)` |
| Status/idle | `--status-idle` | `#71717a` | `#71717a` |
| Status/working | `--status-working` | `#ececec` | `#18181b` |
| Status/blocked | `--status-blocked` | `#e5b84b` | `#9a6a00` |
| Status/done | `--status-done` | `#3fb950` | `#1a7f37` |
| Working/tint | `--status-working-tint` | `rgba(236, 236, 236, 0.14)` | `rgba(24, 24, 27, 0.12)` |
| Blocked/tint | `--status-blocked-tint` | `rgba(229, 184, 75, 0.14)` | `rgba(154, 106, 0, 0.12)` |
| Done/tint | `--status-done-tint` | `rgba(63, 185, 80, 0.14)` | `rgba(26, 127, 55, 0.12)` |
| Indicator/working | `--indicator-working` | `#ececec` | `#18181b` |
| Indicator/blocked | `--indicator-blocked` | `#f85149` | `#cf222e` |
| Indicator/done | `--indicator-done` | `#3fb950` | `#1a7f37` |
| Indicator/idle | `--indicator-idle` | `#71717a` | `#71717a` |
| Indicator/unknown | `--indicator-unknown` | `#71717a` | `#71717a` |
| Danger/tint | `--danger-tint` | `rgba(248, 81, 73, 0.12)` | `rgba(207, 34, 46, 0.1)` |
| Danger/text | `--danger-text` | `#f3a3a3` | `#8f1d1d` |
| Notice | `--notice` | `#e5b84b` | `#9a6a00` |
| Overlay/scrim | `--scrim` | `rgba(0, 0, 0, 0.7)` | `rgba(0, 0, 0, 0.32)` |
| Drawer shadow | `--shadow-drawer` | `0 0 40px rgba(0, 0, 0, 0.7)` | `0 0 40px rgba(40, 48, 60, 0.22)` |
| Popover shadow | `--shadow-pop` | `0 16px 48px rgba(0, 0, 0, 0.6), 0 0 0 1px var(--border)` | `0 16px 48px rgba(40, 48, 60, 0.16), 0 0 0 1px var(--border)` |
| Card shadow | `--shadow-card` | `0 4px 16px rgba(0, 0, 0, 0.45)` | `0 4px 16px rgba(40, 48, 60, 0.07)` |
| Document surface | `--pdf-page` | `#ffffff` | `#ffffff` |
| Terminal/background | `--term-bg` | `#0a0a0b` | `#fafafa` |
| Terminal/foreground | `--term-fg` | `#ececec` | `#18181b` |
| Terminal/cursor | `--term-cursor` | `#e4e4e7` | `#18181b` |
| Terminal/selection | `--term-selection` | `#2a2a2e` | `#e4e4e7` |
| Syntax/keyword | `--syntax-keyword` | `#bb9af7` | `#a33a17` |
| Syntax/string | `--syntax-string` | `#9ece6a` | `#4b6b18` |
| Syntax/number | `--syntax-number` | `#ff9e64` | `#8a3f7a` |
| Syntax/type | `--syntax-type` | `#7dcfff` | `#155a72` |
| Syntax/variable | `--syntax-variable` | `#c0caf5` | `#7a5418` |
| Syntax/meta | `--syntax-meta` | `#b49dd6` | `#5d4791` |
| Alert/background | `--droplet-bg` | `#000` | `#000` |
| Alert/text | `--droplet-text` | `#f5f5f7` | `#f5f5f7` |
| Alert/dim text | `--droplet-text-dim` | `rgba(245, 245, 247, 0.62)` | `rgba(245, 245, 247, 0.62)` |
| Alert/blocked | `--droplet-blocked` | `#ff8a80` | `#ff8a80` |
| Alert/done | `--droplet-done` | `#9fd47a` | `#9fd47a` |
| Alert/mark background | `--droplet-mark-bg` | `rgba(255, 255, 255, 0.1)` | `rgba(255, 255, 255, 0.1)` |
| Alert/ring | `--droplet-ring` | `rgba(255, 255, 255, 0.1)` | `rgba(255, 255, 255, 0.1)` |
| Alert/shadow | `--droplet-shadow` | `rgba(0, 0, 0, 0.35)` | `rgba(0, 0, 0, 0.35)` |
| Surface/canvas | `--surface-canvas` | `#0a0a0b` | `#fafafa` |
| Surface/subtle | `--surface-subtle` | `#131315` | `#ffffff` |
| Surface/raised | `--surface-raised` | `#161618` | `#f4f4f5` |
| Surface/raised 2 | `--surface-raised-2` | `#1c1c1f` | `#ececee` |
| Surface/raised 3 | `--surface-raised-3` | `#26262a` | `#e4e4e7` |
| Border/soft | `--border-soft` | `#1e1e21` | `#e4e4e7` |
| Text/muted | `--text-muted` | `#a1a1aa` | `#52525b` |
| Text/faint | `--text-faint` | `#71717a` | `#71717a` |
| Accent/emphasis | `--accent-emphasis` | `#e4e4e7` | `#09090b` |
| Info/blue | `--info-blue` | `#ececec` | `#18181b` |
| Diff/add | `--diff-add` | `#3fb950` | `#1a7f37` |
| Diff/del | `--diff-del` | `#f85149` | `#cf222e` |
| Warning/amber | `--warning-amber` | `#e5b84b` | `#9a6a00` |
| Review/purple | `--review-purple` | `#a1a1aa` | `#52525b` |
| Diff/add fill | `--diff-add-fill` | `rgba(63, 185, 80, 0.1)` | `rgba(26, 127, 55, 0.1)` |
| Diff/del fill | `--diff-del-fill` | `rgba(248, 81, 73, 0.1)` | `rgba(207, 34, 46, 0.1)` |
| Diff/gutter | `--diff-gutter` | `#131315` | `#ffffff` |
| Diff/hunk background | `--diff-hunk-bg` | `#1c1c1f` | `#f4f4f5` |
| Diff/hunk text | `--diff-hunk-text` | `#a1a1aa` | `#52525b` |
| Diff/code | `--diff-code` | `#ececec` | `#18181b` |
| Diff/add text | `--diff-add-text` | `#7ee2a0` | `#1a7f37` |
| Diff/del text | `--diff-del-text` | `#f3a3a3` | `#b62324` |
| Composer/background | `--composer-bg` | `#101012` | `#ffffff` |
| Composer/border | `--composer-border` | `#3a3a3e` | `#d4d4d8` |
| Status/link | `--status-link` | `#a1a1aa` | `#52525b` |
| Tab/active background | `--tab-active-bg` | `#161618` | `#f4f4f5` |
| Tab/active marker | `--tab-active-marker` | `#e4e4e7` | `#18181b` |
| Inline code/background | `--inline-code-bg` | `#26262a` | `#e4e4e7` |
| Inline code/text | `--inline-code-text` | `#a1a1aa` | `#52525b` |
| Link/blue | `--link-blue` | `#ececec` | `#18181b` |
| Scrollbar/thumb | `--scrollbar-thumb` | `#2e2e33` | `#d4d4d8` |
| Chip/border | `--chip-border` | `#3f3f46` | `#a1a1aa` |
| Badge/border | `--badge-border` | `#3a3a3e` | `#d4d4d8` |
| Badge/background | `--badge-bg` | `#26262a` | `#e4e4e7` |
| Code/comment | `--code-comment` | `#71717a` | `#71717a` |

### Light terminal ANSI colours

Each colour is at least 4.5:1 on its row's `--term-bg`. Dark rows use xterm's defaults.
Normal and bright slots may share a colour to preserve the palette while keeping both readable.

| ANSI | xterm key | amber | charcoal | codex | catppuccin | catppuccin-latte | tokyo-night-day | gruvbox-light | one-light | solarized-light | kanagawa-lotus | rose-pine-dawn |
|------|-----------|-------|-------|-------|-------|-------|-------|-------|-------|-------|-------|-------|
| 0 | `black` | `#1a1c1f` | `#242424` | `#1a1c1f` | `#4c4f69` | `#4c4f69` | `#3760bf` | `#3c3836` | `#383a42` | `#556a72` | `#545464` | `#464261` |
| 1 | `red` | `#b3261e` | `#b3261e` | `#b3261e` | `#ac0c2f` | `#ac0c2f` | `#90001b` | `#9d0006` | `#a51110` | `#b60006` | `#95002b` | `#873a52` |
| 2 | `green` | `#22743a` | `#22743a` | `#22743a` | `#28651b` | `#28651b` | `#405b1f` | `#676200` | `#287c2a` | `#5d6e00` | `#4a6228` | `#286983` |
| 3 | `yellow` | `#8a5300` | `#8a5300` | `#8a5300` | `#8a5710` | `#8a5710` | `#6c4d1f` | `#8e5100` | `#995f00` | `#8a5f00` | `#625b2a` | `#9e5600` |
| 4 | `blue` | `#0b6e8a` | `#0b6e8a` | `#0b6e8a` | `#1750bf` | `#1750bf` | `#004db6` | `#076678` | `#2f64dd` | `#006baf` | `#4d699b` | `#286983` |
| 5 | `magenta` | `#6f42c1` | `#6f42c1` | `#6f42c1` | `#712fc6` | `#712fc6` | `#7847bd` | `#8f3f71` | `#a626a4` | `#c12073` | `#624c83` | `#755f8d` |
| 6 | `cyan` | `#0f6f74` | `#0f6f74` | `#0f6f74` | `#0e6b70` | `#0e6b70` | `#005f4a` | `#316b48` | `#0072a9` | `#00746d` | `#216276` | `#33717c` |
| 7 | `white` | `#5f5b56` | `#5f5b56` | `#5f5b56` | `#5c5f77` | `#5c5f77` | `#41508a` | `#504945` | `#686b77` | `#5a6a6c` | `#43436c` | `#605b78` |
| 8 | `brightBlack` | `#4e4b47` | `#4e4b47` | `#4e4b47` | `#64677d` | `#64677d` | `#41508a` | `#504945` | `#686b77` | `#586e75` | `#43436c` | `#605b78` |
| 9 | `brightRed` | `#c92d24` | `#c92d24` | `#c92d24` | `#c41545` | `#c41545` | `#90001b` | `#9d0006` | `#a51110` | `#b60006` | `#95002b` | `#873a52` |
| 10 | `brightGreen` | `#277d3f` | `#277d3f` | `#277d3f` | `#2f7620` | `#2f7620` | `#405b1f` | `#676200` | `#287c2a` | `#5d6e00` | `#4a6228` | `#286983` |
| 11 | `brightYellow` | `#9f6100` | `#9f6100` | `#9f6100` | `#905c13` | `#905c13` | `#6c4d1f` | `#8e5100` | `#995f00` | `#8a5f00` | `#625b2a` | `#9e5600` |
| 12 | `brightBlue` | `#1a7391` | `#1a7391` | `#1a7391` | `#0b59f4` | `#0b59f4` | `#004db6` | `#076678` | `#2f64dd` | `#006baf` | `#4d699b` | `#286983` |
| 13 | `brightMagenta` | `#7f52d1` | `#7f52d1` | `#7f52d1` | `#8839ef` | `#8839ef` | `#7847bd` | `#8f3f71` | `#a626a4` | `#c12073` | `#624c83` | `#755f8d` |
| 14 | `brightCyan` | `#13767e` | `#13767e` | `#13767e` | `#13737a` | `#13737a` | `#005f4a` | `#316b48` | `#0072a9` | `#00746d` | `#216276` | `#33717c` |
| 15 | `brightWhite` | `#0d0d0d` | `#111111` | `#0d0d0d` | `#4c4f69` | `#4c4f69` | `#3760bf` | `#3c3836` | `#383a42` | `#556a72` | `#545464` | `#464261` |
<!-- END GENERATED THEMES -->

### Terminal and syntax

The terminal surfaces (`--term-bg`, `--term-fg`, `--term-cursor`, `--term-selection`) are rows in
the same table, and the ANSI‑256 palette in theme.rs is the standard xterm palette — it does not
change with the UI theme. Programs pick their own cell colors for the one terminal background;
dim text is expected to sit lower in contrast, and box-drawing or block glyphs keep the program's
color so borders and bars still meet the background. The cursor and selection are neutral grays
in both modes (`#e4e4e7` cursor on the near-black ground), so the terminal never reintroduces
the retired chrome hue through its own surface; text the program colors itself (a TUI's own
accent) is the program's business and is drawn as sent.

The overlay surfaces follow the same rule: the modal scrim is a plain black alpha token, menus
and popovers paint from the elevated ground with a hairline edge, and no surface in the shell
uses blur or glass as decoration — depth is tonal step plus hairline (§7).

Code in chat, diffs and the file viewer is colored by the `--syntax-*` tokens (keyword, string,
number, type, variable, meta), each chosen readable on the panel and elevated surfaces. Diff
add/delete text and fills are their own tokens (`--diff-add-text` on a green wash, `--diff-del-text`
on a red wash, hunk strip on the elevated ground) so added and removed code never depends on
color alone — the `+`/`-` sign and the words say it too.

`--pdf-page` is `#ffffff` in both columns on purpose: a PDF page is paper, not UI, and the viewer
must not tint it for the theme.

### File viewer

- `--notice` colors a note that the view is partial (a file cut short, code too long to color):
  the size in the header's meta line becomes `256 KB of 1.3 MB`, always beside a warning icon so
  the color is not the only sign.
- A file that cannot be previewed says so in one sentence ("This file can't be previewed here…")
  over its type and size; opening and loading states are stated in plain words in the header
  meta line or the empty pane, never a silent blank.
- Line numbers sit quieter than the code they number.

### Rules

- No hue is reserved for chrome. Primary (Send, primary buttons) is the near-white/near-black
  inverse fill; accent is the neutral focus-ring gray; selection is a neutral fill.
- Agent state always has a written label as well as color: sidebar dots and badges carry their
  word in accessible names and tooltips, and other surfaces draw the word. Idle is faint gray,
  never green.
- Tints are named tokens (`--status-*-tint`, diff fills, the amber blocked tint); components do
  not introduce ad hoc translucent state colors — they read the token, or the `tint` helper in
  theme.rs.
- The theme preference (`dark` / `light` / `system`) resolves in `crates/orion-ui/src/theme.rs`
  and the settings store; there is no `data-theme` attribute, stylesheet variable or meta theme
  color in the GPUI shell.

### Token groups

Three generations of names over the one ramp, all authored in `theme.rs` in the same edit:

| Group | Carries | Painted by |
|-------|---------|------------|
| Legacy (`surface_*`, `border_*`, `text*`, `accent`, `primary`, `status_*`, `syntax_*`, terminal) | The base ramp plus focus/primary/status semantics | Analytic readers and the kit sync (`sync_gpui_kit`) |
| Herd-reference (`surface_canvas`…, `diff_*`, `composer_*`, chips, badges, scrollbar) | The finer product surfaces: diff washes and text, composer ground, tab marker, inline code, link, scrollbar thumb, chip/badge edges | Sidebar rows, diffs, composer, status bar |
| `restyle_*` (window/panel/hover/selected, prompt/output blocks, code accent, attention) | The shell's actual paint | App chrome, chat blocks, tool rows |

The groups must agree value-for-value on shared roles (ground, panel, elevated, border, text) —
they met at seams before P1 and mismatched; retuning one without the others is a bug, and the
drift tests plus the per-group pinned tests in theme.rs exist to catch it. Status tints are
derived from their status hue at a fixed alpha (`status_working_tint` etc.), never re-picked per
component; the scrim behind modals is a plain black alpha token, and selection is always a
neutral fill, never a tinted wash of the accent.

## 3. Typography

### Scale

Sizes are functions on `Theme` in `crates/orion-ui/src/theme.rs`, scaled by density
(comfortable `1.0`, compact `0.85`) and by the interface size factor: Settings → Interface font
size (`uiFontSize`, 11–20px) replaces the density body size (14 comfortable / 13 compact), and
`ui_scale()` is chosen ÷ density, so every size below follows it. Nothing is a CSS `calc()` —
the GPUI shell multiplies in code.

| Theme accessor | Comfortable | Compact | Typical use |
|----------------|-------------|---------|-------------|
| `text_size()` | 14px | 13px | Body text, controls |
| `font_ui_body()` | 13px | scaled | Composer text, row titles |
| `font_ui_secondary()` | 12px | scaled | Meta lines, counts, status bar |
| `chat_prose_size()` | 15px | 14px | Chat prose, the user's prompt card |
| `chat_code_size()` | 13px | 12px | Code blocks, tool rows, diffs |
| `chat_heading_size(1)` | 18px | 17px | Markdown h1 |
| `chat_heading_size(2)` | 16px | 15px | Markdown h2 (h3 and below read as prose) |
| `font_title()` / `font_title_lg()` | 14px / 15px | scaled | Header and panel titles |
| `font_mono()` | 12.5px | scaled | Mono details at `--lh-code`-like leading |

### Faces

- UI and chat prose use the platform sans the GPUI text system resolves by default; no family is
  pinned for prose. The mono override was removed from the chat turn container in P1 — prose and
  the composer read in sans.
- JetBrains Mono stays pinned where monospace carries meaning: inline code spans, fenced code
  blocks, tool input/output rows, diffs, command lines prefixed `$`, and the terminal itself
  (its stack lives in `crates/orion-ui/src/terminal_font.rs`, sanitized and capped, with the
  user's configured family names first).
- Chat reading: prose sits on `CHAT_LINE_HEIGHT` (1.65); inline code is `0.87em` of its line
  (`CHAT_INLINE_CODE_RATIO`); `strong` is semibold in the strong text token; a code block is the
  code size on its own panel; headings follow the table above. Work heads, tool rows and meta
  lines keep their smaller sizes.

### Line breaking

Text breaking follows the platform shaping engine; there is no CSS `word-break` keying in the
GPUI shell. Sidebar paths and subtitles truncate in the middle (`truncate_middle`) so both ends
of a path survive; chat prose wraps by the shaping engine's rules. Code, commands and terminal
cells are never treated as words.

### Settings that touch type

Density (comfortable/compact), the interface font size above, the terminal's independent font
size (default 13px) and family list, and the theme mode live in the preferences store
(`crates/orion-ui/src/settings.rs`) as plain values read by `theme.rs`; the chat follows the
interface size, the terminal keeps its own.

### Density and interface size

Two independent axes, both resolved in `theme.rs` (`Theme::for_preferences`):

- **Density** (comfortable 1.0 / compact 0.85) scales spacing, radii and the `font_*` sizes.
  It never changes information architecture, row order or which panels exist, and it never
  shrinks a touch target: `TOUCH_TARGET_PX` (44px) and the sidebar's fixed row heights are
  physical constants outside the scale.
- **Interface size** (`uiFontSize`, 11–20px, unset = follow density) scales text and icons
  through `ui_scale()` = chosen ÷ density body size, clamped to the same range in
  `for_preferences`. It does not move spacing: a larger interface size grows glyphs and icons
  (`scaled_icon_size`), not panel gaps.

Line-heights follow the same split: chat prose on `CHAT_LINE_HEIGHT` (1.65), mono/details on
`mono_line_height()` (1.5 × density), titles tight by their size steps rather than by a leading
token. Terminal font families are sanitized before use (separators and control characters
stripped, names with spaces quoted, 200 characters max — `terminal_font.rs`), and the configured
names go in front of the built-in stack, never in place of it.

## 4. Spacing & Layout

### Base unit

All spacing derives from a 4px base, exposed as density-scaled accessors on `Theme`
(`space_1`…`space_5` = 4/8/12/16/24px comfortable, `panel_gap` 8px, `panel_padding` 16px).
Compact density multiplies every step by `0.85`; spacing is a density concern, never an
interface-font-size concern.

### Radii

| Token | Value | Usage |
|-------|-------|-------|
| `--radius-sm` | `6px` | Chips and inner controls (a sidebar constant) |
| `radius_control()` | `8px` | Buttons, inputs, chips |
| `radius_card()` | `10px` | Cards, prompt blocks, tool rows |
| `radius_panel()` | `12px` | Panels, columns, popovers |

(The drift tests pin the physical-size rows below against this table; keep their values in sync.)

### Sizes

| Token | Comfortable | Compact | Usage |
|-------|-------------|---------|-------|
| `--icon-size` | `18px` | — | Standard icon |
| `--mark-size` | `22px` | — | Brand mark |
| `--avatar-size` | `32px` | `26px` | Palette mark box |
| `--dot-size` | `7px` | — | Connection/status dot |
| `--touch-target` | `44px` | — | Minimum touch target in both dimensions, even in compact density |

Sidebar rows are fixed physical heights, not density-scaled: pane rows 48px, workspace/thread
header rows 30px (`PANE_ROW_PX` / `HEADER_ROW_PX` in `sidebar.rs`) — density is gained by
chrome removal, never by shrinking a row under the 44px touch invariant. The status bar is 24px
tall and full-width at the root; its one glyph button takes the largest hit area the bar allows
(24px, P5) instead of growing the bar.

### Focus and layers

Focus is a neutral ring, never a hue: `focus_ring_style` draws the accent gray around the
focused control (the kit ring and caret are synced from the theme accent in `sync_gpui_kit`).
Modals host above the panels (absolute, inset over the shell in the app root), popover menus and
pickers open over their triggers, and the terminal surface, chat and right column are siblings
in one flex row — nothing is a portal, a `z-index` ladder or a showModal top layer.

### Shell

- The window is a column: one 32px titlebar (sidebar toggle, drag title, OS window controls on
  the right), the three-column panels row, then the full-width 24px status bar.
- Reference layout (`shell_model.rs`): sidebar 300px, conversation 670px, right column takes the
  surplus with a 320px floor; below 1200px window width the right column collapses away and its
  room goes to the conversation. A shell terminal or a split pane hides the right column the
  same way. The classic two-column layout keeps the wider 264px sidebar. No geometry changed
  when the right column's default mode became Transcript (P4).
- The right column cycles Transcript → Source Control → Review on its header button; a
  source-control row click still jumps it to Review so the diff is visible.
- The sidebar is a resizable panel with a persisted width preference; at narrow widths it
  collapses to a rail (marks and state dots only, words clipped, never `display: none` — every
  control keeps the name a reader hears).
- The terminal stack is one live surface behind the Chat/Terminal lenses; changing views never
  creates a second connection, and the touch key bar (Esc, Tab, Ctrl, Alt, Shift, arrows,
  Enter) rides with the terminal on touch devices without dismissing the soft keyboard.
- Split panes are two full canvases side by side in the conversation column; while a split is
  open or a shell terminal is focused, the right column hides and its width goes to the
  conversation (`effective_conversation_width`). The classic two-column shell (narrow windows)
  keeps the sidebar at its wider preference width and drops the right column entirely.
- The sidebar width is a persisted preference (`sidebar_width`, fed through
  `ShellLayout::for_width_with_preference`), clamped by the layout module; below the rail
  breakpoint the sidebar becomes the icon rail instead of a narrower panel. Every scroll area
  shares the one thin rail: a transparent lane with a `--scrollbar-thumb` thumb, so lists and
  transcripts read as the surface they scroll on; essential horizontal scrollers (code) keep
  their own overflow handling inside their rows.
- Notices (a refused route, a failed lifecycle command) are one plain line inside the column
  they belong to, under a hairline — never a toast across the window and never a second copy
  of a message already on screen.

## 5. Components

The GPUI shell owns its anatomy here. Shared controls come from `gpui_kit::component` (buttons,
inputs, menus, tabs, toolbar, alerts, empty states, spinner, icons); `theme.rs` pushes Orion's
tokens into the kit's global theme (`sync_gpui_kit`), so kit components paint Orca neutrals
without per-component color code. Orion's own primitives live beside the features that use them
(`prompt_card.rs`, `review_pane.rs`, `source_control.rs`, `composer.rs`, `chat.rs`, `sidebar.rs`).
The kit owns a control's sizing, states and focus drawing; Orion owns its behavior and state.
Unless noted, every clickable element meets the 44px touch target (`TOUCH_TARGET_PX`) in both
dimensions.

### Buttons

`Button` with kit variants, used as the shell's one button vocabulary:

- **Primary** (near-white fill, near-black label): the affirmative action — Send-adjacent
  confirmations, chat/file Retry, the prompt card's "Answer", Create PR. One primary action per
  surface.
- **Secondary**: the resting choice — prompt-card options, review scope controls, settings
  actions.
- **Ghost**: quiet chrome — sidebar gear/help, search clear, header toggles, find-bar glyphs.
  Icon-only buttons always carry a tooltip and an accessible name.
- **Text**: inline actions inside a line — the attachment chip's `×`, tool-row headers, file
  path links (neutral code accent, underlined).
- Sizes follow the variant (`xsmall`/`small`/compact) with explicit height/min-size of
  `TOUCH_TARGET_PX` on touch surfaces; the one documented exception is the status bar's refresh
  glyph, capped by the 24px bar.
- **Disabled** buttons dim and do not fire (e.g. a prompt card's options while an answer is
  pending, model/access pickers with no provider data).
- **Danger** never looks dangerous at rest. Destructive actions stay neutral until they ask:
  closing a running agent goes through a confirm alert ("Close running agent?") first; danger
  color is reserved for the moment of risk and for error text.

### Inputs and fields

`Input` over an `InputState` (sidebar search and inline rename, Settings fields, the
source-control commit message, new-workspace fields). Draft text is local UI state: it is held
in the view's model, never written to disk unencrypted, and never dispatched automatically on
reconnection or focus change — the reader reviews and presses the action button. Sensitive
fields (secret prompts) stay out of undo queues and persistence entirely. Placeholder text is
dim secondary text; focus draws the neutral ring and caret synced from the theme accent.

### Menus and pickers

`PopupMenu` / dropdown menus (kit `menu` component) back the composer's model and access
pickers and the shell's menus: the current choice is checked, applies-on-restart choices say so
in the item text, and choosing emits a typed event — the label moves only once the pane accepts
the choice. The composer's `@` mention and `/` command menus insert tokens or attach chips
through the same menu surface; menu rows keep touch height and a checked/selected state a reader
can hear.

### Tabs and segmented switches

`TabBar` carries the workspace tab strip (tab, close `×`, new-tab `+`) and the Changes scope
segment (staged/unstaged/all). The right column's mode switcher is deliberately a single
cycling button labeled with the current mode ("Transcript" / "Source Control" / "Review") —
one click must always be enough to leave Transcript, and the label names where you are.

### Modals

Settings, New Workspace and the shell picker are `ModalShell` hosts mounted absolute over the
shell in the app root. A modal takes focus on open (returning to its opener on close), closes on
Escape and on its close button, and blocks the conversation behind it while open. There are no
bottom sheets or phone drawers in the GPUI shell; narrow windows collapse columns instead
(§4).

### Chips, badges, dots and marks

- Attachment chips: a 28px pill (label, truncated) with a `×` remove whose hit area is the full
  44px while the pill visual stays 28px. Removing a chip detaches it; nothing is read.
- Status dots: 7px in sidebar rows (pulsing while working), 8px dot-plus-word in tool rows.
  Badge grounds are the neutral badge tokens — the old amber badge is retired; color is never
  the sole carrier (the word is always in text or accessible name).
- Brand marks: 22px leading cells in sidebar rows; the chosen row is the neutral selection
  fill, never a colored rail or wash.

### Feedback and empty states

- `Alert` (kit) carries one-sentence failures with their recovery action beside them
  ("Couldn't attach — Try again"); error text uses the danger text token.
- `Spinner` shows only real work (review re-analysis/fetching), never decoration.
- Empty states say what is missing in one sentence and offer the way out: the chat's empty
  greeting, the sidebar's "No workspaces yet" (or "No panes match that search" with Clear),
  a preview that cannot be drawn.
- The full-width status bar (§4) is ambient feedback: working/hosts/panes counts with honest
  unavailable fallbacks, the branch count only when threads run on branches, and the usage
  segment (§2). It never pulses text and never repaints on a timer except its own 30s usage
  tick, which notifies only when the displayed string changes.

### Orion primitives

- **Prompt card** (`prompt_card.rs`): the agent's on-screen menu — title row, question, numbered
  options as secondary buttons, a custom-answer toggle opening a mono text line and a primary
  "Answer". Number keys pick the agent's own numbering; while an answer is pending every button
  disables; failures stay on the card in one plain sentence. The focused card takes the neutral
  ring edge; the resting edge is the soft border.
- **Chat turns** (`chat.rs`): user prompts are neutral prompt cards (stamp in the accessible
  name only, P3); agent turns keep their visible stamp. Tool rows fold around chevron + verb +
  object (shell commands keep their `$`), a dot-plus-word status, and their work inside —
  mono tool text with file paths as underlined neutral links, diffs with `+`/`-` signs on tinted
  fills, a quiet "full output in the Terminal Lens" path when clipped.
- **Review pane** (`review_pane.rs`): changed-file list, unified diff rows (add/del/context with
  signs, hunk strips, line numbers), scope tabs, and a Re-analyze button with spinner while a
  fetch runs.
- **Source control** (`source_control.rs`): staged/unstaged entries with status letters, stage
  controls, a local-only commit-message draft that is never sent by a mode switch, and Create PR
  with explicit blocked states ("No repository", "No upstream configured") instead of guesses.
- **Composer** (`composer.rs`): chips shelf, then the input; the affordance row carries `@`,
  `/`, Attach, Queue/Steer, the access chip (amber tint only for full access, keyed off the
  mode, never its label) and the model chip (short name on the chip, full label in menu and
  accessible name). Send/Stop are 44px; a blocked composer (prompt card showing) keeps its words
  and refuses to send.
- **Sidebar rows** (`sidebar.rs`): a virtualized tree (header rows 30px, pane/thread rows 48px)
  with keyboard cursor and a visible focus ring inside the selected row only, hover-revealed
  row menus (rename inline in an `Input`, close), pulse dots, and Search directly under the app
  header (P2 — no sidebar titlebar).
- **Icons** are kit `Icon` glyphs (`IconName`) at the 18px standard size, scaled by the
  interface factor through `scaled_icon_size`; Orion registers only the few extra glyphs the
  kit bundle lacks. Icons are drawn, never unicode characters standing in for a glyph system.
  A decorative icon is hidden from assistive tech; an icon-only button is never decorative —
  it carries the tooltip and accessible name that name its action. Brand marks in sidebar
  rows are the one place a glyph may carry color identity, and they stay muted chrome rather
  than spreading the palette.
- **Terminal pane** (`terminal.rs`): the native grid surface with its find bar (ghost glyph
  buttons), the touch key bar, and font settings applied to the grid; focus stays in the grid
  while the key bar is used.

### Settings surfaces

Settings (`settings.rs`) is a paged `ModalShell` host: pages of grouped items whose controls
write the one preferences store and apply live — theme, density and interface size repaint the
whole shell through the app's preference watch, with no restart and no save button for the
appearance group. Text fields there are kit `Input`s over `InputState`; toggles and choices are
the kit setting components, themed by the same sync. A setting that needs a restart or a
relaunch says so in its own row instead of pretending.

### Viewers, diffs and the review column

- The file reader (`file_reader.rs`) draws bounded source with line numbers in the dim token,
  wraps or clips long lines by its setting, and fails in one sentence with a primary Retry —
  never a blank pane. Over-long or unhighlightable text degrades to plain rows with the notice
  stated in the header, not hidden.
- The diff view (`diff_view.rs`) pairs a changed-file list with the unified patch; its scope
  `TabBar` (staged / unstaged / all) is a segmented switch, and selecting a file or a
  source-control row points it at that patch. Diff rows are mono: sign glyph, gutter numbers in
  the dim token, added/removed text on their tinted fills, hunk strips on the elevated ground
  (P1 tokens, §2).
- The review pane (`review_pane.rs`) is the same diff surface with its scope switch, a
  Re-analyze button that spins only while its fetch runs, and the full output one click away in
  the Terminal Lens when a row clips.

### Conversation extras

- The follow-up queue under the composer (`chat.rs`) lists held messages with their actions by
  name; nothing in the queue sends itself.
- Terminals the agent started render as quiet cards under the conversation (badge token + dot),
  filtered to this pane's own — they follow the last turn instead of pretending to be one.
- A blocked composer (prompt card up) parks its draft visibly and refuses to send or stop; the
  card owns the keyboard until it is answered (P3 mechanics, unchanged).

### Interaction rules that survive every surface

- Focus is visible: the neutral ring on the focused control, keyboard-reachable in tab order,
  restored to its opener when a modal closes.
- Disabled means inert and visibly quiet — never a color-only state.
- Destructive actions confirm first and look neutral until then.
- Every icon-only control has a tooltip and an accessible name; every status has its word.
- Drafts (composer, commit message, rename) are local until the reader's explicit action;
  nothing dispatches on reconnect, refocus or mode switch.

## 6. Motion & Interaction

### Timing

The GPUI shell animates state, not layout. The movements that exist:

| Surface | Motion | Notes |
|---------|--------|-------|
| Sidebar status dots | 250ms timer, stepped alpha wave 0.55–1.0 (`session_status::badge_color`) | Only while a row is working/blocked; an idle shell does not repaint. Text never pulses |
| Kit spinner | Stepped rotation while work runs (review fetch) | One turn of the arc per step; stops when the work stops |
| Usage bar fill | Width follows the reported percent | The one width that moves, because width is the quantity being read; a small inset element, never a container |
| Usage countdown | 30s timer, recomputed label | Notifies only when the displayed string actually changes (P5) |
| Menus, modals, pickers | Kit defaults | No custom entrance choreography in Orion code |

### Rules

- Only state changes move: hover, press, focus, working dots, a fetch spinner, the quota fill.
  Containers never animate width or height, and nothing pulses text.
- There are no sheet/drawer slides, waveform surfaces or spring easings in the GPUI shell; the
  numeric duration/easing tokens of the retired web client do not exist here.
- State remains legible with no motion at all: every animated indicator also carries its word,
  icon or accessible name. A timer that exists only to move a countdown still counts as state
  motion: it runs at 30s, and it stays silent until the displayed minute actually changes.

### What does not animate

There is no page-load choreography, no staggered reveal and no scroll-triggered entrance in
the GPUI shell: panels mount at their final geometry, lists virtualize without slide-ins, and
a lens switch swaps views instantly. The retired web client's sheet springs, voice waveform
and drawer slides have no GPUI counterpart and no token here pretends otherwise — if a surface
needs motion to say what changed, it says it with a state word or a dot instead.

## 7. Depth & Surface

### Strategy

**Tonal shift + hairline, with shadow reserved for overlays.** Resting shell surfaces have no
shadow; depth is one tonal step plus a hairline edge.

| Type | Value | Usage |
|------|-------|-------|
| Hairline | `border` / `border_subtle()` token | Shell panels, fields, controls, dividers |
| Strong edge | `border_strong` token | Hover/focus separation, composer border |
| Dashed edge | Dashed border in the badge/feedback tokens | Unknown or empty states |
| Tonal lift | Elevated ground on panel ground | Selection, chips, cards, prompt blocks |
| Tinted lift | Named tint tokens over an opaque surface | Agent states, diff washes, the amber access chip |
| Overlay shadow | Kit popover/menu shadow from the synced kit theme | Menus, pickers, modal cards only |

Resting content stands flat on its panel: the composer has no shadow and no card edge of its
own beyond its input ground and border, prompt blocks lift one tonal step over the output
blocks they answer, and a lifted row earns its edge from the hairline — never a hard offset
shadow, which belongs to no surface in this shell.

## 8. Accessibility Constraints & Accepted Debt

### Constraints
- WCAG 2.2 AA is the target; do not document numeric contrast without measuring both shipped themes
  and every actual backing surface.
- Focus draws the neutral ring (`focus_ring_style`) on the focused control; interactive
  controls remain keyboard reachable except the touch key bar, which intentionally preserves
  terminal focus and has hardware-key equivalents.
- Icon-only controls carry an accessible name and a tooltip; toggles expose their pressed or
  selected state; dialogs expose their role and modality to assistive tech.
- Status and loading lines use persistent elements with accessible names, present from their
  owner's first render and empty while idle, so their words are announced when they arrive;
  failures are stated in plain sentences in place, beside their recovery action. Agent state
  has text plus color: compact sidebar states keep their word in accessible names and tooltips,
  and the state word is drawn as text on every other surface.
- Touch targets meet `--touch-target` (44px) even in compact density; the one documented
  exception is the status bar's refresh glyph, capped by the 24px bar (P5).
- On touch screens the app's chrome (header, sidebar, tab strip, key bar, menus, buttons,
  tabs) is not text-selectable, while the transcript, code, files and fields are; the
  terminal's two-finger pinch sizes its font. A pressed button dims at once instead of
  filling; a list row (sidebar, menu, Settings page) fills instead.
- Motion is opacity-only where it pulses (status dots); nothing moves positionally, and state
  stays legible with no animation. Decorative icons are hidden from assistive tech.
- Global shortcuts default to **Mod+Shift+key**: Mod is Command on Apple platforms and Ctrl
  elsewhere. Settings lists the global bindings and allows changing or disabling them, with
  duplicate assignments blocked. Record also keeps other chords exactly as pressed (such as
  ⌘+PageUp); chords the OS or text editing keeps are refused. Bindings belong to this shell,
  not the remote PC or pane.
- Text-field selection and IME composition keep their keys. Focus-local list/tab navigation and
  reordering are separate from global bindings; they must not intercept terminal input.
  Global actions target the selected pane, and the original handled chord must never also
  reach its PTY. The plain chat page keys preserve composer draft, selection and focus,
  excluding modified keys, composition and other editable controls. They do not capture
  terminal keys.
- On touch screens app actions stay in buttons and menus; sidebar search is one keypress away
  (`sidebar.focusSearch`, rebindable). The key bar sends terminal input only; it is not an
  app-action toolbar.

- Keyboard structure mirrors the visual one: the sidebar tree takes arrows/Home/End with a
  visible ring on the cursor row only, tabs and menus are reachable in order, and a modal
  returns focus to the control that opened it. The terminal keeps its keys: app bindings never
  forward a handled chord into the PTY, and the touch key bar exists precisely so touch users
  are not forced into that bargain.
- Contrast is measured, not asserted: body and placeholder text aim at WCAG AA (4.5:1) on the
  surface they actually sit on, large text at 3:1. Where a token pair is known to sit below
  that (the faint tier on the darkest grounds), it is used for large or decorative text only —
  the state word, not the faint tint, carries the meaning.

### Accepted debt

| Item | Location | Why accepted | Exit |
|------|----------|--------------|------|
| Terminal content accessibility relies on the native grid's text model | `crates/orion-ui/src/terminal_grid.rs` | Screen-reader access to cell text is limited | Decide with orion TUI owners |
| Sidebar has no focus trap | `crates/orion-ui/src/sidebar.rs` | The collapsed sidebar is unmounted, but open-state trapping is not implemented | Add a shared focus utility |
| Modal focus is initialized, not fully trapped | `crates/orion-ui/src/modal_shell.rs` | Escape/close work; tab containment is not shared | Add the same focus utility |
