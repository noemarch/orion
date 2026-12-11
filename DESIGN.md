# Orion Design System

Extracted from the shipped client (`crates/orion-ui/src/theme.rs`, `src/components/*`), not invented. The machine
copy of every token is the `:root` block in `crates/orion-ui/src/theme.rs`; every table below mirrors it value for
value. When a component needs a value that is not here, add it to both first.

## 1. Atmosphere & Identity

Orca Neutral: chat surface first, operations console second. Tokens in `theme.rs` (§2 mirrors
them; drift tests fail on disagreement): near-black ground, flat gray panels, porcelain text in
dark; derived paper in light. No chrome accent — primary near-white on near-black (inverted in
light), focus/selection/cursor neutral grays. Only saturated colors are agent states (Working
neutral-white pulse, Needs input amber, Done green, Error ruby, Idle faint gray, never green),
always with the state word in text/accessible name. User turns are neutral raised cards; dark
default, light same hierarchy, density scales without changing architecture (§§3–4).

Layout: sidebar grid (projects→threads, workspaces→panes; leading mark/title/trailing state;
neutral hover/selection, no colored rail; rail = mark+dot at narrow widths) under one full-width
titlebar (P2: Search under app header, gear/help bottom-left); right column = focused agent's
panel (Transcript default, cycle-click Source Control/Review, P4); bottom status bar alone
carries counts — working/hosts/panes left, branch/usage right, version last (§§4–5).

Messages say only what's needed now: actionable — one sentence + its control; waiting — one
muted phrase, one place, never repeated; causes/internals folded (Details) or shown only when
they apply, a known cause as the sentence; one situation, one message, one place. Resting screen
calm: destructive controls neutral until they confirm.

## 2. Colors

### Palette

