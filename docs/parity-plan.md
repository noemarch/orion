# Orion ↔ t3code parity plan

This plan maps the behaviour described by the t3code documentation pinned at commit
`fc65ae038080ae989b74f6c2a0b5b66f3d18e049`, vendored read-only under `docs/reference/t3code/`,
onto the Orion codebase. Orion reimplements the behaviour in Rust against its own engine and
GPUI shell; it does not copy t3code source, adopt its protocol, or match its deployment model.
Product telemetry is excluded permanently and appears here only as a constraint.

## Status

Step 0 (runtime discovery, crash-safe session lock, and the startup banner) is done on branch
`feat/runtime-discovery` — see `crates/orion-core/src/runtime/lock.rs`, `runtime/transport.rs`,
and `runtime_notice` in `crates/orion-ui/src/app.rs:277-286`.

Milestone 1 (providers) is merged into `main` at `f1fc8f1` and its gate passed — see
`crates/orion-core/src/providers.rs`, the `GET`/`POST /api/pane/model` routes in
`crates/orion-core/src/engine/route_table.rs:157-158,2188-2273`, the picker in
`crates/orion-ui/src/composer.rs:680-724` and `crates/orion-ui/src/chat.rs:321-356,627-681`, and
`docs/visual/2026-12-03-providers-evidence.md`.

Milestone 2 (threads) is merged into `main` at `bb1fdeb` and its gate passed — see
`crates/orion-core/src/engine/thread.rs`, the `GET /api/projects`, `GET /api/threads`, and
`POST /api/thread/create` routes in `crates/orion-core/src/engine/route_table.rs:143-145`, the
project-grouped rows in `crates/orion-ui/src/sidebar.rs:434-483`, and
`docs/visual/2026-12-03-threads-evidence.md`.

Milestone 3 (composer) is merged into `main` at `d6aef4a` on top of the core merge `cb18ab7` (plus
`1dfd1f4`, which stopped an empty restored queue from showing a pause banner), and its gate passed —
see `crates/orion-core/src/engine/composer.rs` (chips, delivery, prompt expansion), the ledger in
`crates/orion-core/src/engine/pane.rs:539-642`, the composer routes in
`crates/orion-core/src/engine/route_table.rs:165-183,2593-2900`, the composer and its pickers in
`crates/orion-ui/src/composer.rs`, the chip row and queue panel in `crates/orion-ui/src/chat.rs`, and
`docs/visual/2026-12-05-composer-evidence.md`.

