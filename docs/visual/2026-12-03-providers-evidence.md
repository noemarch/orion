# Providers — model catalog and mid-thread model picker evidence (2026-12-03)

Milestone 1 of `docs/parity-plan.md` (gate wording at `docs/parity-plan.md:35`). The work is merged on
`main` at `f1fc8f1` (slice commits `23ca478` core, `2534bd9` shell). The gate asks for three things:
`wire_shapes` provider cases naming the model route, a `/api/agents` probe showing per-agent models,
and this document plus captures under `docs/visual/screenshots/`.

## Captures

| File | Window | Theme | Pane | Shows | Sampled colours | Mean | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `screenshots/2026-12-03-providers-model-picker-open.png` | 1280×800 | dark | OpenCode | composer model picker open, both catalog models, current item ticked | 285 | 34.6 | pass |
| `screenshots/2026-12-03-providers-model-selected.png` | 1280×800 | dark | OpenCode | picker after choosing GPT-5, affordance reads `GPT-5 (OpenAI)` | 246 | 34.9 | pass |

Both PNGs are valid and read back at exactly 1280×800 (47,918 / 44,972 bytes). Counts are distinct
sampled colours from a System.Drawing pass over every 6th pixel, so both frames are non-uniform and
not blank.

## Capture setup (real window, not a mock)

- Binary: `G:\Temp\rust\target\debug\orion-ui.exe`, freshly built from `f1fc8f1` with
  `G:\Temp\rust\home\bin\cargo.exe build -p orion-ui -p orion-core`, exit `0`
  (`G:\Temp\tmp\opencode\provs-build.log`). The runtime `orion.exe` sits beside it in the same
  target directory, which is the Step 0 discovery order, so no `ORION_BIN` override was needed.
- Script: `G:\Temp\tmp\opencode\evidprovs\capture.ps1` (outside the workspace), modelled on
  `scripts/capture_issue16.ps1`: `Start-Process`, `MoveWindow(0,0,1280,800)`,
  `SetForegroundWindow`, then `Graphics.CopyFromScreen` over the real window rect. Clicks are
  injected with `SetCursorPos` + `mouse_event`, not by coordinate guessing on a stale frame.
- Isolation: `ORION_DATA_DIR=G:\Temp\tmp\opencode\evidprovs\data`, `ORION_RUNTIME_SESSION=evidprovs`,
  `GPUI_DISABLE_DIRECT_COMPOSITION=1`, `RUST_LOG=warn`. The data directory holds a seeded
  `workspaces.json` with one workspace, one tab and one `opencode` pane, plus a `preferences.json`
  set to `theme=dark`, `density=comfortable`. Every launched `orion*` process is killed in `finally`.
- Agent choice: `claude` on this host is the broken Node-26 build (`claude --version` exits non-zero
  with `TypeError: Cannot read properties of undefined (reading 'prototype')` at
  `@anthropic-ai/claude-code/cli.js:386`), and `codex` and `pi` are not on `PATH`. `opencode` is
  installed and healthy (`opencode v2.4.3`), and it is one of the four providers the catalog names,
  so the pane is OpenCode. It exercises the same code path the screenshots are meant to prove: the
  picker's list and current value come from one `GET /api/pane/model` answer, and the switch mode is
  `relaunch`.

## What the captures show

- Composer affordance, before any click: `Claude Sonnet 4.5 (Anthropic) (default)`. Nothing was
  chosen yet, so the label is derived from the catalog's `default: true` entry, not from an invented
  pane value.
- Open dropdown: both OpenCode models, each carrying the `(on restart)` suffix because
  `switch` is `relaunch`, with the current option ticked.
- After clicking the second item: the affordance reads `GPT-5 (OpenAI)`. That label only appears
  when `POST /api/pane/model` answered `200` and the composer moved its label to the accepted id
  (`chat.rs:655-681`); a refusal would have left the label where it was.
