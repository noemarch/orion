# Orion Design System

> **Status: current for the native GPUI shell.** Orion has no web client: the desktop app is
> `crates/orion-ui`, a native GPUI shell over `orion-core` built on gpui-kit, with no WebView and
> no JavaScript (`docs/adr/desktop-shell-ownership.md`). Live token values are
> `crates/orion-ui/src/theme.rs`; only the table in §4 is machine-checked against them. For the
> app as it is, read `docs/architecture.md`.

## 1. How to use this document

- Authority order: `theme.rs` > this document > gpui-kit defaults. When they disagree `theme.rs` wins, and this document is corrected in the same commit.
- Only §4's generated table (the marked block) is machine-checked: `native_tokens_match_the_design_table` in `theme.rs` parses it and fails the build when a token drifts.
- A restyle PR updates `theme.rs`, the generated table, and any prose it invalidates in the same commit.
- Must is a correctness constraint, Should is the default that needs a reason to override, May is an option.
- For anything not stated here, the gpui-kit Design Guides are normative; this document narrows them for Orion and never contradicts them.

## 2. Product thesis & task model

Orion is an agent orchestrator console: it runs AI agent CLIs in real PTYs and lets one person
watch, steer, and review them across projects. Its value is many agents' state made legible,
plus a fast path into the one that needs attention.

`Project → Thread → Workspace → Pane → Agent.` A **project** is a repository root on disk; a
**thread** is a conversation in it; a **workspace** is an isolated checkout (worktree) where
panes live; a **pane** is one PTY surface (an agent pane, a user-invoked shell terminal, or a
split); an **agent** is the CLI process in an agent pane, with a session state.

- Sidebar: find and switch project, thread, workspace, pane; read agent state at a glance.
- Transcript: read what the agent did, answer prompts, send the next message.
- Terminal lens: inspect the focused pane's live PTY.
- Right column: review and stage changes (Source Control, Review), read files.
- Status bar: counts, branch, connection, version.

Must stay immediately reachable: the focused pane's composer, every running agent's state,
Search, the focused pane's Terminal lens, and Escape to dismiss the top layer.

## 3. Identity: Orca Neutral

Orca Neutral is quiet, keyboard-first, and content-first. Dark is the default: near-black
ground, flat gray panels, porcelain text; light is the derived paper counterpart with the same
hierarchy. No chrome accent hue exists: primary actions are near-white on near-black (inverted
in light), and focus rings, selection fills, and the cursor are neutral grays. Saturated color
is reserved for agent state (RUN / INPUT / DONE / ERROR), never decoration, and color never
carries state alone: the state word stays in text and in the accessible name.

## 4. Tokens (generated)

