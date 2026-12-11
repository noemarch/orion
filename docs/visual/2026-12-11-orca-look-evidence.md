# Orca look — shell redesign in GPUI (2026-12-11)

Post-parity design overhaul on `feat/orca-look`, driven by the user's Orca
reference screenshot and audited under the impeccable skill's Operate mode
(brief wins: full Orca look, implemented natively in GPUI/GPUI-kit). Five
phases, each committed separately and verified with targeted tests plus
real-window captures: P1 `035f840`, P2 `09a1b8a`, P3 `06c53f2`, P4 `0202f48`,
P5 `aa0013d` (fmt fixup included), docs slice with this file.

## Captures

| File | Window | Shows | Bytes |
| --- | --- | --- | --- |
| `screenshots/2026-12-11-orca-shell.png` | 1280×800 | full shell: single titlebar (Search directly under it), center chat with Orca placeholder and short model chip, right column defaulting to Transcript with `OpenCode · model unavailable` header and real `Supervised` footer, full-width status bar with refresh icon and honest usage text | 30,565 |
| `screenshots/2026-12-11-orca-settings.png` | 1280×800 | Settings modal in Orca neutrals (near-black ground, gray panels, white text, no plum/rose) | 43,164 |

Frames copied from `G:\Temp\tmp\opencode\evidsource\frames\` (real-window
captures via the existing capture scripts, client area exactly 1280×800).

## What shipped

- **P1 tokens + typography:** all three theme.rs palette groups and the
  kit sync retuned lockstep to Orca neutrals (dark ground `#0a0a0b`; light
  is a derived neutral counterpart). The rose accent is deleted: primary
  actions are near-white on near-black, focus/selection neutral. Status
  rule: RUN neutral-white pulse, INPUT amber, DONE green, ERROR ruby,
  idle faint (never green); color is never the sole carrier. Assistant
  prose and the composer are sans again (JetBrains Mono removed); mono
  stays for code, tool rows and diffs. DESIGN.md §2 table updated in
  lockstep so the drift tests stay green.
- **P2 chrome + sidebar:** the duplicate sidebar titlebar is gone; Search
  sits directly under the one app header. The offline warning keeps its
  own row above Search. Thread rows are branch-first and trail
  `model · age` joined from the snapshot pane's `started_at` (model-only
  fallback). Row heights and the 44px touch invariant are untouched.
- **P3 composer/chat:** Orca placeholder copy; access chip tints amber
  only for full-access (keyed on mode kind, labels verbatim, no plus
  glyph); model chip shows the short label (full label in menu + aria);
  attachment-chip remove hit area is now 44px; user-turn stamp dropped
  visually (kept in aria); tool rows carry a status dot beside the word
  and failed rows are ruby, not amber.
- **P4 right column:** defaults to Transcript (user-approved product
  call) with an `{agent} · {model}` header using honest fallbacks, and a
  read-only transcript footer showing the real access label. No
  shift+tab hint and no effort line: neither exists in Orion. Review
  and Source Control remain one cycle click away; geometry unchanged.
- **P5 status bar:** mounted once at the root, full width, same
  `global-status-*` ids. The Codex quota arm gains a tiny used-% bar and
  a reset countdown (`resets in 2h 48m`) from cached windows, repainted
  by a 30s ticker only when the label changes; a refresh icon re-issues
  the same usage read. A branch-count segment appears only when > 0.

## Honesty boundary (what was deliberately NOT copied)

Orca shows provider quota percentages with reset countdowns for every
provider, a memory readout (`1.2 GB`), an Off toggle, Tasks/Automations
pages, host trees and a mic button. Orion has no honest data source for
most of these, so they were skipped rather than faked: quota bars and
countdowns exist ONLY for the Codex quota arm (real `used_percent` /
`resets_at`); Claude and OpenCode keep their exact M8 token/cost text
with never a percent bar. Multi-provider fan-out (one segment per
provider), memory, the Off toggle, Tasks/Automations, host rows, mic,
traffic-light chrome on Windows, `/effort` and the shift+tab hint are
deferred or skipped. The one known deviation: the status-bar refresh
icon is a 24px hit area inside the 24px bar (the 44px rule governs
mobile touch targets; the bar itself is 24px by design in both apps).

## Detector / gates

- Impeccable detector run once after the changes:
  `impeccable.cmd detect --json --changed` — 0 deterministic-rule
  violations over 3,900 changed lines. (Browser overlay is unavailable
  for this native app, as expected.)
- `cargo fmt --all --check` exit 0; `cargo clippy --workspace
  --all-targets -- -D warnings` exit 0.
- `cargo test -p orion-core --lib` 443 passed; `--test wire_shapes` 21;
  `--test serve_smoke` 2; `cargo test -p orion-ui --lib` 546 passed.
- `scripts/check-named-tests.ps1 -Crate orion-core -TestType all
  -Filter serve_answers_bridge_health_on_port_zero,serve_rejects_unauthenticated_ws_and_api_when_token_is_set`
  — both matched, gate passed.

## Known limitations

- Light mode is derived neutral, reasoned from the dark mapping and
  pinned by tests; screenshot-verified after the merge in
  `docs/visual/screenshots/2026-12-11-orca-light.png` (main window;
  the settings modal was not captured in light that run).
- The Codex quota bar/countdown and branch segment are pinned by
  harness tests (fixtures answer unavailable, so rendered presence in
  the real app is compile/flow-verified only); the 30s ticker is
  exercised by fake-clock unit tests, not against a live pane.
- The prompt card dropped its JetBrains Mono pin in the same
  follow-up (prose now sans like the composer); neutral placeholder
  text `#71717a` sits under 4.5:1 contrast, matching the P1 token
  decision.
- DESIGN.md §1 and AGENTS.md carry pre-existing host edits that are
  deliberately not part of this change; only the §2 table (P1) and
  §2.5 (docs slice) hunks were committed.

## Telemetry check

No analytics, crash reporting, or outbound calls were added; the only
network surface remains the user-initiated update check from M9. The
impeccable detector ran locally against changed files only.

## Verdict

The shell now reads as Orca in GPUI: neutral palette, single titlebar,
branch-first sidebar rows with model·age, sans chat with Orca composer
copy and chips, Transcript-default right column with agent header and
real access footer, and a full-width status bar whose Codex segment
carries the tiny bar and countdown — every other indicator still fed by
real Orion data or honestly absent.