Milestone 4 (permission modes) is merged into `main` at `671f63a` on top of the engine slice
`96f27aa` and the shell slice `25b99d8`, with a follow-up fix on `main` at `2d17ea1` (a live pane
reports `now` until a recorded mode actually differs from the one it was launched with), and its gate
passed — see `crates/orion-core/src/access.rs` (the vocabulary, the per-provider capability table,
and the flag composition), the mode on `PaneConfig`/`PaneState`/`SavedPane` in
`crates/orion-core/src/engine/pane.rs` and `engine/store.rs:45-50`, the `GET`/`POST /api/pane/access`
routes in `crates/orion-core/src/engine/route_table.rs:166-167,2608-2650,3853-3890`, the composer
picker in `crates/orion-ui/src/composer.rs:1088-1146`, the poll in `crates/orion-ui/src/chat.rs:377,485,865,893`,
and `docs/visual/2026-12-05-permission-modes-evidence.md`. Milestone 5 (terminal history) is
implemented on `feat/terminal-history` and merged into `main` at `b5d4500`: a shared retention module (`crates/orion-core/src/history.rs`,
5,000 rows / 8 MiB), bounded plain-text history files for both the runtime daemon's terminals and the
engine's panes, a 5 s flush in the daemon, restore seeding plus an attach preamble in the engine, and
`orion-rt read`/`attach` answers for a terminal whose process has ended. Its gate is recorded in
`docs/visual/2026-12-06-terminal-history-evidence.md`. Milestone 6 (source control) is implemented on
`feat/source-control` and merged into `main` at `c00f648`: bounded read-only commit history and branch
comparison in the engine, a normalized `gh pr view` read, and the Source Control column's history,
compare, and PR sections, with a commit range opening in the Review column. Its gate is recorded in
`docs/visual/2026-12-07-source-control-evidence.md`. Milestone 7 (settings) is merged into `main` at
`03d1ec9`: project-scoped overrides that inherit over the environment settings, a scope selector in
the Settings modal, and a rebindable sidebar-search shortcut saved in the preferences document. Its
gate is recorded in `docs/visual/2026-12-07-settings-evidence.md`. Milestone 8 (usage) is merged into
`main` at `da531e7`: local token/quota counters accumulated on the already-bound transcript readers
(Codex quota windows from the last `token_count`, Claude/OpenCode session token totals labeled not
quota, OpenCode cost only from the bound session's persisted row), served read-only by
`GET /api/pane/usage` and shown in a self-labeling footer with an honest unavailable fallback. Its
gate is recorded in `docs/visual/2026-12-07-usage-evidence.md`. Milestone 9 (background service
and updates) is merged into `main` at `d88a8f7`: `orion service install|status|uninstall` registers
the runtime daemon as a hidden per-user logon scheduled task, `orion daemon --session` selects the
runtime session, and the Settings About page gains a manual opt-in Check for updates (one GitHub
release request per click, GET cache-only, no auto-download or replacement by ADR). Its gate is
recorded in `docs/visual/2026-12-09-background-service-evidence.md`. All milestones 1-9 are done.
Item 10a (remote-access foundation hardening) is done on branch
`item-10a-device-foundation` (backend enforcement at `f4f134a`, the Settings Devices page at
`5eace82`): `watch` device tokens are enforced read-only at the gateway/engine (403 on
mutations, Observe-locked WebSocket), `drive` and the owner token keep full access, health reports
the caller's role, and `last_seen_at` advances on device auth; its gate is recorded in
`docs/visual/2026-12-12-item10a-devices-evidence.md`. Item 10b (MCP read-only MVP) is done on branch
`item-10b-mcp-readonly`: a stateless, hand-rolled MCP JSON-RPC 2.0 endpoint at `POST /mcp` on the
`orion serve` gateway (Streamable-HTTP transport, POST only — `GET /mcp` answers 405, no
`Mcp-Session-Id` is required), authenticated by the Item 10a device-token bearer gate (owner token =
drive, device token = its stored role, gate-off/no-token = local drive; BYO credentials on the host,
no OAuth). Six read-only tools (`readOnlyHint`, no write tools in this slice, even for drive/owner)
ride the existing engine GET routes via `Engine::http_as` as the resolved caller; its gate is recorded
in `docs/visual/2026-12-12-item10b-mcp-readonly-evidence.md`. Item 10c (MCP write operations) is
done: three core agent-control tools (`orion_send_prompt`, `orion_start_agent`, `orion_stop_agent`)
join the same `POST /mcp` endpoint over the existing engine POST routes — no create-workspace or
close-pane tool, and no other writes. Writes are drive/owner only (a `watch` caller is refused at
the MCP layer before the engine runs; the engine's 10a enforcement would 403 besides), and the
destructive `orion_stop_agent` refuses without `"confirm": true` (`-32602`, engine not called) and
is annotated `destructiveHint=true`; its gate is recorded in
`docs/visual/2026-12-12-item10c-mcp-writes-evidence.md`. Item 10e (image attachment pipeline) is
done: Ctrl+V clipboard images are saved once as local files under the app data attachments
directory and attached as normal file chips (same path-backed send path, no new wire kind, no
upload/telemetry); its gate is recorded in `docs/visual/2026-12-12-item10e-image-attachments-evidence.md`.
Item 10f (SnapShots) is done as a Windows-focused-window screenshot-only MVP: with the Snapshots setting on, a dedicated STA trigger thread watches for the both-Shift edge (GetAsyncKeyState, ~25 ms poll, re-arm after a release), captures the foreground window to a PNG on that thread, hands the bytes to the app via a channel, saves them once under the app data attachments dir with the deterministic content id (image_content_id), and attaches a chip labeled Snapshot to the main chat pane's composer (split-pane focused-pane selection is not implemented in this MVP); the capture route is windows-sys GetForegroundWindow plus BitBlt/GetDIBits to a memory DC with a pure encode_png(rgba, w, h) seam, and the windows-capture 1.5 / image 0.25 deps are declared for the crate. Accessibility/app text, title, region capture, multi-monitor selection UI, sound/flash/animation, a customizable shortcut, a countdown, and auto-send stay deferred, as do guest links, voice, browser import, and in-memory image drop; the attachments dir is not pruned (same known limit as 10e).

Item 10g (Local Whisper Dictation) is done as a Windows-focused-WASAPI+Whisper-rs dictation MVP: with the Voice setting on (default off, persisted), a dedicated STA thread polls WASAPI for audio chunks (CoInitializeEx, IAudioClient/IAudioCaptureClient, shared-mode capture, 60s hard auto-stop), downmixes to mono 16kHz f32 via `downmix_to_mono()` + `resample_linear()` + `pcm16_to_f32()`, transcribes locally with Whisper-rs (ggml/GGUF model, CPU-only), appends detected text to the draft with spacing rule, and saves the model under `<default_data_dir>/models/` (not `~/.local/share`). Downloads to `.part` then rename with ggml/GGUF magic + 1 MiB minimum size validation; voiceEnabled defaults false; explicit Send only, never auto-send; off by default. No outbound calls, no telemetry, no upload; local model files only.

## Map

| # | Target | t3code doc | Orion modules / files (current) | What exists | What is missing |
|---|--------|-----------|--------------------------------|-------------|-----------------|
| 1 | Providers: pluggable agent providers driving signed-in CLIs; change model mid-thread | `docs/reference/t3code/internals/03_providers.md`, `docs/reference/t3code/user/providers-claude.md` | `crates/orion-core/src/providers.rs`, `crates/orion-core/src/engine/pane.rs` (`PaneState.selected_model`), `crates/orion-core/src/engine/route_table.rs` (`/api/pane/model`), `crates/orion-ui/src/composer.rs` (model picker) | DONE (merged at `f1fc8f1`): static per-provider model catalogs (Claude Code / Codex / OpenCode / Pi; no network), pane-level model selection that outranks the CLI's reported model, `GET`/`POST /api/pane/model`, in-place `/model` switch for Claude Code and `--model` on restart for the rest, composer dropdown picker. | Deferred: selection persistence across daemon restarts, Pi's paired `--provider` flag, sign-in/account state, custom model entries. |
| 2 | **Threads and sidebar** — threads per project, optional git worktree | `docs/reference/t3code/user/thread-sidebar.md` | `crates/orion-core/src/engine/thread.rs:1-69`, `crates/orion-core/src/engine/store.rs:61-98`, `crates/orion-core/src/engine/route_table.rs:143-145,628-886`, `crates/orion-core/src/engine/session.rs:262-279,345-360,432-482`, `crates/orion-core/src/engine/worktree.rs:79-140`, `crates/orion-ui/src/sidebar.rs:144-199,434-483,1210-1330,1851-1878,1905-1907,2220-2234`, `crates/orion-ui/src/new_workspace.rs:104-112,417-432,497-528,782-799` | DONE: Project and Thread records with UUIDs minted once, the thread id equal to its workspace id; `SavedProject` / `SavedThread` persisted in `workspaces.json` with `#[serde(default)]`, so an old file loads. `GET /api/projects`, `GET /api/threads[?project_id=]`, and `POST /api/thread/create` with exact-path project dedupe; worktree modes `none`, `new` (`git worktree add -b`, default branch `thread/<8hex>`), and `existing` (`git worktree add <path> <branch>`); the pane launches in the worktree when one is set. The session snapshot carries `worktree_path` and `git_branch` for thread panes, so the row's location line is live. Restore rebuilds projects/threads with stable ids and drops a project whose directory is gone, or a thread whose project, pane, or worktree is gone. The sidebar groups thread rows under their project (suppressing the thread's raw workspace row), click/Enter focuses the thread's pane, and a 5s poll fetches `/api/session` + `/api/threads`. The new-thread modal has a project picker, a worktree mode and branch field, primary `Open thread`, secondary `Open workspace`. | No thread lifecycle: no pin, active/settled/snoozed/archived sections, drag reorder, 5s undo, auto-settlement, or snooze wake. No settle-time worktree cleanup or `runOnSettle` hooks. No scratch/no-project threads, no moving a thread between projects, no cross-device sync, and no thread delete/rename route. A new worktree is left on disk if pane spawn fails; project dedupe is exact-path; the model slot shows `model unavailable` until a model is selected; `/api/threads` runs one `git rev-parse` per worktree thread per poll. |
| 3 | Composer: context attachments, @ mentions, / commands | `docs/reference/t3code/user/composer.md` | `crates/orion-core/src/engine/composer.rs:30-260`, `crates/orion-core/src/engine/pane.rs:539-642`, `crates/orion-core/src/engine/route_table.rs:165-183,2593-2900`, `crates/orion-ui/src/composer.rs:115-234,419-455,636-700,833-880,993-1140,1278-1350`, `crates/orion-ui/src/chat.rs:369-420,1472-1670`, `crates/orion-ui/src/chat_entities.rs:18-90` | DONE (merged at `d6aef4a`): draft/send/stop with idle, pending, and failed states plus retry. Files and folders attach as path chips from the platform picker, a drop, or `Ctrl+V` (`ExternalPaths`); nothing is copied or uploaded, and an empty draft with a chip is sendable. `POST /api/pane/message` validates the chips (a path chip must exist; a file is a file and a folder a folder), fills a missing label from the path, and expands the prompt with the path block. The pane keeps a sent/follow-up ledger: a message sent while the pane is `Working` or `Blocked` with `delivery: queue` waits behind the turn, `delivery: steer` goes straight in, and a finished turn flushes one follow-up. `GET /api/pane/queue` plus send/edit/remove/resume routes move that queue, and an interrupt, an exit, or a restore holds it. The `@` picker reads `/api/workspace/mentions` — real files and folders from the pane's project plus the durable threads, projects, and provider models — and the `/` picker reads the provider's catalog from `/api/pane/commands`, plus Orion's model action. The chat joins the ledger to user turns by prompt text and draws the chip row, and draws the queue panel above the box with `Send now`, `Remove`, and `Resume`. | Deferred: drop attachments, inline textarea tokens (chips live on the shelf, not in the draft), typed `@`/`/` triggers and fuzzy filtering (the affordance buttons open the menus), a queue-edit control in the panel (the route exists and is tested), prompt recall and prompt stash, and a repository-wide mention index (the search is a bounded local scan of the pane's project). |
| 4 | Permission modes: selectable access mode plus approval prompts | `docs/reference/t3code/user/permission-modes.md` | `crates/orion-core/src/access.rs`, `crates/orion-core/src/engine/pane.rs` (`PaneState.access` / `launched_access`), `crates/orion-core/src/engine/store.rs:45-50`, `crates/orion-core/src/engine/route_table.rs:166-167,2608-2650,3853-3890`, `crates/orion-ui/src/composer.rs:1088-1146`, `crates/orion-ui/src/chat.rs:377,485,865,893`, `crates/orion-core/src/prompt.rs:149,270`, `crates/orion-ui/src/prompt_card.rs:405` | DONE (merged at `671f63a`, follow-up fix `2d17ea1`): the Supervised / Auto-accept / Auto / Full-access vocabulary with wire words `supervised`, `auto-accept`, `auto`, `full-access` and a serde default of Supervised; a per-provider capability table (Claude Code reads the first three through `--permission-mode default|acceptEdits|bypassPermissions`, OpenCode reads Full access through `--auto`, every other provider answers Supervised alone) so a mode is offered only where a flag was verified; the mode lives on the pane, is persisted in `workspaces.json` with `#[serde(default)]`, and is composed onto the command line at spawn and restart (stripping the previous flag first, so it never stacks) and carried forward by split and restore through the argv it already holds; `GET`/`POST /api/pane/access` answer the mode, the modes the provider can enforce, and whether a choice lands `now` or at `next_launch`; an unknown word is a 400 `unknown_access_mode`; the composer has a picker naming the mode and, only while a change is genuinely pending, `(on restart)`; approval and menu dialogs are still detected from the PTY grid and answered through the Prompt Card. | Deferred: an in-session mode change (a CLI flag is a launch argument, so a live pane keeps the mode it started with until it restarts); a per-provider `auto` flag, which no installed CLI verifies, so `Auto` is vocabulary only and `effective()` answers Supervised for it; new approval policy on top of the existing Prompt Card path (approval-time behaviour is the flag, not a second gate); and a live-agent proof, since the host `claude` CLI is unusable under Node 26 and `codex`/`pi` are absent, so argv composition is asserted by tests while the captures show an OpenCode pane. |
| 5 | Terminal: persistent terminal with history | `docs/reference/t3code/user/terminal.md` | `crates/orion-core/src/history.rs`, `crates/orion-core/src/runtime/persist.rs:89-145`, `crates/orion-core/src/runtime/registry.rs:45,104-107,143-151,221-248,518`, `crates/orion-core/src/runtime/daemon.rs:191-198,623-636`, `crates/orion-core/src/engine/store.rs:224-260`, `crates/orion-core/src/engine/pane.rs:343-366,428`, `crates/orion-core/src/screen.rs:387`, `crates/orion-core/src/engine/route_table.rs:3312-3333,3633-3640`, `crates/orion-core/src/bin/orion_rt.rs:537`, `crates/orion-ui/src/shell_picker.rs` | DONE (merged at `b5d4500`): one retention rule for both terminal layers — the newest 5,000 rows and at most 8 MiB per terminal as plain text (`history.rs:12-15`), trimmed by `bounded` before any write. The runtime daemon saves each terminal's history with its records and on a clean drop, reads it back through `saved_history` after a restart, flushes the engine every 5 s, and answers `terminal-read` from the saved text when the process is gone; `orion-rt read`/`attach` answer for an ended terminal. Engine panes save history beside `workspaces.json`, seed it into scrollback on restore (and carry it across an in-place restart), forget it when the pane closes, and `Pane::attach` sends the scrollback rows before the repaint so a fresh client can wheel back to them. The 10,000-row live ring, attach replay, and shell-pane picker are unchanged. | Deferred: colours and styling are lost (plain text store); a hard kill can lose at most the last 5 s of an engine pane's output; the reference navigation keymap (`Shift+PageUp`/`PageDown`, `Ctrl+Shift+Home`/`End`, `Ctrl+Shift+A`, `Ctrl+Alt+]`/`[`) is not wired, so navigation is wheel/scrollbar; saved `screens/` files still have no reader (history supersedes them for the runtime path); no cross-device history sync. |
| 6 | Source control: diff review, then commit/push/PR; keep Orion's Review layout | `docs/reference/t3code/user/diffs.md`, `docs/reference/t3code/user/source-control.md` | `crates/orion-core/src/engine/git_actions.rs:264-320,525`, `crates/orion-core/src/engine/diff.rs:1-6,132-163`, `crates/orion-core/src/engine/source_control.rs:329-550`, `crates/orion-core/src/engine/route_table.rs:193-195,3776-3830`, `crates/orion-ui/src/source_control.rs`, `crates/orion-ui/src/source_control_entities.rs`, `crates/orion-ui/src/review_pane.rs`, `crates/orion-ui/src/diff_view.rs:528` | DONE (merged at `c00f648`): working-tree status; staged, unstaged, and untracked diff review in the Review column; stage, unstage, stage-all, commit, push, pull, sync; Create PR through `gh` with base, title, and body; diff scopes for workspace, staged, and two-commit comparison. Plus three read-only routes: `GET /api/git/history` (bounded `git log`, 100 commits), `GET /api/git/compare` (merge base, ahead/behind, range commits), and `GET /api/git/pr` (`gh pr view` normalized and clipped to 50 list entries and 20,000 characters, never raw stderr). The Source Control column lists commits, compares a named base and opens `merge_base..head` in the Review column, and loads the branch's PR only on an explicit button; a commit row opens `sha^..sha`; the PR link opens externally. `ResolvedGh` is shared with Create PR. | Deferred: a full PR review surface (comment thread, review submission, checks detail, merge control, file list), multi-repo or multi-host support, issue integration, AI-written commit or PR text, and automatic PR fetch (the read is explicit only). |
| 7 | Settings: project settings, appearance, keybindings, text-generation model, secrets | `docs/reference/t3code/user/project-settings.md`, `docs/reference/t3code/user/appearance.md`, `docs/reference/t3code/user/keybindings.md`, `docs/reference/t3code/user/text-generation.md`, `docs/reference/t3code/user/secrets.md` | `crates/orion-core/src/preferences.rs`, `crates/orion-core/src/engine/route_table.rs:398-469`, `crates/orion-ui/src/settings.rs`, `crates/orion-ui/src/app.rs` (`register_saved_shortcuts`), `crates/orion-core/src/engine/store.rs:212-217` | DONE (merged at `03d1ec9`): six settings pages (Appearance, Key bar, Keybindings, Alerts, Terminal, About); `preferences.json` is written atomically and shared by windows. Project overrides live in `projectOverrides` and resolve `project → environment → built-in default` with one-level object merging; the modal switches scope between All projects and the focused project, and a project save writes only the keys that differ (replace, so inherited keys stay inherited). `GET`/`PUT /api/preferences` keep the rest of the document and validate each section; the Keybindings page rebinds the sidebar-search shortcut, applied at startup. | Deferred: text-generation model selection and 1Password secret references (Orion has no consumer for either); a full command map beyond the one KeyBinding-registered shortcut; Unassign; a `t3.json` repository tier; project pin/archive/icon management; provider/account settings. |
| 8 | Usage and limits: provider quota/usage in footer; display only, not analytics | `docs/reference/t3code/user/usage.md` | `crates/orion-ui/src/app.rs` (cached_usage footer), `crates/orion-core/src/engine/introspect/usage.rs`, `crates/orion-core/src/engine/introspect/claude.rs`, `crates/orion-core/src/engine/introspect/codex.rs`, `crates/orion-core/src/engine/introspect/opencode.rs`, `crates/orion-core/src/engine/transcript_manager.rs` (`usage()`), `crates/orion-core/src/engine/route_table.rs` (`GET /api/pane/usage`) | DONE (merged at `da531e7`): the footer shows usage read from local agent state via `GET /api/pane/usage`, with counters accumulated incrementally inside the already-bound transcript readers (never whole-file rescans, never derived from trimmed turn lists) behind a 30 s cache keyed by pane, session, path, and offset. Codex quota windows (`used_percent`, `resets_at`, `window_minutes`) come only from the last `token_count` record, fixture-proven and absent on this host; Claude and OpenCode show session token totals labeled not quota; OpenCode cost appears only from the bound session's persisted `session_v2.cost`; every other provider answers an honest `unavailable` with a reason, and the footer copy self-labels its kind. | Deferred: usage for pi/omo/hermes/grok/cursor panes; provider sign-in quota APIs (deliberately local-only, no outbound call); any pricing conversion beyond OpenCode's persisted cost. |
| 9 | Background service and updates: keep running in background; manual opt-in update check | `docs/reference/t3code/user/background-service.md`, `docs/reference/t3code/user/updating.md` | `crates/orion-core/src/service.rs`, `crates/orion-core/src/bin/orion.rs`, `crates/orion-core/src/engine/update.rs`, `crates/orion-core/src/engine/route_table.rs` (`GET`/`POST /api/orion/update`), `crates/orion-core/src/runtime/lock.rs`, `crates/orion-ui/src/settings.rs` (About page) | DONE (merged at `d88a8f7`): `orion service install|status|uninstall` manages a fixed per-user logon scheduled task (`\Orion\OrionDaemon`) via schtasks arg vectors, hidden XML, least-privilege, install never starts the daemon and uninstall never kills it; status reports installed/task state/lock truth separately; `orion daemon --session` selects the runtime session; the update check is manual and opt-in only - POST spawns one thread and returns pending immediately (single-flight), GET returns the cached result and never fetches, exactly one unauthenticated GitHub releases request per click with sanitized errors and no auto-download or replacement; the Settings About page has the Check for updates button and status line. | Deferred (honest limits): task creation is ACL-denied on this host at Medium integrity (proven host policy; status/uninstall probes verified, install-success unverified), the live update check classified `no_releases` because the repo has no releases yet, no OS service installers (systemd/launchd), no autostart beyond the opt-in task, and no automatic updater by ADR. |

