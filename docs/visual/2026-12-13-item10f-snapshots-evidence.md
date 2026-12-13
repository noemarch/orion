# Item 10f - SnapShots (focused-window screenshot-only MVP) (2026-12-13)

Item 10f of `docs/parity-plan.md` (the SnapShots slice of deferred item 10)
is implemented on top of `277dc6c` (`main`) and left **uncommitted** for a
separate verifier/committer. Baseline `git status` showed only the five
pre-existing host edits (`AGENTS.md`, `DESIGN.md` §1 hunk, `GLOSSARY.md`,
`README.md`, `scripts/check-named-tests.ps1`) plus untracked `.ak/`,
`.impeccable/` and `.opencode/`; the generated-themes block in `DESIGN.md`
was not touched. `CHANGELOG.md` gained exactly one bullet under `## 0.1.0`.

## Definition and decisions (user-decided scope)

- **Windows-first MVP.** The capture target is the **focused (foreground)
  window** only, and the payload is a **screenshot only**: no app name,
  window title, accessibility text/controls, or any other metadata is
  captured or sent. Reference: `docs/reference/t3code/user/snap-shot.md`.
- **Off by default**, persisted preference; a dedicated STA trigger thread
  runs only while the feature is enabled. Shortcut is **both Shift keys
  together** (not configurable in this slice).
