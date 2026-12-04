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

Milestone 2 (threads) is complete on `feat/threads-core` at `6d97c77` and its gate passed — see
`crates/orion-core/src/engine/thread.rs`, the `GET /api/projects`, `GET /api/threads`, and
`POST /api/thread/create` routes in `crates/orion-core/src/engine/route_table.rs:143-145`, the
project-grouped rows in `crates/orion-ui/src/sidebar.rs:434-483`, and
`docs/visual/2026-12-03-threads-evidence.md`. Milestones 3–9 are not started: no other target has a
branch, a partial implementation, or a "done" state.

## Map

| # | Target | t3code doc | Orion modules / files (current) | What exists | What is missing |
|---|--------|-----------|--------------------------------|-------------|-----------------|
| 1 | Providers: pluggable agent providers driving signed-in CLIs; change model mid-thread | `docs/reference/t3code/internals/03_providers.md`, `docs/reference/t3code/user/providers-claude.md` | `crates/orion-core/src/agents.rs:218-297`, `crates/orion-core/src/engine/pane.rs:101-137,614-616`, `crates/orion-core/src/engine/introspect.rs:7-14`, `crates/orion-ui/src/composer.rs:86-88,158-181` | `AgentRegistry` discovers 11 fixed `AgentKind` binaries on `PATH` and probes `--version`; `LaunchSpec` composes resume and permission flags; read-only transcript adapters exist for eight CLIs; a pane carries a `reported_model` string read from the agent; the composer shows a local-only model label. | No provider abstraction or declared capabilities: providers are a closed enum. No sign-in state, account instances, custom models, or model catalog. No route or UI to change a model mid-thread — `/api/pane/commands` returns an empty list (`engine/route_table.rs:160`), and the composer label is display-only. |
| 2 | **Threads and sidebar (done — `6d97c77` on `feat/threads-core`)** — threads per project, optional git worktree | `docs/reference/t3code/user/thread-sidebar.md` | `crates/orion-core/src/engine/thread.rs:1-69`, `crates/orion-core/src/engine/store.rs:61-98`, `crates/orion-core/src/engine/route_table.rs:143-145,628-886`, `crates/orion-core/src/engine/session.rs:262-279,345-360,432-482`, `crates/orion-core/src/engine/worktree.rs:79-140`, `crates/orion-ui/src/sidebar.rs:144-199,434-483,1210-1330,1851-1878,1905-1907,2220-2234`, `crates/orion-ui/src/new_workspace.rs:104-112,417-432,497-528,782-799` | Project and Thread records with UUIDs minted once, the thread id equal to its workspace id; `SavedProject` / `SavedThread` persisted in `workspaces.json` with `#[serde(default)]`, so an old file loads. `GET /api/projects`, `GET /api/threads[?project_id=]`, and `POST /api/thread/create` with exact-path project dedupe; worktree modes `none`, `new` (`git worktree add -b`, default branch `thread/<8hex>`), and `existing` (`git worktree add <path> <branch>`); the pane launches in the worktree when one is set. The session snapshot carries `worktree_path` and `git_branch` for thread panes, so the row's location line is live. Restore rebuilds projects/threads with stable ids and drops a project whose directory is gone, or a thread whose project, pane, or worktree is gone. The sidebar groups thread rows under their project (suppressing the thread's raw workspace row), click/Enter focuses the thread's pane, and a 5s poll fetches `/api/session` + `/api/threads`. The new-thread modal has a project picker, a worktree mode and branch field, primary `Open thread`, secondary `Open workspace`. | No thread lifecycle: no pin, active/settled/snoozed/archived sections, drag reorder, 5s undo, auto-settlement, or snooze wake. No settle-time worktree cleanup or `runOnSettle` hooks. No scratch/no-project threads, no moving a thread between projects, no cross-device sync, and no thread delete/rename route. A new worktree is left on disk if pane spawn fails; project dedupe is exact-path; the model slot shows `model unavailable` until a model is selected; `/api/threads` runs one `git rev-parse` per worktree thread per poll. |
| 3 | Composer: context attachments, @ mentions, / commands | `docs/reference/t3code/user/composer.md` | `crates/orion-ui/src/composer.rs:72-89,158-181,403-455,592-712`, `crates/orion-core/src/engine/route_table.rs:160` | Draft/send/stop with idle, pending, and failed states plus retry; `Ctrl+V` pastes text into the draft; `@` and `/` insert fixed tokens (`@file`, `/review`) as local UI state; access and model labels render. | No file, image, or folder attachments; no mention or command picker over real files, threads, or provider commands. No queued or steered follow-ups, prompt recall, or prompt stash. Slash commands are not executed: `/api/pane/commands` is an empty list. |
| 4 | Permission modes: selectable access mode plus approval prompts | `docs/reference/t3code/user/permission-modes.md` | `crates/orion-core/src/prompt.rs:183-190,383`, `crates/orion-core/src/transcript.rs:74-101`, `crates/orion-ui/src/prompt_card.rs:405`, `crates/orion-core/src/engine/store.rs:283`, `crates/orion-ui/src/composer.rs:86,185-191` | Approval and menu dialogs are detected from the PTY grid, extracted from transcripts, and answered through the Prompt Card; blocked panes surface the card without losing state. | No selectable access mode: there is no Supervised / Auto-accept / Auto / Full-access vocabulary, no per-pane mode, and no persistence or policy. Nothing is composed at spawn beyond `--resume` / `--continue` (`agents.rs:30-33`); the single `--permission-mode bypassPermissions` in the tree is a saved-pane test fixture (`store.rs:283`), and the composer's access label is a local string with no effect. |
| 5 | Terminal: persistent terminal with history | `docs/reference/t3code/user/terminal.md` | `crates/orion-core/src/runtime/terminal.rs:24-54`, `crates/orion-core/src/runtime/daemon.rs`, `crates/orion-core/src/runtime/persist.rs:1-9,49-60`, `crates/orion-core/src/screen.rs:19`, `engine/route_table.rs:149`, `crates/orion-ui/src/shell_picker.rs` | The runtime daemon owns every terminal and its process; a 10,000-row scrollback ring; attach replays the screen as ANSI before the live stream; the last screen of each terminal is saved; user-invoked shell panes start from `/api/pane/shell` and a picker. | Scrollback history does not survive a daemon restart: `persist.rs` saves only the final screen per terminal, not the ring. No single documented retention and navigation keymap matching the reference behaviour. |
| 6 | Source control: diff review, then commit/push/PR; keep Orion's Review layout | `docs/reference/t3code/user/diffs.md`, `docs/reference/t3code/user/source-control.md` | `crates/orion-core/src/engine/git_actions.rs:217-281`, `crates/orion-core/src/engine/diff.rs:1-6,132-163`, `engine/source_control.rs`, `crates/orion-ui/src/source_control.rs:123-148,407-591`, `crates/orion-ui/src/review_pane.rs:247`, `crates/orion-ui/src/diff_view.rs`, `engine/route_table.rs:169-178` | Working-tree status; staged, unstaged, and untracked diff review in the Review column; stage, unstage, stage-all, commit, push, pull, sync; Create PR through `gh` with base, title, and body; diff scopes for workspace, staged, and two-commit comparison. | No PR review surface (list, comments, checks, merge), no commit-history view, no branch comparison against a base branch, no multi-repo or multi-host support, no issue integration, and no AI-written commit or PR text. |
| 7 | Settings: project settings, appearance, keybindings, text-generation model, secrets | `docs/reference/t3code/user/project-settings.md`, `docs/reference/t3code/user/appearance.md`, `docs/reference/t3code/user/keybindings.md`, `docs/reference/t3code/user/text-generation.md`, `docs/reference/t3code/user/secrets.md` | `crates/orion-ui/src/settings.rs:559-793`, `crates/orion-core/src/engine/store.rs:149-166`, `engine/route_table.rs:121-122` | Five settings pages: Appearance (theme, density, UI size), Key bar, Alerts, Terminal, About; `preferences.json` is written atomically and shared by windows. | No project settings or override inheritance; no keybinding editor or command map; no text-generation model selection; no provider or account settings; no secrets store or 1Password-style references. |
| 8 | Usage and limits: provider quota/usage in footer; display only, not analytics | `docs/reference/t3code/user/usage.md` | `crates/orion-ui/src/app.rs:1502-1508`, `crates/orion-core/src/engine/introspect/*` | A footer slot that renders the static text "usage unavailable locally"; per-agent transcript readers that already read local history read-only. | No quota or usage reading at all: no provider limit probe, token accounting, reset times, or model breakdown. The footer is a placeholder string, not a data view. |
| 9 | Background service and updates: keep running in background; manual opt-in update check | `docs/reference/t3code/user/background-service.md`, `docs/reference/t3code/user/updating.md` | `crates/orion-core/src/runtime/daemon.rs`, `runtime/lock.rs:1-12`, `crates/orion-core/src/bin/orion.rs:264-314`, `engine/route_table.rs:233-245`, `docs/adr/desktop-shell-ownership.md` | The runtime daemon owns terminals and outlives the shell; `orion serve` is a headless gateway; one daemon per session is enforced by an OS lock; `GET /api/orion/update` exists. | No OS-level service install or autostart (systemd, launchd, Task Scheduler), no `orion service` or `orion update` verbs. The update route is a stub returning `supported: false` and `POST` is a no-op; Settings has no manual "Check for updates" control. |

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
5. **Terminal history — `feat/terminal-history`.** Scrollback survives a daemon restart or is restored from persisted history, with documented retention caps.
   Gate: runtime persist round-trip test for history, an attach probe via `orion-rt`, and a post-restart screenshot recorded in `docs/visual/<date>-terminal-history-evidence.md`.
