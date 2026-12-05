# Composer — attachments, pickers, and a queue/steer ledger (2026-12-05)

Milestone 3 of `docs/parity-plan.md` (gate wording at `docs/parity-plan.md:51`). The engine work is
on `feat/composer-core`, merged at `cb18ab7` (slice commits `2de36c3` the ledger, `a615a7d` the
message and queue routes, `58603a3` the command catalog and the mention search, `5ea7534` the
conversation ledger), with a self-deadlock fix in `b3bc91c`. The shell work is on `feat/composer-ui`,
merged at `d6aef4a` (`70b1ec5` chips, delivery choice, wire send, and the queue panel; `58db31c` the
`@` and `/` pickers), and one follow-up fix landed on `main` at `1dfd1f4`: a restored queue with
nothing in it is not held. The gate asks for three things: `orion-ui` composer tests for
attach/draft/send, a wire case for attachment metadata, and this document plus captures under
`docs/visual/screenshots/`.

## Captures

| File | Window | Theme | Pane | Shows | Sampled colours | Mean | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `screenshots/2026-12-05-composer-idle-dark.png` | 1280×800 | dark | OpenCode | empty composer: no chip shelf, placeholder `Message the agent...`, the affordance row `@` `/` `Attach` `Queue`, `Access mode unavailable`, the model label right-aligned; no queue banner | 211 | 34.2 | pass |
| `screenshots/2026-12-05-composer-mention-dark.png` | 1280×800 | dark | OpenCode | the `@` menu open above the box: a thread, a project, two models, then files and folders from the seeded project | 210 | 34.2 | pass |
| `screenshots/2026-12-05-composer-chipped-dark.png` | 1280×800 | dark | OpenCode | one chip `src/composer.rs ×` on the shelf above the box, the draft reading `@composer.rs`, the send control now present | 251 | 34.9 | pass |
| `screenshots/2026-12-05-composer-commands-dark.png` | 1280×800 | dark | OpenCode | the `/` menu open with the provider's one command row, `/model` | 241 | 34.5 | pass |
| `screenshots/2026-12-05-composer-idle-light.png` | 1280×800 | light | OpenCode | the same empty composer in the light theme | 209 | 250.7 | pass |
| `screenshots/2026-12-05-composer-mention-light.png` | 1280×800 | light | OpenCode | the `@` menu: `@composer/evidence`, `@orion-evidence`, `@Claude Sonnet 4.5 (Anthropic)`, `@GPT-5 (OpenAI)`, `@Cargo.toml`, `@README.md`, `@src/chat.rs`, `@src/composer.rs`, `@docs/notes.md`, `@docs`, `@src` | 243 | 249.5 | pass |
| `screenshots/2026-12-05-composer-chipped-light.png` | 1280×800 | light | OpenCode | the chip `src/composer.rs ×` and the draft `@composer.rs` in the light theme | 221 | 250.2 | pass |
| `screenshots/2026-12-05-composer-commands-light.png` | 1280×800 | light | OpenCode | the `/` menu with `/model` in the light theme | 233 | 250.2 | pass |

All eight PNGs read back at exactly 1280×800 (35,175–42,371 bytes). Counts are distinct sampled
colours from a System.Drawing pass over every 6th pixel, so every frame is non-uniform and not blank.
The dark and light frames are two launches against the same seeded data directory; the same clicks
were replayed in each, so the two themes show the same four moments.

## Capture setup (real window, seeded store, per-theme launch)

- Binary: `G:\Temp\rust\target\debug\orion-ui.exe` on this host, rebuilt from merged `main` after
  `1dfd1f4` (`cargo build -p orion-ui`, exit 0). The runtime `orion.exe` and `orion-rt.exe` sit beside
  it in the same target directory.
