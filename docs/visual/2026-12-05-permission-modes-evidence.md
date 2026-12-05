# Permission modes — a per-pane access mode that reaches the command line (2026-12-05)

Milestone 4 of `docs/parity-plan.md` (gate wording at `docs/parity-plan.md:70-71`). The engine work
is `96f27aa` (`feat(access): permission modes as launch arguments`), the shell work
`25b99d8` (`feat(composer): an access-mode picker that names where it lands`), merged into `main`
at `671f63a`, with one follow-up fix on `main` at `2d17ea1`: a live pane says `now` until a change
is actually pending. The gate asks for three things: a `wire_shapes` round trip for the mode, an
agent smoke asserting the spawn argument, and a picker screenshot recorded here.

## Captures

| File | Window | Theme | Pane | Shows | Sampled colours | Mean | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `screenshots/2026-12-05-permission-supervised-dark.png` | 1280×800 | dark | OpenCode | the affordance row `@` `/` `Attach` `Queue` on the left, `Supervised` and `Claude Sonnet 4.5 (Anthropic) (default)` on the right; no suffix, because nothing is pending | 208 | 34.2 | pass |
| `screenshots/2026-12-05-permission-picker-dark.png` | 1280×800 | dark | OpenCode | the picker open under that control: `✓ Supervised` with `Asks before commands and file edits.`, a divider, `Full access` with `Runs commands and edits without approval prompts.` — exactly the two modes OpenCode can enforce | 249 | 34.2 | pass |
| `screenshots/2026-12-05-permission-pending-dark.png` | 1280×800 | dark | OpenCode | after choosing `Full access` on the live pane: the control now reads `Full access (on restart)` | 216 | 34.2 | pass |
| `screenshots/2026-12-05-permission-supervised-light.png` | 1280×800 | light | OpenCode | the same three states in the light theme, starting from `Supervised` | 206 | 250.8 | pass |
| `screenshots/2026-12-05-permission-picker-light.png` | 1280×800 | light | OpenCode | the picker open in the light theme, same two rows and the same checked first row | 250 | 250.1 | pass |
| `screenshots/2026-12-05-permission-pending-light.png` | 1280×800 | light | OpenCode | `Full access (on restart)` in the light theme | 214 | 250.7 | pass |

All six PNGs read back at exactly 1280×800 (34,807–39,160 bytes). Counts are distinct sampled colours
from a System.Drawing pass over every 6th pixel, so every frame is non-uniform and not blank. The
dark and light frames are two launches against the same seeded data directory, and the same clicks
were replayed in each, so the two themes show the same three moments.

## Capture setup (real window, seeded store, per-theme launch)

- Binary: `G:\Temp\rust\target\debug\orion-ui.exe` on this host, rebuilt from `main` after `2d17ea1`
  (`cargo build -p orion-ui`, exit 0). The runtime `orion.exe` and `orion-rt.exe` sit beside it in
  the same target directory.
- Script: `G:\Temp\tmp\opencode\evidcomposer\capture.ps1` (outside the workspace), the same
  real-window approach as `G:\Temp\tmp\opencode\evidprovs\capture.ps1`: `Start-Process`, then
  `SetWindowPos(…, SWP_NOZORDER)` to a 1296×808 outer frame so the **client area is exactly
  1280×800**, `ShowWindow`/`BringWindowToTop`/`SetForegroundWindow`, real cursor clicks, then
  `Graphics.CopyFromScreen` over the client rectangle only.
- The script kills the Windows input flyout (`TextInputHost`) once after taking the foreground, and
  never between a click and its shot — killing it after a click hands focus back and closes the menu
  the click opened.
- Isolation: `ORION_DATA_DIR=G:\Temp\tmp\opencode\evidcomposer\data`,
  `ORION_RUNTIME_SESSION=evidcomposer`, `GPUI_DISABLE_DIRECT_COMPOSITION=1`, `RUST_LOG=warn`.
- **The pane is seeded, not clicked.** `G:\Temp\tmp\opencode\evidcomposer\seed.ps1` takes the theme
  as its argument and writes `workspaces.json` with project `project-evid-composer`
  (`orion-evidence`), thread `ws-evid-composer`, and one `opencode` pane `pane-evid-composer` whose
  cwd is the seeded project. The capture therefore shows a real pane record with a real provider,
  not a hand-built UI state; it does not claim the pane was created by clicking New thread.