## Order of work

Each milestone is one branch, merged only when its gate passes on Windows.

1. **Providers — `feat/providers`.** Add a provider instance with declared capabilities, sign-in state, a model catalog, and a model-change route the shell calls mid-thread.
   Gate: `wire_shapes` provider cases naming the model route, a `/api/agents` probe showing per-agent models, and `docs/visual/<date>-providers-evidence.md` plus captures under `docs/visual/screenshots/`.
2. **Threads — `feat/threads`.** Create a Thread (project + optional worktree + one agent pane) with a durable id; sidebar lists threads and they survive restart.
   Gate: `store::` round-trip test for thread ids, restart probe `orion-rt list`, and a sidebar screenshot in both themes.
3. **Composer — `feat/composer`.** Files and folders attach, `@` and `/` pickers read real sources, and follow-ups queue or steer; a sent message carries its chips.
   Gate: `orion-ui` composer tests for attach/draft/send, wire case for attachment metadata, and `docs/visual/<date>-composer-evidence.md` plus captures under `docs/visual/screenshots/`.
4. **Permission modes — `feat/permission-modes`.** A per-pane access mode is chosen from the composer, persisted, and enforced at spawn and at approval time.
   Gate: `wire_shapes` round trip for the mode, an agent smoke asserting the spawn argument, and a picker screenshot recorded in `docs/visual/<date>-permission-modes-evidence.md`.
   DONE: merged at `671f63a` (slices `96f27aa` and `25b99d8`, follow-up `2d17ea1`); the gate is recorded in `docs/visual/2026-12-05-permission-modes-evidence.md`.