- The sidebar pane row still reads `model unavailable`. That is correct and deliberate: the pane's
  own JSON `model` stays null until the CLI reports one, and the picker shows the provider default
  from the catalog rather than promoting a guess into the pane's state (`pane.rs:108-116`).
- Status bar: `0 working · 1 host · 1 panes`, `usage unavailable locally`, `Orion 0.1.0` — locally
  derived; no usage or cost is fabricated.

## What shipped — slice 1: core (`23ca478`)

- **Static model catalog.** `crates/orion-core/src/providers.rs` (module doc `providers.rs:1-13`)
  compiles the model lists into the binary — "the equivalent of a bundled manifest with no fetch
  step". `ModelChoice` and `SwitchMode` at `providers.rs:17-68`; `ProviderProfile` at `:70-87`;
  per-provider tables at `:92-115` (Claude, `opus`/`sonnet`/`haiku`, default `sonnet`, in-place
  `/model {model}`), `:120-136` (Codex, relaunch), `:139-155` (OpenCode, provider-qualified ids,
  relaunch), `:159-175` (Pi, relaunch). Everything else answers the empty `UNKNOWN` profile
  (`providers.rs:177-182`) through the `match` at `:189-197`, so a provider Orion cannot name a
  model for reports none and switches nothing. Conservative by rule: an unverified switch command is
  never typed into a live pane (`SwitchMode` doc at `providers.rs:30-40`).
- **`/api/agents` carries the catalog.** `engine/route_table.rs:306-331` adds `switch` and `models`
  (id, label, default) per agent, so one probe shows what each installed provider offers.
- **`PaneState.selected_model` outranks `reported_model`.** `engine/pane.rs:101-116` adds both fields
  and the `model_label` precedence (`selected` then `reported`, otherwise `None`); the pane JSON
  and agent JSON both use it (`pane.rs:597`, `:625`); setters at `:629-641`.
- **`GET /api/pane/model`** — `route_table.rs:2188-2218`, registered at `:157`. Answers `pane_id`,
  `provider`, `current`, `switch` and the `models` array; a shell or unknown provider answers an
  empty list and `switch: "none"`.
- **`POST /api/pane/model`** — `route_table.rs:2220-2273`, registered at `:158`. Records the choice,
  rejects an id the catalog does not name with `400 unknown_model` (`:2240-2246`), then applies it:
  `in_place` types the provider's own command into the PTY (`:2248-2253`, the `/model {model}` write
  for Claude Code) and answers `next_launch` otherwise. `model: null` clears the choice (`:2257-2260`).
- **Restart carries the selection.** `route_table.rs:2628-2639` appends `--model <id>` to the stored
  args for a provider whose `launch_flag()` is `--model` (Codex/OpenCode/Pi), and `:2694-2698` moves
  the choice onto the fresh pane so a later restart applies it again.