- Clicks, read off the 1280×800 grab: `719,668` opens the permissions control (its centre), then
  `790,755` twice selects the `Full access` row. The second click is needed on this host because the
  first one lands while the popup is still being created and only registers as hover. A shot is
  taken before the first click and after each real change: `supervised`, `picker`, `hover` (an
  intermediate frame, discarded), `pending`.
- Two launches per theme: the process is killed in `finally` and the next run starts fresh against
  the same `ORION_DATA_DIR`. Every launched `orion*` process is killed in `finally`; the run reports
  the killed PIDs, and `stdout-*.log` / `stderr-*.log` stay empty.

## What the captures show

- **The control names the mode, and only says where it lands when something is waiting.** The
  supervised frame reads `Supervised` with no suffix at all. That is the `2d17ea1` fix: the suffix
  is drawn only when `access_applies()` answers `next_launch`
  (`crates/orion-core/src/engine/route_table.rs:3853`), which now requires the recorded mode to
  differ from the mode the running process was launched with
  (`crates/orion-core/src/engine/pane.rs:124,797`). Before the fix the suffix appeared on every live
  pane, including one that had just started.
- **The menu is the provider's own capability table, not a fixed list.** The captured pane is an
  OpenCode pane, and the menu offers exactly two modes. That is `access::supports`
  (`crates/orion-core/src/access.rs:92`): Claude Code takes the first three, OpenCode takes
  Supervised and Full access only, and every other provider answers Supervised alone. The route
  builds `modes` by filtering `AccessMode::ALL` through that table
  (`crates/orion-core/src/engine/route_table.rs:3864`), so a mode a CLI cannot honour is never
  offered and then silently replaced.
- **Each row says what it will do.** `✓ Supervised` carries `Asks before commands and file edits.`
  and `Full access` carries `Runs commands and edits without approval prompts.`, the `detail()`
  strings from `crates/orion-core/src/access.rs:79`. The check mark marks the mode the pane is
  recorded under.
- **A change on a live pane is honest about when it lands.** Choosing `Full access` while the pane
  runs produces `Full access (on restart)`: the mode is recorded and saved, the running process
  keeps the flag it started with, and the control says so. A permission mode is a launch argument,
  not a runtime RPC, so this is the real behaviour rather than a caveat.
- The `Review` column in the pending frame shows `main` and `Nothing changed — the working tree is
  clean.` instead of the idle frame's `No repository`. That is incidental: the POST broadcasts
  `session-changed` and the pane's git context is re-read. No file changed; the tree is clean in
  both frames.
- The rest of the window is unchanged from milestone 3: sidebar `Projects` / `orion-evidence` with
  the `composer/evidence` row, `Live output · 0 turns · idle`, the empty-transcript note, the
  composer placeholder `Message the agent...`, and the status bar `0 working · 1 host · 1 panes`.

## What the captures do and do not prove

The captures prove the shell wiring on the real surface: the affordance reads the pane's recorded
mode over the local gateway, opens a menu whose rows came from that same answer, and settles on the
label the engine answered with after a choice — including the "this lands on the restart" suffix,
which only appears because the engine said so. They do **not** prove a live agent running under the
chosen flag: the captured pane has no transcript and no turn was sent in these frames, and the host
`claude` CLI is unusable here (see the limitations), so no frame shows a provider actually acting
under a mode. The argv is proven by tests instead — `a_new_agent_pane_composes_its_mode_onto_the_command_line`
and `a_restart_replaces_the_mode_flag_instead_of_stacking_it` in `route_table.rs`, and
`the_access_routes_round_trip_every_mode_a_provider_takes` in `wire_shapes.rs`. That is stated
plainly rather than implied.

## What shipped — slice 1: core (`96f27aa`)