5. **Terminal history - `feat/terminal-history`.** Scrollback survives a daemon restart or is restored from persisted history, with documented retention caps.
   Gate: runtime persist round-trip test for history, an attach probe via `orion-rt`, and a post-restart screenshot recorded in `docs/visual/<date>-terminal-history-evidence.md`.
   DONE: merged at `b5d4500`; the gate is recorded in `docs/visual/2026-12-06-terminal-history-evidence.md`.
6. **Source control - `feat/source-control`.** Review keeps Orion's Review column; add commit history, branch comparison, PR link display, and a read-only PR view.
   Gate: `git_actions::` tests, `wire_shapes` git cases, and a Review-column screenshot with a PR link in `docs/visual/<date>-source-control-evidence.md`.
   DONE: merged at `c00f648`; the gate is recorded in `docs/visual/2026-12-07-source-control-evidence.md`.
7. **Settings - `feat/settings`.** Project overrides, keybindings, text-generation model, and secret references are editable and persisted.
   Gate: `PUT /api/preferences` wire case, an inheritance test, and both-theme settings screenshots in `docs/visual/<date>-settings-evidence.md`.
   DONE: merged at `03d1ec9`; the gate is recorded in `docs/visual/2026-12-07-settings-evidence.md`.
8. **Usage — `feat/usage`.** The footer shows provider quota windows read from local agent state, with no outbound call.
   Gate: a fixture test for quota parsing, a footer screenshot in `docs/visual/<date>-usage-evidence.md`, and an audit grep proving no network dependency was added.
   DONE: merged at `da531e7`; the gate is recorded in `docs/visual/2026-12-07-usage-evidence.md`.