- **Tests:** `providers.rs:209-298` (one default per provider, unique ids, the four named providers,
  unknown provider switches nothing, Claude's in-place command, relaunch never types);
  `wire_shapes.rs:123-200` names both routes and the per-agent contract.

## What shipped — slice 2: the composer picker (`2534bd9`)

- The previously inert model label became a dropdown.
  `crates/orion-ui/src/composer.rs:680-724` renders a `Button` with `dropdown_menu`, one item per
  option, `checked` on the current one, and `.disabled(options.is_empty())` so a provider with no
  known models offers nothing to pick; it is placed in the affordance row at `composer.rs:812-825`.
  `model_button_label` (`composer.rs:244-266`) shows the selected option's label, the default with a
  `(default)` marker, or `Model unavailable`.
- Model state on the composer: `composer.rs:99-105` and `:224-242`.
- Chat wires it up. `chat.rs:321-356` parses one `GET /api/pane/model` answer;
  `chat.rs:551-555` adds that request to the existing refresh round-trip, which runs off the frame
  thread (`:534-566`) on attach (`:439` calls `refresh`) and on every refresh; `chat.rs:627-650`
  applies the answer only if the generation still matches (the staleness guard, `model_refresh_generation`
  at `:390-391`, bumped at `:531`), and a failed fetch leaves the picker as it was.
- A pick emits `ComposerEvent::ModelSelected`, subscribed at `chat.rs:362-365`, which posts
  `POST /api/pane/model` off-thread and moves the label only on `200` (`chat.rs:655-681`).

## Test evidence

| Command | Result |
| --- | --- |
| `cargo test -p orion-core --lib` | 355 passed, 0 failed |
| `cargo test -p orion-core --test wire_shapes` | 16 passed, 0 failed, including `the_model_routes_are_the_provider_contract` |
| `cargo test -p orion-ui --lib` | 516 passed, 0 failed, including the four picker tests |
| `cargo fmt --all --check` | clean, exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean, exit 0 |

The four picker tests:

- `composer::tests::the_model_picker_shows_the_selected_option_label` (`composer.rs:1434-1460`) — the
  button shows `Model: Sonnet`, the label, not the wire id.
- `composer::tests::the_model_picker_is_disabled_without_known_models` (`composer.rs:1463-1479`) — a
  provider with no known models renders a disabled affordance.
- `chat::tests::the_composer_picker_learns_the_pane_models` (`chat.rs:3567-3619`) — one
  `GET /api/pane/model` answer fills `model_options`, `model_label` and `model_switch`.
- `chat::tests::a_stale_model_answer_does_not_change_the_picker` (`chat.rs:3622-3654`) — an answer
  from an older generation is dropped.

`the_model_routes_are_the_provider_contract` (`wire_shapes.rs:123-200`) is the route-level gate: both
routes 404 without a pane, `/api/agents` names `switch` and `models` per provider (`in_place` for
Claude, `relaunch` for Codex), a shell pane answers an empty model list with `switch: "none"`, and a
model outside the catalog is rejected rather than coerced.

## Known limitations / deferred

- The selection is not persisted across a daemon restart. `SavedPane`
  (`crates/orion-core/src/engine/store.rs:20-34`) has no model field, so the next daemon start
  restores a pane with no choice. The restart route keeps it within a session (`route_table.rs:2694-2698`),
  not across processes.
- Pi's paired `--provider` flag is not composed. The catalog names Pi models by provider-qualified id
  (`providers.rs:157-175`) and the launch flag is only `--model`, so a Pi relaunch sends half of the
  pair; Pi is named in the catalog because its ids are known, but the relaunch flag is incomplete
  rather than verified.
- The `in_place` write is gated on the pane not having exited (`route_table.rs:2248-2255`), not on
  the agent being idle. Choosing a model while the CLI is mid-turn writes `/model …` into its input
  buffer; the CLI applies it when it next reads a prompt.
- The catalog is static by design — no fetch, no sign-in probe, no account or custom models. That is
  the offline-startup decision recorded in the module doc (`providers.rs:1-13`), not an unfinished
  slice.

## Telemetry check

No network call, analytics, or outbound telemetry was added. The only I/O is the local PTY write that
delivers the in-place switch (`route_table.rs:2250`) and the existing local HTTP routes served by the
engine (`route_table.rs:157-158`), which the shell already talked to. The catalog is a compiled-in
constant; the picker reads it through the same loopback/Tailscale gateway the rest of the shell uses
(`chat.rs:554`). No provider API is contacted, no credential is read, and nothing is reported
anywhere — consistent with `docs/parity-plan.md:61-69` and the zero-telemetry invariant.

## Verdict

The milestone 1 gate passes on the real surface. `wire_shapes` names both model routes and the
per-agent contract (`wire_shapes.rs:123-200`), `/api/agents` reports per-agent models
(`route_table.rs:306-331`), this document records the shipped slices with file:line references, and
two OS-level captures show the picker open and a selection applied from the composer on a live
OpenCode pane. 355 / 16 / 516 tests pass, fmt and clippy are clean.