All colors are authored in `crates/orion-ui/src/theme.rs` as three lockstep token groups over one
neutral ramp (see Token groups): legacy (`surface_base`…, `accent`, `status_*`), Herd-reference
(`surface_canvas`…, `diff_*`, badges, chips), `restyle_*` (the shell's paint). Change a value in
all shared groups or seams mismatch. Dark core ramp: ground `#0a0a0b`, panel `#131315`, elevated
`#1c1c1f`, border `#26262a`, text `#ececec`/`#a1a1aa`/`#71717a` (full ramp in table); light is
its derived counterpart (paper `#fafafa`, ink `#18181b`). No saturated chrome accent: primary
near-white on near-black (inverted in light), focus ring `#d4d4d8`, selection/cursor neutral.
Saturated color is agent status only — Working neutral-white, Needs input amber `#e5b84b`, Done
green `#3fb950`, Error ruby `#f85149`, Idle faint `#71717a` — always with its word, never alone.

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

Terminal surfaces (`--term-*`) are table rows; ANSI‑256 in theme.rs is the standard xterm palette,
theme-independent. Programs color their own cells (box/block glyphs, dim text, TUI accents) drawn
as sent; cursor/selection stay neutral. Overlays: scrim plain black alpha, menus/popovers on
elevated ground with hairline, no blur/glass (§7). Code (chat/diff/files) uses `--syntax-*`
(keyword/string/number/type/variable/meta) readable on panel/elevated; diff add/del use own
text+fill tokens on tinted washes, hunk strips on elevated — `+`/`-` and words, never color
alone. `--pdf-page` `#ffffff` both modes: paper, not UI, never tinted. Partial file views say so
in words+icon beside the meta line (`--notice`); unpreviewable/opening/loading states are one
plain sentence, never blank; line numbers quieter than code.

Rules: tints are named tokens/`tint` helper, no ad hoc translucent state colors; theme preference
(`dark`/`light`/`system`) resolves in theme.rs/settings, no `data-theme`/stylesheet variables.

### Token groups

Three generations over one ramp, same edit in `theme.rs`: Legacy (`surface_*`, `accent`,
`status_*`, `syntax_*`, terminal — base ramp/focus/status; analytic readers, kit sync
`sync_gpui_kit`); Herd-reference (`surface_canvas`…, `diff_*`, `composer_*`, chips/badges —
diff/composer/tab surfaces; sidebar/diffs/composer/status bar); `restyle_*` (window/panel/prompt/
code — shell's actual paint; chrome/chat/tool rows). Groups must agree on shared roles
(ground/panel/elevated/border/text) — retuning one alone mismatched seams before P1; drift +
per-group pinned tests catch it. Status tints derive from hue at fixed alpha, never re-picked
per component; scrim plain black alpha; selection neutral, never accent wash.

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

Shared controls are `gpui_kit::component` (as imported in `crates/orion-ui/src`); `sync_gpui_kit`
in `theme.rs` pushes Orion tokens into the kit theme — kit owns sizing/states/focus, Orion owns
behavior/state; primitives sit beside their features (named below). Unless noted, clickables meet
`TOUCH_TARGET_PX` (44px) both dimensions (exception: status-bar refresh glyph in 24px bar, §§4/8).

- **Buttons/icon-only:** kit `Button` (`ButtonVariants`) only. Primary (near-white/black inverse;
  one per surface), Secondary (resting choice), Ghost (quiet chrome), Text (inline). Icon-only =
  ghost/text `Button` + icon/tooltip/accessible name. Disabled dims, never fires. Danger neutral
  at rest — destructive confirms first; danger color only for risk/error.

- **Input/Field:** kit `Input` over `InputState` (sidebar search/rename, Settings, commit
  message, new-workspace). Drafts are local view state — never persisted unencrypted, never
  auto-dispatched on reconnect/refocus/mode switch; the reader reviews and presses the action.
  Secrets stay out of undo/persistence. Placeholder is dim; focus draws neutral ring/caret.
- **Menus/pickers:** `PopupMenu`/`DropdownMenu` (kit `menu`) for composer model/access pickers,
  `@` mentions, `/` commands and shell menus. Current choice is checked (audible to AT),
  applies-on-restart items say so, and the label moves only when the pane accepts the choice.
- **Tabs/segments:** `TabBar` for the workspace strip (tab, close `×`, new `+`) and diff scope
  (staged/unstaged/all). The right column instead is one cycling button naming its current mode
  (Transcript/Source Control/Review) — leaving Transcript is always one click.
- **Modals:** Orion `ModalShell` (`modal_shell.rs`: scrim, panel, focus on open, Escape/close
  returns focus to opener, blocks conversation behind) hosts New Workspace and the shell picker
  absolute in the app root. Settings is a separate paged modal (`settings.rs`: `SettingsModal`/
  `SettingPage`, kit `Input`/setting controls, live-applies; restart-needed rows say so). No
  bottom sheets/drawers; narrow windows collapse columns (§4).

- **Chips/badges/dots/marks:** attachment chips are 28px pills (truncated label) with `×` whose
  hit area is 44px (removing detaches only, reads nothing); status dots 7px in sidebar rows
  (pulse while working), dot+word in tool rows, on neutral badge grounds (old amber badge
  retired); brand marks 22px leading cells, selected row neutral fill, never a colored rail.
  Color never carries state alone.
- **Feedback/empty:** kit `Alert` = one-sentence failure + recovery action (danger text for
  errors); `Spinner` only for real work (review fetch), never decoration; empty states name what's
  missing + the way out (chat greeting, "No workspaces yet", no-match search + Clear).

### Orion primitives

- **Prompt card** (`prompt_card.rs`): agent menu — title/question, numbered Secondary options,
  custom-answer toggle (mono line + Primary Answer); number keys = agent numbering, all disabled
  while pending, failures on-card in one sentence; focused card neutral ring.
- **Chat/tool rows** (`chat.rs`): user turns neutral cards (stamp in name only, P3); tool rows
  fold chevron+verb+object (shell `$`), dot+word, mono output, path links, signed tinted diffs,
  "full output in Terminal Lens" when clipped. Queue under composer lists held messages by name,
  sends nothing itself; agent-started terminals are badge+dot cards under conversation (this pane).
- **Review/diffs** (`review_pane.rs`/`diff_view.rs`): file list + unified diff (signs/gutters/
  hunks/text+fills), scope `TabBar`, Re-analyze `Spinner` only while fetching; **file reader**
  (`file_reader.rs`): bounded source, dim line numbers, failure+Retry never blank (§2 notice).
- **Source control** (`source_control.rs`): staged/unstaged entries with status letters and stage
  controls, local-only commit draft (never sent by a mode switch), Create PR with explicit
  blocked states ("No repository", "No upstream configured").
- **Composer** (`composer.rs`): chip shelf + input; `@`, `/`, Attach, Queue/Steer, access chip
  (amber tint only for full access, keyed to mode not label) and model chip (short name on chip,
  full in menu/accessible name). Send/Stop are 44px; a blocked composer (prompt card up) parks
  its draft visibly, refuses to send/stop, and the card owns the keyboard.
- **Sidebar** (`sidebar.rs`): virtualized tree (30px headers, 48px pane/thread rows), keyboard
  cursor, ring on cursor row only, hover row menus (inline-rename `Input`, close), pulse dots,
  Search under app header (P2: no sidebar titlebar).
- **Icons/terminal:** kit `Icon`/`IconName` glyphs at 18px (`scaled_icon_size`), never unicode
  stand-ins; decorative hidden from AT, icon-only never decorative (tooltip+name above). Terminal
  (`terminal.rs`): native grid, find bar (ghost glyphs), touch key bar, font settings; focus stays
  in grid while key bar is used.

Cross-cutting: neutral focus ring, keyboard-reachable, restored to opener on modal close;
disabled inert/quiet never color-only; destructive confirms first, neutral until then; icon-only
= tooltip+name, status = word+color; drafts local until explicit action (no dispatch on
reconnect/refocus/mode switch).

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
- WCAG 2.2 AA target; document contrast only when measured in both themes on the actual surface.
  Body/placeholder 4.5:1, large text 3:1; known sub-AA pairs (faint on darkest) large/decorative
  only — state word, not tint, carries meaning.
- Focus: neutral `focus_ring_style`; keyboard-reachable (touch key bar excepted: preserves
  terminal focus, hardware equivalents exist); keyboard mirrors visuals (sidebar arrows/Home/End,
  ring on cursor row only; modal → focus back to opener). Icon-only = name+tooltip; toggles
  pressed/selected; dialogs role/modality.
- Status/loading: persistent named elements present (empty) from first render, so words announce
  on arrival; failures one plain sentence + recovery, in place. State = word+color (compact
  sidebar: word in name/tooltip; elsewhere drawn).
- Touch ≥44px (`--touch-target`) even compact (exception: status-bar refresh glyph, 24px bar P5).
  Touch chrome (header/sidebar/tabs/key bar/menus/buttons) not text-selectable; transcript/code/
  files/fields are; terminal pinch sizes font. Pressed button dims; list row fills.
- Motion opacity-only (dots), nothing positional; legible unanimated; decorative icons hidden (AT).
- Shortcuts default **Mod+Shift+key** (Mod=Command Apple/Ctrl elsewhere): Settings lists/changes/
  disables them, duplicates blocked; Record keeps chords as pressed (e.g. ⌘+PageUp), OS/text
  chords refused. Shell-owned, not remote/pane; handled chord never also reaches PTY.
- Text selection/IME keep keys; focus-local nav/reorder ≠ global bindings, never intercept
  terminal input; global actions target selected pane. Chat-page keys preserve draft/selection/
  focus (excl. modified/composition/editables); never capture terminal keys.
- Touch actions in buttons/menus only; `sidebar.focusSearch` (rebindable) one keypress away;
  key bar = terminal input only, never app actions.

### Accepted debt

| Item | Location | Why accepted | Exit |
|------|----------|--------------|------|
| Terminal content accessibility relies on the native grid's text model | `crates/orion-ui/src/terminal_grid.rs` | Cell-text SR access limited | Decide with orion TUI owners |
| Sidebar has no focus trap | `crates/orion-ui/src/sidebar.rs` | Collapsed unmounted; open trapping unimplemented | Add a shared focus utility |
| Modal focus is initialized, not fully trapped | `crates/orion-ui/src/modal_shell.rs` | Escape/close work; containment not shared | Add the same focus utility |