9. **Background service and updates — `feat/background-service`.** `orion service install`, `status`, and `uninstall` work on Windows, and Settings offers a manual, opt-in update check.
   Gate: `serve_smoke`, a `orion service status` CLI probe, and a settings screenshot in `docs/visual/<date>-background-service-evidence.md`; update action stays user-initiated per the ADR.
   DONE: merged at `d88a8f7`; the gate is recorded in `docs/visual/2026-12-09-background-service-evidence.md`.

## Deferred

Item 10 is explicitly deferred pending a decision: remote access, devices, guest links, MCP for
outside agents, voice input, SnapShots, visual replies, and browser import. Much of this already
exists in Orion — `orion serve`, the Axum gateway, `engine/devices.rs`, `engine/tailscale.rs`,
`engine/push.rs`, and pairing — so it must not be ripped out while the nine targets above are
built. It is out of scope for this plan, not a gap to fill. Exceptions: item 10a (above) landed the
device-foundation hardening — enforced watch/drive roles, health role reporting, `last_seen_at`,
and a Settings → Devices page — without touching that deferred scope; and item 10b (above) landed
the MCP read-only MVP — `POST /mcp` behind the same bearer gate, six read-only tools, no OAuth, no
write tools — and item 10c (above) added the three drive-only core agent-control writes with the
`confirm` rule for stop, never widening a `watch` token.

## Excluded: telemetry

These must never be implemented: product analytics, resource telemetry, relay observability,
crash reporting, analytics SDKs, and any outbound usage or identity call. The reference docs to
audit against are `docs/reference/t3code/internals/08_product-analytics.md`,
`docs/reference/t3code/user/telemetry.md`, `docs/reference/t3code/operations/04_observability.md`,
and `docs/reference/t3code/operations/05_relay-observability.md`. Usage display in target 8 reads
local files only; the update check in target 9 stays manual and opt-in, as the desktop-shell ADR
already records.