All color is authored in `crates/orion-ui/src/theme.rs` as three lockstep token groups over one
neutral ramp: legacy (`--bg`…, accent, status, syntax, terminal), Herd-reference
(`--surface-canvas`…, diff, composer, chips, badges), and `restyle_*` (the shell's actual paint).
The groups must agree on shared roles (ground, panel, elevated, border, text); retuning one
alone mismatches seams. A future cleanup Should collapse the three into one Orion group; until
then every shared value is changed in all of them at once.

No raw color outside `theme.rs`: views read `cx.theme()` semantic tokens or `Theme::current()`.
Hex, `rgb`, and `rgba` literals belong only in the theme module, or in audited raster data whose
color is the data (`--pdf-page`). Tints are named tokens at a fixed alpha, never ad hoc
translucency at a call site.

The table below is mirrored value-for-value. Change a value in `theme.rs` and in the table
together, never one alone.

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

Terminal surfaces are the `--term-*` rows. ANSI-256 in `theme.rs` is the standard palette and is
theme-independent: programs color their own cells and those colors are drawn as sent, while the
cursor and selection stay neutral. The light ANSI columns above keep every color at 4.5:1 or
better on their row's `--term-bg`; dark rows use the palette defaults.

Code in the transcript, diffs, and file reader uses `--syntax-*`, readable on panel and elevated
ground. Diffs use their own add/del text and fill tokens on tinted washes with hunk strips on
elevated ground; `+` / `-` signs and words always accompany color. `--pdf-page` is `#ffffff` in
both modes: paper, not UI, never tinted. Overlays use a plain black scrim; menus and popovers sit
on elevated ground with a hairline; no blur or glass.

## 5. Typography & density

- Sizes are `Theme` accessors × `density_scale()` × `ui_scale()`, never literals at a call site: body 14 comfortable / 13 compact (or the Interface font size, 11–20), prose 15/14, code 13/12, headings 18/16 or 17/15 with h3 and below as prose, UI body 13, secondary 12, caption 11, titles 14/15, mono 12.5.
- Line height: prose 1.65 (`CHAT_LINE_HEIGHT`), mono and details 1.5 × density, inline code 0.87em of its line; titles are tight by size step.
- Faces: the platform sans for interface and prose; monospace only where it carries meaning (inline code, code blocks, tool input/output, diffs, `$` commands, the terminal grid), with the user's terminal families first in a sanitized, capped stack (`terminal_font.rs`).
- Density tiers: comfortable for sparse decisions and onboarding, standard for chrome, compact for toolbars, menus, and repeated data, extra compact only for exceptional utilities. Orion ships comfortable and compact as one interface setting, never per control; density changes scale, never information architecture, row order, or panels, and never shrinks the 44px touch target.
- rem rule: layout Must use rem helpers (`p_2`, `gap_3`, `text_sm`, `size_4`) or Orion's density accessors (`space_*`, `radius_*`), never `px()`. `px()` is only for audited physical constants: touch target, icon size, sidebar row heights, status-bar height, terminal cell metrics, hairlines, window insets, and bitmap dimensions.

## 6. Spacing, radii, alignment

- Spacing is a 4px base on `Theme`: `space_1`…`space_5` = 4/8/12/16/24 × density, `panel_gap` 8, `panel_padding` 16. Choose by relationship: 2 optical correction, 4 parts of one control, 8 related controls, 12 one content group, 16 separate groups, 24 separate sections, 32 a region boundary. Inside before outside; equal gaps mean equal relationships; never double padding.
- Radii: `--radius-sm` 6 (chips, inner controls), `radius_control()` 8 (buttons, inputs, menus), `radius_card()` 10 (cards, prompt blocks, tool rows), `radius_panel()` 12 (panels, columns, popovers). Nested surfaces are concentric: inner ≈ max(0, outer − gap), snapped to the nearest tier; a rounded parent clips or re-rounds its children, and an outward focus ring survives the clip.
- Physical sizes do not scale with density; the shared constants are in the table below. Sidebar rows are 48 (pane) / 30 (header), status bar 24.

| Token | Default | Compact | Where |
|-------|---------|---------|-------|
| `--icon-size` | `18px` | `18px` | control icons, scaled by interface size |
| `--mark-size` | `22px` | `22px` | brand mark |
| `--avatar-size` | `32px` | `26px` | agent avatar |
| `--dot-size` | `7px` | `7px` | agent state dot |
| `--touch-target` | `44px` | `44px` | minimum hit target |
- Alignment is structural. Peers attach to shared spines: the sidebar uses one leading mark slot, one title edge, one trailing state lane; transcript rows share gutter and author columns; the right column shares file and status lanes; the status bar's left and right groups sit on one center line. Intended-equal edges and gaps Must be equal to the rendered pixel, fixed at their common owner, never with a raw offset; a deviation must state hierarchy.

## 7. Shell layout

- The window is a column: a 32px titlebar (sidebar toggle, drag title, OS window controls on the right), the panel row (sidebar, conversation, right column), and a full-width 24px status bar.
- Defaults in `shell_model.rs`: sidebar 300 (264 in the classic two-column layout), conversation 670, right column taking the surplus with a 320 floor. Below a 1200px window the right column collapses and its width goes to the conversation; an open split or a focused shell terminal hides it the same way.
- The right column cycles Transcript → Source Control → Review from its header button; a source-control row click jumps it to Review so the diff is visible.
- The sidebar is resizable with a persisted, clamped width; below the rail breakpoint it becomes an icon rail of marks and state dots, words clipped but never removed, so every control keeps the name a reader hears.
- The terminal stack is one live surface behind the Chat/Terminal lenses: switching lenses never opens a second connection, and the touch key bar rides with the terminal without dismissing the soft keyboard.
- Only the region whose content overflows scrolls, each on the shared thin scrollbar; code rows keep their own horizontal overflow inside the row. A notice (a refused route, a failed lifecycle command) is one plain line under a hairline inside its column, never a toast across the window or a second copy of a message already on screen.

## 8. Component inventory

- **Button / icon button** → kit `Button` + `ButtonVariants`. Variants by meaning: primary only for the commit of a decision area (normally Enter's action), default for ordinary visible actions, ghost in toolbars and inline, danger for destructive commitment, text for the quietest inline action. Icon-only is a ghost Button with `Icon`, an accessible name, and a tooltip.
- **Input / text area** → kit `Input` / `Textarea` over their state types, with a visible label and help or error beside the field; `RadioGroup` for a small visible set, `Select` for a long one, `Switch` for a setting that applies immediately, `Checkbox` for independent choices.
- **ListRow** → local wrapper: leading mark slot, title, trailing state lane. Selected is a neutral fill on the row's own surface, never a leading rail or one-sided border.
- **Panel** → local wrapper over `Theme` panel tokens: `radius_panel()`, a hairline boundary, one tonal step, no shadow at rest; header with title and a menu for secondary actions.
- **Toolbar** → kit `Toolbar`: the primary action stays visible as a labeled Button, overflow is a `DropdownMenu`, object-scoped commands are a `ContextMenu` and never the only path to an essential command.
- **StatusPill** → local: a 7px dot plus the state word on neutral badge ground, tint at fixed alpha; color never alone.
- **EmptyState** → kit `Empty` (`EmptyHeader`, `EmptyTitle`, `EmptyDescription`): what is missing and the way out.
- **Modal** → local `ModalShell` (scrim, panel, focus on open, Escape restores focus to the opener) for New Workspace and the shell picker only; Settings uses its own `SettingsModal` / `SettingPage` with kit setting controls.
- **Feedback / chrome** → kit `Alert` (one sentence plus recovery), `Spinner` only for real work, `Skeleton` only while a known shape loads, `TabBar` / `Tab`, `Kbd`, `StatusBar`, and `Icon` / `IconName` from one icon family.

## 9. Interaction states & keyboard

- Every control designs rest, hover, pressed, open, focus-visible, selected, disabled, loading, and error. Disabled is quieter and inert, never color-only; a button that owns a popup stays pressed until it closes; selection persists and is distinct from hover.
- Focus is a neutral ring (`focus_ring_style`), never a hue, and must never be clipped. Focus order follows visual and task order; Escape dismisses the topmost layer and restores focus to the opener or the next logical target.
- Shortcuts are shell-owned: default **Mod+Shift+key** (Mod = Command on macOS, Ctrl elsewhere); Settings lists, rebinds, and disables them and refuses duplicates. A handled chord never also reaches the PTY, and terminal input is never intercepted.
- Drafts are local until an explicit action: never auto-sent on reconnect, refocus, or mode switch, and secrets stay out of undo, persistent storage, and unencrypted storage. `sidebar.focusSearch` stays one keypress away, the touch key bar is terminal input only, and prompt-card number keys follow the agent's numbering.

## 10. Feedback & overlays

- Choose the smallest surface: tooltip for a short explanation or shortcut of an unfamiliar icon; menu for a compact action list; popover for contextual controls that do not interrupt; dialog for one focused decision or short form; alert dialog for a consequential, irreversible confirmation that names the object and the consequence; notification for asynchronous status that needs no decision.
- Orion does not use sheets today: narrow windows collapse columns instead. Status that needs no decision is one plain line inside its column, not a toast.
- An `Alert` is for exceptional information in the current task, not a decorated container for tips. Never stack overlays; Escape dismisses the topmost; an overlay's actions refer only to objects it shows.

## 11. Data-heavy surfaces

- Transcript, terminal, source control, and files are dense, not cramped: stable headers and row identity, virtualized collections (`VirtualList`), unchanged keyboard semantics, tabular numerals for counts, line numbers, and diff stats, and right-aligned comparable numbers.
- Selection follows domain identity (pane, file path, hunk) and survives filtering, reordering, and refresh; focus, hover, active row, and multi-selection are visually distinct.
- The terminal is a native grid: ANSI colors are drawn as sent, cursor and selection stay neutral, the find bar is ghost glyphs, and focus stays in the grid while the key bar is used.
- Clipped agent output folds into a tool row that says "full output in Terminal lens". Diffs show signs, gutters, and hunk strips, and `+` / `-` and words always accompany color.
- File views are bounded and never blank: dim line numbers, a failure with Retry, and a words-plus-icon notice when the view is partial or unpreviewable. Every empty state explains the next action.

## 12. Copy & terminology

The lexicon is fixed across toolbar, menu, dialog, shortcut search, and docs: **agent** (an AI CLI in a pane), **workspace** (an isolated checkout), **pane** (one PTY surface), **thread** (a conversation in a project), **session** (a running process behind a pane), and the four agent states **RUN**, **INPUT**, **DONE**, **ERROR** (idle is the absence of all four: faint gray, never green).

- Sentence case everywhere: nouns for destinations and objects, verbs for commands, adjectives or short phrases for states; drop wrapper words (`Management`, `Module`, `Page`, and `Settings` inside Settings).
- Button labels name the result in one or two words (`Send`, `Stop`, `Stage`, `Commit`, `Save`); `Cancel` always leaves without committing, `OK` only acknowledges information, and `…` marks a button that opens a dialog or needs more input.
- Labels, buttons, tabs, and states take no final period; explanations and errors are complete sentences. An error says what happened and how to recover: `Couldn’t save. Check your connection and try again.` No `successfully`, no exclamation marks, no `please`.
- ALL CAPS only for the four state words and established acronyms; the ellipsis is the single character `…`.

## 13. Motion

- Only state changes move: hover, press, focus, working dots, a fetch spinner, the quota fill, the usage countdown. Containers never animate width or height, and text never pulses.
- Sidebar dots step alpha 0.55–1.0 on a 250ms timer only while a row is working or blocked; an idle shell does not repaint. The usage bar's width follows the reported percent because width is the quantity being read.
- Menus, popovers, and modals use kit defaults; there is no custom entrance choreography. The countdown runs at 30s and notifies only when its label changes.
- Reduced motion: honor the platform preference. State must be fully legible with no motion, because every animated indicator also carries a word, icon, or accessible name. There are no page-load reveals, staggered entrances, drawer slides, or springs.

## 14. Accessibility

- WCAG 2.2 AA target. Measure contrast in both themes on the actual surface: body and placeholder 4.5:1, large text 3:1; known sub-AA pairs are large or decorative only, and the state word, not the tint, carries meaning.
- Every action is keyboard-reachable, focus is visible and restored after overlays, and focus order follows task order (the terminal key bar excepted: hardware keys exist and focus stays in the grid).
- Every control has an accessible name; icon-only controls add a tooltip; toggles expose pressed/selected; dialogs expose role and modality; decorative icons are hidden from assistive technology.
- Persistent named status elements exist from first render (empty) so words announce on arrival; failures are one sentence plus recovery, in place.
- Motion is opacity-only and legible unanimated. Touch targets are 44px in buttons and menus; the key bar is terminal input, never app actions.

Accepted debt:

| Item | Location | Why accepted | Exit |
|------|----------|--------------|------|
| Terminal content accessibility relies on the native grid's text model | `crates/orion-ui/src/terminal_grid.rs` | Cell-text screen-reader access is limited | Decide with the orion TUI owners |
| Sidebar has no focus trap | `crates/orion-ui/src/sidebar/` | Collapsed content is unmounted; open trapping is unimplemented | Add a shared focus utility |
| Modal focus is initialized, not fully trapped | `crates/orion-ui/src/modal_shell.rs` | Escape and close work; containment is not shared | Add the same focus utility |

## 15. Design review checklist

A review judges decisions, not components. Ask, in order:

1. **Is the task clear?** Purpose, primary action, and next step are recognizable without guessing.
2. **Does every action keep its promise?** Label, control, state, scope, feedback, and result agree.
3. **Is hierarchy restrained?** One focal point per surface; strong color, primary buttons, badges, and alerts stay scarce.
4. **Could it do less, better?** Is any entry point, option, or state removable without weakening the task?
5. **Is the structure exact?** Peers share spines; equal gaps are equal to the rendered pixel; scrollbars sit at their region's edge.
6. **Does it follow the component system?** Standard controls keep their geometry, states, keyboard behavior, and dismissal; appearance comes from theme and scale tokens.
7. **Does it hold in every state and constraint?** Keyboard and focus, empty/loading/failure, longer copy, zoom, minimum window, reduced motion.
8. **Was it tested in a real window?** Complete the task with real content, not an ideal screenshot.