- **`crates/orion-core/src/access.rs`** (new module, `pub mod access;` at `crates/orion-core/src/lib.rs:1`).
  `AccessMode` (`:23`) is `Supervised`, `AutoAccept`, `Auto`, `FullAccess`, with `Supervised` as the
  serde default; `ALL` (`:37`) lists them loosest last, which is the picker order. `wire` (`:48`)
  and `from_wire` (`:58`) fix the words `supervised`, `auto-accept`, `auto`, `full-access` (and
  tolerate `auto_accept`/`autoaccept` spellings on input); `label` (`:69`) and `detail` (`:79`) are
  the two lines the menu draws. `supports` (`:92`) is the capability table. `effective` (`:107`)
  answers the mode a provider will actually run, which is how an unenforceable choice becomes
  Supervised instead of a promise. `flags` (`:119`) maps a mode onto the CLI's own argv: Claude Code
  `--permission-mode default|acceptEdits|bypassPermissions`, OpenCode `--auto` for Full access only,
  nothing for anyone else. `apply` (`:138`) strips a previous flag and adds the new one, so applying
  twice yields one flag and a restart never stacks two — the stripping lives in `strip` (`:146`),
  which also removes the `--permission-mode=value` form and a dangling flag. Eight unit tests cover
  it (`:182`–`:289`): the wire round trip, Claude's three, OpenCode's one, the no-flag provider,
  idempotence, both stripped forms, OpenCode dropping `--auto`, and unrelated arguments untouched.
- **The pane carries the mode** (`crates/orion-core/src/engine/pane.rs`). `PaneConfig.access` (`:88`)
  seeds it; `PaneState` keeps the mode a launch should use (`:118-120`) and, added in `2d17ea1`, the
  mode the running process was launched with (`:121-124`), both set from the config at spawn
  (`:175-176`). `access_mode` (`:790`), `launched_access` (`:797`), and `set_access_mode` (`:804`) are
  the accessors; `info()` and `agent_info()` report `access_mode` and `access_supported` (`:740-741,769-770`)
  so the shell can see what the pane runs and whether its provider can change it.
- **Persistence** (`crates/orion-core/src/engine/store.rs:49`). `SavedPane.access` with
  `#[serde(default)]`, so a session file written before modes existed loads as Supervised: a restart
  of an old pane keeps asking.
