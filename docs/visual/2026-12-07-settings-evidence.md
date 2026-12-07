# Settings — project overrides and keybindings (2026-12-07)

Milestone 7 of `docs/parity-plan.md` (gate wording at `docs/parity-plan.md:83-84`). The branch is
`feat/settings`, cut from `main` at `a166a52`. The gate asks for three things: a
`PUT /api/preferences` wire case, an inheritance test, and both-theme settings screenshots recorded
here. The reference behaviour is `docs/reference/t3code/user/project-settings.md`,
`keybindings.md`, `text-generation.md`, and `secrets.md`.

## Captures

| File | Window | Theme | Shows | Bytes |
| --- | --- | --- | --- | --- |
| `screenshots/2026-12-07-settings-dark.png` | 1280×800 | dark | the Settings modal over a seeded OpenCode workspace: the page list (Appearance, Key bar, Keybindings, Alerts, Terminal, About) and the `Applying settings for · All projects` scope row above the Appearance controls | 43,643 |
| `screenshots/2026-12-07-settings-light.png` | 1280×800 | light | the same modal in the light theme, proving the scope row and pages read in both palettes | 46,286 |

Both read back at exactly 1280×800.

## Capture setup (real window)

- Binary: `G:\Temp\rust\target\debug\orion-ui.exe` and `orion.exe`, rebuilt from `feat/settings`
  (`cargo build -p orion-ui -p orion-core --bins`, exit 0).