- Attach to the current draft (focused pane's composer) as a normal local
  file chip labeled `Snapshot`; **no auto-send** ever (explicit Send is
  unchanged). Failures are silent: no chip, no logging of bytes/paths/titles.
- **Bring-to-front is best-effort** through GPUI's `Window::activate_window()`
  at render time; Windows focus-stealing prevention may refuse it.
- Deferred explicitly (not built): accessibility/app text, window title,
  region capture, multi-monitor selection UI, sound/flash/animation,
  customizable shortcut, countdown, auto-send, and macOS/Linux.
  Attachments-dir prune is the same known limit as 10e (user-clearable).

## Seams and what shipped

- `crates/orion-core/src/engine/composer.rs`: `pub fn image_content_id(&[u8])
  -> u64`, FNV-1a 64, documented as a naming/dedupe id and **not** a security
  hash. This satisfies `save_clipboard_image`'s deterministic-hash invariant
  without changing its cap, naming, or dedupe rules.
- `crates/orion-ui/src/composer.rs`: `attach_saved_image_path` now takes a
  label; paste keeps `"Pasted image"` exactly, snapshot uses `"Snapshot"`.
  `ComposerModel::attach_snapshot_image(dir, png)` saves via the 10e seam
  using `image_content_id` and attaches one file chip. Identical captures
  share one path and dedupe to one chip. Added a mutable `Composer::model_mut`
  accessor for the app drain.
- `crates/orion-ui/src/snapshots/`:
  - `capture.rs`: foreground window -> RGBA -> PNG; pure testable
    `encode_png(rgba, width, height)` seam; typed unsupported error and
    stub on non-Windows.
  - `service.rs`: STA thread (`CoInitializeEx` apartment-threaded),
    `GetAsyncKeyState(VK_LSHIFT/VK_RSHIFT)` poll (~25 ms), edge-triggered
    when both first become down, re-armed only after at least one released;
    captures the foreground window **before** any Orion activation and
    sends PNG bytes over a `flume` channel. Stop flag on disable.
  - `mod.rs`: `set_enabled` / `take_pending` service gate; `drain_snapshots`
    (core seam save) and `attach_snapshot` helpers.
- `crates/orion-ui/src/app.rs`: at launch the persisted preference is read
  through `Runtime::http` and `set_enabled` is applied; a background task
  polls the channel, saves each capture via the core seam on the background
  executor, attaches the saved path to the main chat pane's composer, and
  flags render to activate the window (best-effort). With no focused pane,
  `attach_snapshot` is a no-op.
- `crates/orion-ui/src/settings.rs`: `Preferences.snapshots: bool` defaults
  `false`, round-trips through `settings_value` / `from_settings` (wire key
  `snapshots`), and a Windows-only `SettingsField::<bool>::switch` row
  labeled "Snapshots" calls `set_enabled` and `save_prefs`. The chosen
  persistence pattern is the existing `alertsOn`/`alertInput` one: the
  switch reads `SettingsStore::prefs` from `&App`, mutates it through `&mut
  App`, then calls `save_prefs(cx)` (PUTting the whole settings object via
  `Runtime::http`). `SettingItem` has no `debug_selector` builder in
  gpui-kit 0.9, so the row is identified by its "Snapshots" label (minor
  deviation from the debug-selector-id request).

## Capture route actually used, deps and lock

The **windows-sys route** is the concrete pixel path: `GetForegroundWindow`
locates the focused window, `windows_capture::window::Window::from_raw_hwnd`
validates it, a 32-bpp DIB section is created in a memory DC, `BitBlt` copies
the window DC into it, `GetDIBits` reads BGRA rows, a BGRA(bottom-up) -> RGBA
(top-down) conversion is applied, and `encode_png` writes the PNG via the
`image` crate's PNG encoder. The `windows-capture` 1.5 crate is a declared
dependency and is used for window validation; its one-shot
`GraphicsCaptureItem` frame API is a recording-style handler API and was not
driven in this MVP (documented deviation from the preferred route). The
`PrintWindow`-plus-`GetDIBits` variant of the fallback was not used because
`BitBlt` is the same memory-DC family and avoids the Xps-module `PrintWindow`
binding; elevated/protected windows may still fail or return a blank image.

`crates/orion-ui/Cargo.toml` (Windows target section only) adds
`windows-capture = "1.5"` and
`image = { version = "0.25", default-features = false, features = ["png"] }`
and extends the existing `windows-sys` feature list with
`Win32_UI_WindowsAndMessaging`, `Win32_UI_Input_KeyboardAndMouse`,
`Win32_Graphics_Gdi`, `Win32_System_Com`. `Cargo.lock` changed only by two
lines in `orion-ui`'s dependency list (`image`, `windows-capture`);
`windows-capture 1.5.0`, `image 0.25.10` and `png 0.18.1` resolve to the
already-locked versions. No other `Cargo.toml` changed.

## Tests and gates (Windows, `CARGO_TARGET_DIR=G:\Temp\rust\target`, cargo from `G:\Temp\rust\home\bin`, cwd workspace root)

| Command | Result |
| --- | --- |
| `cargo fmt -p orion-core -p orion-ui` | exit 0 |
| `cargo fmt -p orion-core -p orion-ui -- --check` | exit 0 |
| `cargo clippy -p orion-core -p orion-ui --all-targets -- -D warnings` | exit 0 |
| `cargo test -p orion-core --lib` | 457 passed, 0 failed (baseline 454 + 3) |
| `cargo test -p orion-ui --lib` | 558 passed, 0 failed (baseline 553 + 5) |

New tests:

- Core: `image_content_id_is_deterministic_for_same_bytes`,
  `image_content_id_distinguishes_different_bytes`,
  `image_content_id_of_empty_input_does_not_panic`.
- UI composer: `attach_snapshot_image_saves_png_bytes_and_labels_the_chip_snapshot`
  (asserts exact PNG bytes on disk, label `Snapshot`, survival into
  `begin_send_request`), `attach_snapshot_image_second_identical_capture_dedupes`.
- UI capture: `encode_png_writes_png_magic_bytes_on_a_small_buffer`,
  `encode_png_rejects_a_rgba_buffer_with_the_wrong_length`.
- UI settings: `snapshots_preference_defaults_off`.

## Manual verification status and exact steps (not exercised headless)

Runtime capture was **not exercised**: this environment cannot guarantee an
interactive desktop and the both-Shift edge plus foreground-window activation
need a real user session. Compile-time gates and pure seams above pass, but
the real capture/chip round trip is **unverified**. To verify manually on a
Windows desktop:

1. Build the workspace with `cargo build --workspace` (Zig 0.17.x required for
   `libghostty-vt`) and run `cargo run --bin orion-ui`.
2. Open Settings and confirm **Snapshots** is off; enable it and restart the
   app once to confirm the preference persists.
3. Switch to another visible window (e.g. Notepad with content), press and
   release **both Shift keys together**.
4. Confirm Orion comes to the front (best-effort) and the focused pane's
   composer has one chip labeled `Snapshot`. Confirm the PNG file appears
   under `default_data_dir()/attachments` and that **no message was sent**.
5. Repeated identical captures must not add a second chip. Disable the
   setting and confirm a further both-Shift press does nothing.

## Known limits and deviations

- **Elevated/protected windows may fail or blank.** BitBlt/GetDIBits cannot
  read some hardware-accelerated, UWP, or higher-integrity windows; the
  service then sends nothing and no chip appears.
- **Preferred route deviation:** `windows-capture`'s `GraphicsCaptureItem`
  one-shot path is not driven; the crate is used for window validation and
  the memory-DC route performs the transfer. Both routes are documented, not
  faked.
- **Best-effort bring-front:** `activate_window()` may be refused by Windows
  focus-stealing prevention; there is no retry or escalation.
- **No prune:** attachments are never deleted automatically (same limit as
  10e); the directory is user-clearable.
- **No logs of bytes/paths/titles** and no telemetry; no new wire kind, no
  auto-send; screenshots only.
- **Focused pane:** the app drain attaches to the main chat pane's composer;
  a split-pane-specific composer selection is not implemented in this MVP.