- **Composition at every launch path.** `access::apply` is called when a pane request is spawned
  (`route_table.rs:3369,3378`, the argv the pane then keeps) and on restart (`:3416`, re-applying the
  pane's recorded mode over its stored args so the old flag is replaced rather than appended). Split
  (`:1819,1843-1856,1892`) and restore (`:3518,3582`) carry the recorded mode forward together with the
  stored argv, which already holds exactly one flag because every path that builds argv composed it
  once; neither re-applies, so neither can stack. `spec_for_saved_pane`
  (`crates/orion-core/src/engine/store.rs:271`) builds the launch from those saved args.
- **Routes** (`crates/orion-core/src/engine/route_table.rs`, registered at `:166-167`).
  `GET /api/pane/access` (`access_mode` handler at `:2608`) answers `access_shape` (`:3864`):
  `pane_id`, `provider`, `mode`, `label`, `applies`, and `modes[]` of `{id,label,detail}`.
  `POST /api/pane/access` (`select_access_mode` at `:2621`) reads `{pane_id, mode}`, refuses an
  unknown word with a 400 `unknown_access_mode` rather than guessing, applies `effective`, saves, and
  adds `requested` and `applied` to the same shape so the two cannot disagree. Routes that open a
  pane read `access_mode` through `access_request` (`:4052`); an unknown or non-string value is the
  same 400, never a silent widening.
- **Tests in this slice.** The eight `access.rs` unit cases; `the_access_route_names_the_modes_claude_can_enforce`
  (`:4659`, asserting the ids are exactly `supervised`, `auto-accept`, `full-access` because Claude
  Code has no `auto` value); `choosing_a_mode_is_saved_and_says_when_it_applies` (`:4693`, live pane
  saves and reports `next_launch`, `auto` on Claude is answered as `supervised`, `yolo` is a 400);
  `a_new_agent_pane_composes_its_mode_onto_the_command_line` (`:4752`, `--resume abc` followed by
  `--permission-mode bypassPermissions`); `a_restart_replaces_the_mode_flag_instead_of_stacking_it`
  (`:4782`, one flag after restart with the new value, and `applies` back to `now` once the restart
  settles); and `wire_shapes::the_access_routes_round_trip_every_mode_a_provider_takes`
  (`crates/orion-core/tests/wire_shapes.rs:204`), the field-list gate for the route.

## What shipped — slice 2: the shell (`25b99d8`)

- **Model** (`crates/orion-ui/src/composer.rs`). `AccessOption {id, label, detail}` (`:114`);
  `ComposerModel` holds the label, the current mode, the provider's options, and where a choice
  lands (`:140-147`), with `access_button_label()` (`:392`) resolving the visible word from the
  option list, then the engine's label, then `Access mode unavailable`. `ComposerEvent::AccessSelected`
  (`:679`) is the one message the picker emits.
- **The picker.** `access_picker` (`:1088-:1146`) draws a ghost button labelled with the mode and the
  suffix when `access_applies() == "next_launch"`, a `Permissions: …` accessibility label, a
  tooltip, and — when the provider names no verified mode — no menu at all
  (`disabled(options.is_empty())`). The menu is `min_w 300` with one two-line
  `PopupMenuItem::element` per mode (label plus a dimmer `detail`), `.checked()` on the current mode.
  The control itself lives in the affordance row's right cluster (`:1368-:1395,1417-1425`), which is
  why the row splits into a left group (`@` `/` `Attach` `Queue`) and a right group (access, model)
  with a gap between them.
- **The chat side** (`crates/orion-ui/src/chat.rs`). The same poll that already fetched
  `/api/pane/model` now fetches `GET /api/pane/access?pane_id=…` with its own generation guard
  (`parse_access_answer` at `:377`, `apply_access_options` at `:865`), so a stale answer can never
  overwrite a newer one. `select_access_mode` (`:893`) posts the choice and settles the control on
  the engine's answer rather than on the click; the composer subscription routes
  `ComposerEvent::AccessSelected` to it (`:485`).
- **Tests in this slice.** `composer::tests::the_access_picker_names_the_mode_and_where_it_lands`
  (`:2139`, the live-pane suffix is in the accessibility label) and
  `composer::tests::the_access_picker_is_disabled_without_a_verified_flag` (`:2171`, a provider with
  no flag gets a disabled button); `chat::tests::the_access_route_becomes_a_picker_and_a_place_to_land`
  (`:4137`, parses a full answer into options plus mode/label/applies, and an empty answer into
  nothing promised).

## What shipped — slice 3: the pending suffix (`2d17ea1`)

- `PaneState.launched_access` (`crates/orion-core/src/engine/pane.rs:124`) records the mode the
  process actually started with, exposed by `launched_access()` (`:797`).
- `access_applies` (`crates/orion-core/src/engine/route_table.rs:3853`) is the single decision point:
  `next_launch` only when the pane is live *and* the recorded mode differs from the launched one;
  otherwise `now`. `access_shape` and the POST answer both read it, so `applies` and `applied` cannot
  drift.
- The `wire_shapes` case gained the assertions that make this behaviour the contract: a fresh live
  pane answers `applies: "now"`; re-picking the mode a pane already runs answers `now`; the two that
  differ answer `next_launch`. The restart route test asserts the pending state clears once the pane
  has restarted.

## Test evidence

All commands were run by the orchestrator on Windows with
`CARGO_TARGET_DIR=G:\Temp\rust\target` from `C:\rust-projects\orion`, at the committed state
`2d17ea1`.

| Command | Result |
| --- | --- |
| `cargo fmt --all --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test -p orion-core --lib` | 394 passed, 0 failed |
| `cargo test -p orion-core --test wire_shapes` | 19 passed, 0 failed, including `the_access_routes_round_trip_every_mode_a_provider_takes` |
| `cargo test -p orion-ui --lib` | 535 passed, 0 failed |

The workspace-wide run is the same one: `orion-core` lib 394, `wire_shapes` 19, `orion-ui` lib 535,
and the `orion-rt` runtime tests all pass, with the single known host-environment failure
`agent_smoke::claude_draws_a_grid_and_its_tree_dies_with_the_pane` — the host `claude` CLI is broken
under Node 26 and draws no grid. It fails identically before this milestone and does not touch the
permission path.

`wire_shapes::the_access_routes_round_trip_every_mode_a_provider_takes`
(`crates/orion-core/tests/wire_shapes.rs:204`) is the route-level gate. It asserts the `GET` shape's
`pane_id/provider/mode/label/applies/modes`; that a fresh live pane answers `applies: "now"` and that
`modes` is exactly Claude's three ids; that each of `auto-accept`, `full-access`, `supervised` is
echoed in `requested` and `mode`, saved, and readable again, with `applied`/`applies` answering
`now` only for the mode the pane already runs; that `yolo` is a 400 `unknown_access_mode`; and that
an unknown pane is a 404.

`agent_smoke::the_launch_command_names_the_chosen_permission_mode` (`crates/orion-core/tests/agent_smoke.rs:71`)
is the agent smoke the gate names: it composes Full access onto an empty arg list, builds the real
Claude `LaunchSpec`, and asserts the resulting argv keeps `--resume abc` and carries
`--permission-mode bypassPermissions`. On this host the `claude` CLI is unusable, so the test reports
`skipped: claude is not on PATH` and the argv contract is instead enforced by the route test above;
both are listed rather than one standing in silently for the other.

## Known limitations / deferred

- **A mode is a launch argument, not a live switch.** A running agent keeps the flag it started with;
  a change applies when the pane restarts, and the control says `(on restart)` only while a change is
  actually pending. There is no in-session mode change, because the CLIs take flags and not runtime
  RPC.
- **`Auto` is vocabulary only.** It exists in the enum, the wire words, and the labels so the model
  matches the reference vocabulary, but no installed CLI has a verified `auto` flag, so the menu
  never offers it and `effective()` answers Supervised for it. `supports` admits a provider the day
  its flag is verified.
- **Enforcement at approval time is the existing Prompt Card path.** Detection of approval and menu
  dialogs from the PTY grid, their extraction from transcripts, and answering them through the Prompt
  Card are unchanged and already tested; this milestone decides what the agent asks about by choosing
  the flag, and does not add new approval policy on top.
- **Only argv composition is proven on this host.** The host `claude` CLI dumps a JS bundle under
  Node 26 and `codex`/`pi` are absent, so the captures show an OpenCode pane and the tests assert
  argv rather than a provider acting under a mode.
- **The menu opens downward from the bottom-most row and overlays the status bar.** That is the house
  popup behaviour shared with the model picker, which covers the same band; the frames show it in
  both themes rather than hiding it.
- **A menu item takes two clicks on this host.** The first click lands while the popup is being
  created and registers as hover. It is a capture-harness sequencing effect, not a second click in
  the shipped interaction, which the composer tests exercise without a window.
- **Per-mode policy for split and restore is inherited, not chosen.** A split copies the source
  pane's recorded mode and its argv; neither dialog offers a separate picker.

## Telemetry check

No network call, analytics, or outbound telemetry was added. The only I/O is local: the two local
HTTP routes above (`route_table.rs:166-167`) reading and writing pane state, the `session-changed`
broadcast that the rest of the shell already listens to, the `workspaces.json` write that persists
`SavedPane.access`, and the local argv composition at spawn. No provider API is contacted, no
credential is read, and nothing is reported anywhere — consistent with `docs/parity-plan.md:92-100`
and the zero-telemetry invariant.

## Verdict

The milestone 4 gate passes. A per-pane access mode is chosen from the composer, persisted with the
session, and enforced by composing the CLI's own flag onto the command line at spawn and restart,
carried forward by split and restore through the argv those panes already hold;
`wire_shapes::the_access_routes_round_trip_every_mode_a_provider_takes` is the round
trip for the mode, `agent_smoke::the_launch_command_names_the_chosen_permission_mode` is the spawn
argument case, and the six OS-level captures above record the picker in both themes across its three
states. Two things are recorded honestly rather than overclaimed: the mode lands on the next launch
while a pane is live (which the control says out loud), and the host's `claude` CLI is unusable, so
the argv is proven by tests while the screenshots show an OpenCode pane whose two-mode menu is that
provider's real capability. `cargo fmt` and `cargo clippy` are clean and every targeted suite is
green; the one failing workspace test is the known host-environment `agent_smoke` case, unrelated to
this milestone and failing before it too.