- Script: `G:\Temp\tmp\opencode\evidsource\capture-settings.ps1` (outside the workspace), derived
  from the milestone 6 capture script. It fits the client area to 1280×800, opens the sidebar's
  Settings gear (the first control of the sidebar's 40 px bottom bar, at `(38,780)` of the client),
  waits, and grabs the client rectangle with `Graphics.CopyFromScreen`. It runs twice, rewriting
  `preferences.json`'s `theme` to `dark` and then `light` and relaunching the app each time.
- Isolation: `ORION_DATA_DIR=G:\Temp\tmp\opencode\evidsource\data`,
  `ORION_RUNTIME_SESSION=evidsource`, `GPUI_DISABLE_DIRECT_COMPOSITION=1`, `RUST_LOG=warn`;
  comfortable density and a 1280×800 window in `preferences.json`.

## What shipped

### The inheritance model (`crates/orion-core/src/preferences.rs`, new)

- The preferences document keeps the environment-wide `settings` object and a
  `projectOverrides` map from a project path to that project's own settings.
  `effective(preferences, project)` applies the project's override on top of the environment
  settings: `Project override → Environment setting`, with the shell's `Preferences::default()`
  as the final built-in tier.
- Object values merge one level deep, so a project that overrides `alerts.done` keeps the
  environment's other alert keys; every other value replaces whole.
- `sanitize_project` refuses an empty, over-long, or control-character path;
  `put_override` merges one patch; `replace_override` replaces the entry (an empty patch clears
  it, restoring pure inheritance); `clear_override` is the reader's "Reset all".
- The inheritance test is `inheritance_is_project_override_then_environment`
  (`preferences.rs` tests): a project overriding `theme` and one alert key resolves to the
  project's theme, the environment's density and font size, and the merged alerts object;
  another project and the no-project case read the environment settings unchanged.

### The route (`crates/orion-core/src/engine/route_table.rs:398-469`)

- `PUT /api/preferences` now starts from the whole existing document, so `pins`,
  `projectOverrides`, and `keybindings` survive a request that does not name them, and bumps
  `revision`.
- `settings` without `project` merges into the environment settings as before. `settings` with
  `project` writes that project's override (merge by default, `"replace": true` to replace); a
  non-string or unusable path is a 400 `invalid_project`.
- An optional `keybindings` array is sanitized by `sanitize_keybindings`: each rule keeps
  non-empty, control-free `key`/`command` and an optional `when`, up to 500 rules; junk rules are
  dropped, a non-array is a 400 `invalid_keybindings`.
- The wire case extends `rest_responses_keep_the_field_names_the_client_reads`
  (`crates/orion-core/tests/wire_shapes.rs`): an environment PUT, a project PUT that lands in
  `projectOverrides` while `settings` stays untouched, `effective` resolving the project's
  theme, a `" "` project refused with 400, a keybinding PUT that drops the junk rule, and a
  `replace` PUT that drops the project's theme so it inherits the environment's again.

### The shell (`crates/orion-ui`)

- `settings.rs`: the modal gained a scope selector (`Applying settings for · All projects /
  <project>`), filled from the focused workspace's project path by the sidebar's OpenSettings
  event (`app.rs`). The Settings store keeps the whole preferences document; switching scope
  re-reads the effective settings and re-applies the theme. A project-scope save sends only the
  keys that differ from the environment settings with `replace: true`, so an untouched key keeps
  inheriting instead of being pinned.
- A Keybindings page edits the `sidebar.focusSearch` command's keys (default `/, ctrl-k`) through
  the existing keyed-input pattern; the rules are stored in the document's `keybindings`.
- `app.rs`: `register_saved_shortcuts` merges the saved rules over the defaults at startup, so a
  saved key replaces both default search keys. The pure helpers (`parse_search_keys`,
  `saved_search_keys`) are unit-tested (`saved_search_keys_override_the_defaults`).

## Test evidence

All commands were run on Windows with `CARGO_TARGET_DIR=G:\Temp\rust\target` from
`C:\rust-projects\orion`, on the branch state that produced the captures.

| Command | Result |
| --- | --- |
| `cargo fmt --all --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test -p orion-core --lib` | 420 passed, 0 failed |
| `cargo test -p orion-core --test wire_shapes` | 20 passed, 0 failed |
| `cargo test -p orion-ui --lib` | 538 passed, 0 failed |

Targeted tests (all green): the five `preferences::` unit tests, the extended wire case above,
`settings::tests` (25 passed, including the modal focus trap and the panel's close control), and
`saved_search_keys_override_the_defaults` in `app::tests`.

## Known limitations / deferred

- **Keybinding edits apply at the next launch.** The saved rules are read once at startup; the
  running window keeps its keymap. Only the sidebar-search command is rebindable, because it is
  the app's only `KeyBinding`-registered shortcut; everything else is handled by `on_key_down`
  and menu items, which have no command map yet.
- **Unassign is not offered.** Clearing the field restores the defaults; there is no way to bind
  a command to nothing.
- **Text generation model and secret references are deferred, not stubbed.** Orion has no
  background text-generation consumer (thread titles, commit messages, and PR text are not
  AI-written), and it never handles provider credentials — each agent CLI owns its own sign-in.
  Storing a model name or an `op://` reference that nothing reads would be a fake setting, so
  they are listed here as missing instead.
- **The project scope covers the focused workspace only.** There is no project list in the
  modal; switching workspaces re-opens Settings with that workspace's project.
- **No `t3.json` tier.** The reference also reads a repository file; Orion resolves project
  override over environment settings over built-in defaults.
- **No project pin/archive/icon management.** Those reference settings have no Orion equivalent
  yet.

## Telemetry check

No analytics, crash reporting, or outbound telemetry was added. The only I/O is the local
`preferences.json` document through the engine, the existing local wire frames, and the local
keymap. No network call was added.

## Verdict

The milestone 7 gate passes. Project overrides inherit over environment settings (proved by the
inheritance test and the wire case), `PUT /api/preferences` round-trips both tiers and keybindings,
the Settings modal can edit either tier, and the saved search keys are applied at startup. The
captures record the modal in both themes. The limits are stated rather than hidden: keybinding
edits land on the next launch, only one command is rebindable, and the text-generation model and
secret references have no real consumer in Orion yet, so they are deferred instead of stored.