6. **Source control — `feat/source-control`.** Review keeps Orion's Review column; add commit history, branch comparison, PR link display, and a read-only PR view.
   Gate: `git_actions::` tests, `wire_shapes` git cases, and a Review-column screenshot with a PR link in `docs/visual/<date>-source-control-evidence.md`.
7. **Settings — `feat/settings`.** Project overrides, keybindings, text-generation model, and secret references are editable and persisted.
   Gate: `PUT /api/preferences` wire case, an inheritance test, and both-theme settings screenshots in `docs/visual/<date>-settings-evidence.md`.
8. **Usage — `feat/usage`.** The footer shows provider quota windows read from local agent state, with no outbound call.
   Gate: a fixture test for quota parsing, a footer screenshot in `docs/visual/<date>-usage-evidence.md`, and an audit grep proving no network dependency was added.
9. **Background service and updates — `feat/background-service`.** `orion service install`, `status`, and `uninstall` work on Windows, and Settings offers a manual, opt-in update check.
   Gate: `serve_smoke`, a `orion service status` CLI probe, and a settings screenshot in `docs/visual/<date>-background-service-evidence.md`; update action stays user-initiated per the ADR.

## Deferred

Item 10 is explicitly deferred pending a decision: remote access, devices, guest links, MCP for
outside agents, voice input, SnapShots, visual replies, and browser import. Much of this already
exists in Orion — `orion serve`, the Axum gateway, `engine/devices.rs`, `engine/tailscale.rs`,
`engine/push.rs`, and pairing — so it must not be ripped out while the nine targets above are
built. It is out of scope for this plan, not a gap to fill.

## Excluded: telemetry

These must never be implemented: product analytics, resource telemetry, relay observability,
crash reporting, analytics SDKs, and any outbound usage or identity call. The reference docs to
audit against are `docs/reference/t3code/internals/08_product-analytics.md`,
`docs/reference/t3code/user/telemetry.md`, `docs/reference/t3code/operations/04_observability.md`,
and `docs/reference/t3code/operations/05_relay-observability.md`. Usage display in target 8 reads
local files only; the update check in target 9 stays manual and opt-in, as the desktop-shell ADR
already records.