- Script: `G:\Temp\tmp\opencode\evidcomposer\capture.ps1` (outside the workspace), the same real-window
  approach as `G:\Temp\tmp\opencode\evidprovs\capture.ps1`: `Start-Process`, then
  `SetWindowPos(…, SWP_NOZORDER)` to a 1296×808 outer frame so the **client area is exactly 1280×800`,
  `ShowWindow`/`BringWindowToTop`/`SetForegroundWindow`, real cursor clicks, then
  `Graphics.CopyFromScreen` over the client rectangle only. `MoveWindow` was tried first and is ignored
  by this shell (it re-applies its saved `windowBounds`), so the size is set with `SetWindowPos`.
- The script kills the Windows input flyout (`TextInputHost`, the `Search apps... / Apps / Clipboard /
  Tab` panel) once after taking the foreground, and never between a click and its shot — killing it
  after a click hands focus back and closes the menu the click opened.
- Isolation: `ORION_DATA_DIR=G:\Temp\tmp\opencode\evidcomposer\data`,
  `ORION_RUNTIME_SESSION=evidcomposer`, `GPUI_DISABLE_DIRECT_COMPOSITION=1`, `RUST_LOG=warn`.
- **The record set and the files are seeded, not clicked.** `G:\Temp\tmp\opencode\evidcomposer\seed.ps1`
  takes the theme as its argument, builds a real project directory with `README.md`, `Cargo.toml`,
  `src\composer.rs`, `src\chat.rs`, `docs\notes.md`, runs `git init` and one commit, then writes
  `workspaces.json` with project `project-evid-composer` (`orion-evidence`), thread and workspace id
  `ws-evid-composer`, tab `tab-evid-composer`, and one `opencode` pane `pane-evid-composer` whose cwd is
  the project. The `@` rows in the captures are therefore real files on disk and real thread/project
  records in the store, but the capture does not claim the New-thread modal was clicked or that the
  files were created through the UI.
- Clicks, read off the 1280×800 grab: `350,665` opens `@`; `400,703` selects the `@src/composer.rs`
  row; `401,665` opens `/`. A shot is taken before the first click and after each one. The first click
  on a freshly opened popup is swallowed while the popup is being created, which is why the item click
  is issued at the row rather than at the button.
- Two launches per theme: the process is killed in `finally` and the next run starts fresh against the
  same `ORION_DATA_DIR`. The light run is a second launch of the same binary with a re-seeded
  `preferences.json` theme.
- Every launched `orion*` process is killed in `finally`; the run reports the killed PIDs, and
  `stdout-*.log` / `stderr-*.log` stay empty.

## What the captures show

- **The shelf is empty until there is something on it.** The idle frame has no chip row: the box sits
  directly on the affordance row. That is the `Option` return of `Composer::render_chips`
  (`crates/orion-ui/src/composer.rs:1278`), which draws nothing when `ComposerModel::attachments()` is
  empty (`:188`).
- **`@` reads real sources, not a fixed token.** The menu lists a thread (`@composer/evidence`), a
  project (`@orion-evidence`), the two models the provider catalog names for this pane, then the files
  and folders of the seeded project (`@Cargo.toml`, `@README.md`, `@src/chat.rs`, `@src/composer.rs`,
  `@docs/notes.md`, `@docs`, `@src`). Every row comes from `GET /api/workspace/mentions`, which
  searches the pane's project directory and joins the durable thread, project, and model records
  (`crates/orion-core/src/engine/route_table.rs:2795`).
- **Choosing a file makes a chip, not an upload.** The chipped frame shows the pill `src/composer.rs ×`
  above the box and the draft text `@composer.rs`; the same frame shows the send control that an empty
  draft does not have. The chip is an `Attachment` whose `path` is the local path
  (`crates/orion-core/src/engine/composer.rs:63`); the file is never read, copied, or sent. A thread,
  project, or model row adds a reference chip (`id` set, no path) and no text.
- **`/` lists the provider's own commands.** With the OpenCode pane the menu offers exactly `/model`,
  because the catalog for that provider names only the model action
  (`crates/orion-core/src/providers.rs:72,93`; the wire test asserts the same first command). A
  provider with no catalog gets the plain `/` token.
- **No queue banner on an idle pane with an empty queue.** The frames were taken after `1dfd1f4`; the
  first capture batch, taken before it, showed a spurious `Queue paused · Resume to keep sending`
  banner over the box on every restored pane.
- The rest of the window is unchanged from milestone 2: sidebar `Projects` / `orion-evidence` with the
  `composer/evidence` thread row, tab `composer/evidence`, `Live output · 0 turns · idle`, the Review
  column reading `Nothing changed — the working tree is clean.`, and the status bar
  `● 0 working · 1 host · 1 panes`. The model label reads
  `Claude Sonnet 4.5 (Anthropic) (default)` and `Access mode unavailable` is the milestone-4
  placeholder, unchanged by this slice.

## What the captures do and do not prove

The captures prove the shell wiring on the real surface: the `@` and `/` affordances open menus whose
rows came over the local gateway, and selecting a file row puts a path chip on the shelf and a token in
the draft. They do **not** prove a live turn: no message was sent to the agent in these frames (the
stub pane has no transcript), so the queue panel, the "Send now" / "Remove" / "Resume" controls, and
the chip row under a sent user turn are shown here by their tests, not by a screenshot. That is stated
plainly rather than implied: the queue was exercised through the route tests and the `orion-ui` model
tests listed below, and the sent-turn chip row through `chat_entities` and `chat_model` tests.

## What shipped — slice 1: core (`cb18ab7`)

- **`engine/composer.rs`** (`crates/orion-core/src/engine/composer.rs`). `AttachmentKind`
  (`:30`, lowercase wire spelling) covers `file`, `folder`, `thread`, `project`, `model`;
  `Attachment {kind, path, id, label}` (`:63`) is a reference, never file bytes. `Delivery` (`:79`) is
  `queue` or `steer`. `SentMessage {id, text, prompt, attachments, ts, delivery}` (`:88`) and
  `QueuedMessage {id, text, attachments, ts}` (`:102`) are the ledger rows. `validate` (`:146`) caps
  text and chips, requires a real path for a path chip (file vs folder checked), fills a missing label
  from the path, and refuses an empty message with no path chip; `expand_prompt` (`:221`) writes the
  trimmed text, a blank line, then the path chips only — a thread/project/model chip is metadata and
  never becomes prompt text.
- **The pane ledger** (`crates/orion-core/src/engine/pane.rs`). `sent_messages` (`:539`),
  `enqueue` (`:544`), `queued` (`:549`), `queue_paused` (`:554`), `pause_queue` (`:559`),
  `resume_queue` (`:564`), `remove_queued` (`:569`), `flush_queued` (`:599`: one follow-up starts only
  when the queue is neither held nor empty), `restore_ledger` (`:634`). An interrupt holds the queue
  (`:433-437`), a pane exit holds it (`engine.rs:372-376`), and a finished turn is the flush hook
  (`engine.rs:348-370`, which also broadcasts `queue-changed`, `sent-changed`, and the new
  `pane-status`). Restore holds a non-empty queue only (`pane.rs:642`, the `1dfd1f4` fix), so a restart
  never dispatches work the user has not resumed and an empty queue never shows a pause banner.
- **Routes** (`crates/orion-core/src/engine/route_table.rs`, registered at `:165-170,174,183`).
  `POST /api/pane/message` (`:2593`) validates, expands, writes the prompt to the PTY, records the
  ledger row, and queues instead when `delivery: queue` and the pane is `Working` or `Blocked`;
  `GET /api/pane/queue` (`:2651`); `POST /api/pane/queue/resume` (`:2661`);
  `POST /api/pane/queue/send` (`:2675`); `POST /api/pane/queue/edit` (`:2700`);
  `POST /api/pane/queue/remove` (`:2732`); `GET /api/pane/commands` (`:2750`);
  `GET /api/workspace/mentions` (`:2795`, with `q` and `limit`). The conversation answer now carries
  `sent` (`:2422,2431`).
- **Command catalog.** `CommandAction` and `ProviderCommand` in `crates/orion-core/src/providers.rs`
  (`:72,93`), with the Claude Code catalog at `:141`; the route serves the pane's provider catalog
  plus Orion's own model action, and an empty list for a shell pane or an unknown pane.
- **Tests** in this slice: `engine::composer` validate/expand cases, the `engine::pane` ledger cases
  including `a_restored_ledger_holds_only_a_queue_with_work_in_it`, the route cases
  `mentions_cover_files_folders_threads_and_models` (`route_table.rs:5374`),
  `queue_edit_and_remove_change_the_queue` and the send/queue cases around `:5107-5320`, and
  `wire_shapes::composer_routes_keep_the_client_fields` (`crates/orion-core/tests/wire_shapes.rs:1841`).

## What shipped — slice 2: the shell (`d6aef4a`)

- **Model.** `ComposerModel` carries `attachments` and `delivery` (`composer.rs:115,135`): `attach`
  de-duplicates by path/kind (`:193`), `remove_attachment`, `clear_attachments`, `toggle_delivery`
  (`:234`), and `begin_send_request` (`:419`) returns text, chips, and delivery together, so a send
  POSTs one consistent body. An empty draft with a chip is sendable (`:267`).
- **Wire send.** `Composer::attach_wire` (`:636`) hands the composer the runtime and pane id;
  `deliber` posts `POST /api/pane/message` with `{pane_id, text, attachments, delivery}` (`:833`) and
  falls back to `PaneSeam::submit` only when no wire is attached, which keeps the widget tests
  UI-only. `message_result` (`:563`) maps the route's error body to the sentence the box shows.
- **Attach.** `pick_attachments` (`:667`) opens the platform picker for files and folders
  (`PathPromptOptions`), `add_paths` (`:644`) turns returned paths into chips, `Ctrl+V` reads
  `ClipboardString` text or `ExternalPaths`, and `on_drop::<ExternalPaths>` (`:1544`) handles a drop on
  the composer column. Nothing is copied: the chip is the path.
- **Chips and affordances.** `render_chips` (`:1278`) draws the shelf, one pill per chip with a remove
  control; `render_affordances` (`:1117`) draws `@`, `/`, `Attach`, the delivery toggle (label and
  tooltip name both actions), the access placeholder, and the model button. `mention_menu` (`:993`)
  and `command_menu` (`:1039`) are dropdowns over `set_mention_options` / `set_command_options`;
  `choose_mention` (`:1085`) adds the chip and the token.
- **The chat side.** `chat_entities.rs` parses `ConversationResponse.sent` (`:18`) and
  `QueueResponse {paused, queue, message}` (`:47`); `attachments_for_turn` (`:77`) joins a user turn to
  its ledger row by the expanded prompt text. `chat_model.rs` keeps `sent` (`:42`) with `sent()`
  (`:87`) and `attachment_row` (`:92`). `chat.rs` draws the chip row under a user turn
  (`render_chip_row` at `:1628`, joined by `turn_text` at `:1472`), and `render_queue` (`:1487`)
  draws the follow-up panel above the box with `Send now`, `Remove`, and the `Resume` banner when the
  queue is held; `queue_post` (`:1601`) posts `/api/pane/queue/{send,remove,resume}` and re-reads.
  The same poll fetches `/api/pane/commands` and `/api/workspace/mentions` and feeds both pickers
  (`parse_mentions` at `:369`, `parse_commands` at `:402`).
- **Tests** in this slice: the `composer.rs` model tests
  `a_chip_alone_is_a_sendable_message`, `one_path_is_attached_only_once`,
  `chips_can_be_removed_and_cleared`, `delivery_starts_queued_and_toggles`,
  `a_send_request_carries_the_text_chips_and_delivery`,
  `reset_clears_chips_and_restores_queue_delivery`, plus the existing draft/send/stop/retry and
  affordance cases; `chat_entities::tests::the_conversation_carries_the_sent_ledger`,
  `a_user_turn_finds_its_chips_by_prompt`, `a_chip_less_message_is_not_a_chip_row`,
  `the_queue_wire_parses_rows_and_the_held_banner`; and
  `chat::tests::the_mention_and_command_routes_become_picker_options`.

## Test evidence

All commands were run by the orchestrator on Windows with
`CARGO_TARGET_DIR=G:\Temp\rust\target` from `C:\rust-projects\orion`.

| Command | Result |
| --- | --- |
| `cargo fmt --all --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test -p orion-core --lib` | 382 passed, 0 failed |
| `cargo test -p orion-core --test wire_shapes` | 18 passed, 0 failed, including `composer_routes_keep_the_client_fields` |
| `cargo test -p orion-ui --lib` | 532 passed, 0 failed |
| `cargo test --workspace` (all targets) | every target green except `agent_smoke::claude_draws_a_grid_and_its_tree_dies_with_the_pane` (3 passed, 1 failed) |

The workspace run is the same one: `orion-core` lib 382, `wire_shapes` 18, `orion-ui` lib 532, and the
seven `orion-rt` runtime tests all pass; the single failure is
`agent_smoke::claude_draws_a_grid_and_its_tree_dies_with_the_pane`, the known host-environment case
(the host `claude` CLI is broken under Node 26 and draws no grid). It fails identically at `cb18ab7`
and at `58db31c`, before any capture, and it does not touch the composer.

`composer_routes_keep_the_client_fields` (`crates/orion-core/tests/wire_shapes.rs:1841`) is the
route-level gate for attachment metadata: it asserts `GET /api/pane/commands` answers
`pane_id/provider/commands` with the model action first and an empty list for a shell pane; sends
`POST /api/pane/message` with a file chip and `delivery: steer` and asserts the answer's
`id/text/prompt/attachments/ts/delivery`, with `delivery == "steer"` and the chip's
`kind/path/label`; queues a second message and asserts the queued row's `id/text/attachments/ts`;
reads the queue; and searches `/api/workspace/mentions?pane_id=…&q=main`, asserting
`pane_id/query/mentions`.

## Known limitations / deferred

- **Image attachments are deferred.** A clipboard image has no path on this host, so only text and
  `ExternalPaths` are handled; the composer does not accept an image chip.
- **Chips are text plus a shelf, not inline tokens.** The draft shows `@composer.rs` and the shelf
  shows the chip; deleting the token does not remove the chip, and the two are joined only when a
  message is sent. Inline textarea tokens are deferred.
- **`@` and `/` are pickers, not typed triggers.** Typing `@` or `/` does not open the menu; the
  affordance buttons do. There is no fuzzy filter inside the menu and no keyboard traversal beyond
  the popup's own.
- **The queue can be edited over the wire but not from the panel.** `POST /api/pane/queue/edit`
  exists and is tested; the panel offers `Send now`, `Remove`, and `Resume` only.
- **Prompt recall and prompt stash are not implemented.** The draft is one message; there is no
  history recall or scratch stash.
- **A sent message's chips are joined by prompt text.** `attachments_for_turn` matches the expanded
  prompt; two identical prompts on the same pane would resolve to the first ledger row.
- **The mention search is a bounded local scan.** It lists the pane's project directory up to the
  route's file limit plus durable records, not a repository-wide index; a very large tree truncates.
- **The queue is in memory.** The ledger is saved and restored with the session (`restore_ledger`),
  but a daemon crash between writes loses the unsaved tail.

## Telemetry check

No network call, analytics, or outbound telemetry was added. The only I/O is local: the eight local
HTTP routes above (`route_table.rs:165-183`), local file-system existence checks for path chips
(`composer.rs:172`), the local PTY write that delivers a prompt, and the shell's reads of those routes
over the same loopback/Tailscale gateway the rest of the shell uses. The `@` menu reads local
directories; the `/` menu reads the static catalog in `providers.rs`. No provider API is contacted, no
credential is read, and nothing is reported anywhere — consistent with `docs/parity-plan.md:67-75` and
the zero-telemetry invariant.

## Verdict

The milestone 3 gate passes on the real surface. The `orion-ui` composer tests cover attach, the
draft, send, retry, stop, chips, delivery, and the pickers; `wire_shapes::composer_routes_keep_the_client_fields`
is the route-level case for attachment metadata, asserting a file chip's `kind/path/label` in the send
answer and in the queue; and the eight OS-level captures above show the empty shelf, the `@` menu over
real files, the chip that a choice produces, and the `/` menu in both themes. The queue panel and the
sent-turn chip row are proven by tests and the wire case, not by a live turn in these frames — recorded
plainly here rather than overclaimed. `cargo fmt` and `cargo clippy` are clean; the one failing
workspace test is the known host-environment `agent_smoke::claude_draws_a_grid_and_its_tree_dies_with_the_pane`
(the host `claude` CLI is broken under Node 26), unrelated to this milestone and failing at `cb18ab7`
before it too.
