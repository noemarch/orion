# Git integration — Source Control column visual proof (2026-11-30)

Task 10 of `.omo/plans/git-integration-revamp.md`. Full command log, exit statuses and adversarial notes are in `.omo/evidence/task-10-git-integration-revamp.md`.

## Captures

| File | Window | Theme | Right column | Sampled colours | Mean | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| `screenshots/orion-1280x800-source-control-dark-comfortable.png` | 1280×800 | dark | open, **Source Control** | 328 | 37.2 | pass |
| `screenshots/orion-1280x800-source-control-light-comfortable.png` | 1280×800 | light | open, **Source Control** | 298 | 240.3 | pass |

Both PNGs are valid, 61,917 / 55,653 bytes, and read back at exactly 1280×800. Counts are distinct sampled colours from a System.Drawing pass over every 6th pixel; both frames are non-uniform and not blank.

## Capture setup (real window, not a mock)

- Binary: `G:\Temp\rust\target\debug\orion-ui.exe`, freshly built from the current worktree with `cargo build -p orion-ui` (exit `0`; log `G:\Temp\tmp\opencode\t10-build.log`). `cargo` was invoked by absolute path `G:\Temp\rust\home\bin\cargo.exe` because this shell's PATH lacks it.
- Script: `G:\Temp\tmp\opencode\task10-sc-capture\capture_sc.ps1` — a parameterized copy of `scripts/capture_issue16.ps1` kept outside the workspace. It starts the real executable with `Start-Process`, then uses `SetForegroundWindow` + `Graphics.CopyFromScreen` on the real window rect.
- Isolation: per-theme `ORION_DATA_DIR` under `G:\Temp\tmp\opencode\task10-sc-capture-runs\Orion-{theme}-comfortable-1280`, copied `workspaces.json` / `push.json` and a rewritten `preferences.json` with `theme=dark|light`, `density=comfortable`; `GPUI_DISABLE_DIRECT_COMPOSITION=1`, `RUST_LOG=warn`. Spawned orion processes are killed in `finally`.
- Navigation: the mode control at window-relative `(1015,55)` was clicked twice (Review → Transcript → Source Control), with region-signature change detection after each click at window-relative `(970,40,280,260)`. Both runs logged `MODE_SWITCH_DETECTED_1=True`, `MODE_SWITCH_DETECTED_2=True` and the visible label `Source Control`.
- Geometry: `SIZED=True`, `RECT=0,0,1280,800` after `MoveWindow`; the light run first restored to `320,162,1600,962` and was re-asserted to `0,0,1280,800` before capture.

## What the captures show

- Source Control column header `Source Control`, repository line `C:/rust-projects/orion · main`, `Create PR`, `Message`, `Commit message`, `Stage All`, and `Upstream counts unavailable`.
- A `CHANGES` list with real modified files and `+/-` counts, including `GLOSSARY.md`, `crates/orion-core/src/engine.rs`, `frame_dispatch.rs`, `route_table.rs`, `wire_shapes.rs`, `app.rs`, `diff_view.rs`, `lib.rs` — the same set as the worktree.
- Centre chat empty state, composer with `@`, `/`, `Access mode unavailable`, `Model unavailable`, and local status bar `0 working · 1 host · 1 panes`, `usage unavailable locally`, `Orion 0.1.0`.
- Dark uses the near-black plum ground with muted rose reserved for focus/selection; light uses the pale canvas with rose accents. Status letters `M` share the same warning colour in both themes.

## 1280px no-overflow assertion

At exactly 1280×800 the sidebar occupies roughly x=0–316, centre x=326–963, and Source Control x=972–1264, with the mode control fully visible at x≈990–1080. No Orion column is clipped or overlaid; every Source Control row and the Create PR / Stage All controls are inside the 1280px frame. As recorded in the 2026-11-27 three-pane evidence, a narrow strip of an always-on-top neighbouring window can appear at the far right edge of OS screen-copy frames; it is not an Orion surface or an overflow of Orion's layout.

## Touch targets and narrow width

- `source_control::tests::every_clickable_meets_the_44px_touch_target` — exit `0`, `1 passed; 0 failed` (`G:\Temp\tmp\opencode\t10-test-every_clickable_meets_the_44px_touch_target.log`).
- `app::tests::source_control_mode_third_mode_renders_panel_and_control` — exit `0`, `1 passed; 0 failed`; asserts the mode control's measured height equals `theme::TOUCH_TARGET_PX` (44px).
- `shell_model::tests::narrow_window_uses_rail_with_touch_targets` — exit `0`, `1 passed; 0 failed`; the narrow-width rail still exposes the mode control at ≥44px.
- Full lib suite (task 7 evidence) is 497/497, so all of the above ran together cleanly.

## Verdict

Task 10 gate passes on the real surface: two 1280×800 captures with the Source Control column open in dark and light, no Orion column overflow at 1280, 44px hit-target tests green, and plain-language unavailable/empty states visible. No commit was made; images and this report are left in the worktree for review.
