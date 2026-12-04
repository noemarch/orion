# Threads — project/thread records and the sidebar evidence (2026-12-03)

Milestone 2 of `docs/parity-plan.md` (gate wording at `docs/parity-plan.md:43`). The work is on
`feat/threads-core` at `6d97c77` (slice commits `8786b8a` core, `6d97c77` shell). The gate asks for
three things: a `store::` round-trip test for thread ids, the restart probe `orion-rt list`, and a
sidebar screenshot in both themes.

## Captures

| File | Window | Theme | Pane | Shows | Sampled colours | Mean | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `screenshots/2026-12-03-threads-sidebar-dark.png` | 1280×800 | dark | OpenCode | `Projects` section, project `orion-evidence` count `1`, one selected thread row `thread/evidence`; main pane on the thread | 221 | 34.6 | pass |
| `screenshots/2026-12-03-threads-sidebar-light.png` | 1280×800 | light | OpenCode | the same project/thread/pane after a second launch against the same data directory | 220 | 249.5 | pass |

Both PNGs read back at exactly 1280×800 (36,995 / 35,741 bytes). Counts are distinct sampled colours
from a System.Drawing pass over every 6th pixel, so both frames are non-uniform and not blank.

## Capture setup (real window, seeded store, two launches)

- Binary: `G:\Temp\rust\target\debug\orion-ui.exe` on this host, written 2026-12-03 21:22 (after the
  `6d97c77` commit at 21:16). The runtime `orion.exe` and `orion-rt.exe` sit beside it in the same
  target directory.
- Script: `G:\Temp\tmp\opencode\evidthreads\capture.ps1` (outside the workspace), the same real-window
  approach as `G:\Temp\tmp\opencode\evidprovs\capture.ps1`: `Start-Process`, size the DWM frame to
  exactly 1280×800 with `MoveWindow`, `ShowWindow`/`BringWindowToTop`/`SetForegroundWindow`, then
  `Graphics.CopyFromScreen` over the real frame. No mock and no coordinate guess on a stale frame.
- Isolation: `ORION_DATA_DIR=G:\Temp\tmp\opencode\evidthreads\data`,
  `ORION_RUNTIME_SESSION=evidthreads`, `GPUI_DISABLE_DIRECT_COMPOSITION=1`, `RUST_LOG=warn`.
- **The record set is seeded, not clicked.** `seed.ps1` writes `workspaces.json` in the exact shape
  `POST /api/thread/create` persists: project `project-evid` (`orion-evidence`) at
  `G:\Temp\tmp\opencode\evidthreads\project`, thread `ws-evid-thread` whose id is also its workspace
  id, one tab `tab-evid-thread`, one `opencode` pane `pane-evid-thread` running in the worktree. The
  worktree itself is a real `git worktree add` at `G:\Temp\tmp\opencode\evidthreads\project-thread`
  on branch `thread/evidence`. The capture does not claim the New-thread modal was clicked; it shows
  the records the route would have written, loaded through the normal restore path.
- Two launches: the dark capture is one `orion-ui.exe` process; it is killed in `finally`, then the
  light capture is a **second** launch against the same `ORION_DATA_DIR` and the same seeded
  `workspaces.json`. Project, thread, and pane ids are unchanged (`project-evid`, `ws-evid-thread`,
  `pane-evid-thread`). The light frame therefore shows the thread and its pane restored from the
  store, not re-seeded.
- Probe: `G:\Temp\rust\target\debug\orion-rt.exe list` with the same `ORION_DATA_DIR` and
  `ORION_RUNTIME_SESSION=evidthreads`, once after the dark launch and once after the light launch.
  `probe-run1.txt` and `probe-run2.txt` both read `exit=0` / `no terminals`.
- Every launched `orion*` process is killed in `finally`; `stdout-*.log` and `stderr-*.log` are empty.

## What the captures show

- Sidebar: a `Projects` section; project header `orion-evidence` with count `1`; one selected thread
  row beneath it. Row line 1: branch icon + `thread/evidence`, right slot `model unavailable`. Row
  line 2: `idle · G:\T…thread · thread/evidence` — the worktree path middle-truncated to
  `G:\T…thread` (`truncate_middle(path, 10)` at `sidebar.rs:2229`), then the branch.
- No raw workspace row for the thread's workspace: the sidebar skips the workspace a thread owns
  (`sidebar.rs:485-487`), so the thread appears once, under its project. No error or runtime-offline
  banner in either frame.
- Status bar in both: `● 0 working · 1 host · 1 panes`. Main pane: tab `thread/evidence`,
  `Live output · 0 turns · idle`, `No conversation yet.` The composer footer shows
  `Claude Sonnet 4.5 (Anthropic) (default)` — the catalog default, because no model has been selected
  on this pane (the same precedence the providers slice recorded).
- `model unavailable` on the thread row is correct: the pane's `model` is null until the CLI reports
  one, so the row falls back to the plain-language unavailable state (`sidebar.rs:477-480`).

## What the probe does and does not prove

`orion-rt list` reports the runtime's registry terminals: the terminals the runtime daemon owns. Engine
agent panes are spawned and owned by the engine, not registered as runtime terminals, so both runs
answering `no terminals` with `exit=0` proves the runtime daemon was healthy and exited cleanly — it
does **not** by itself prove thread persistence. The persistence evidence is the store round-trip
tests below plus the second launch showing the same project, thread, and pane (`1 panes`). The probe
result is recorded honestly as a health/exit check, not as the persistence gate.

## What shipped — slice 1: core (`8786b8a`)

- **New `engine/thread.rs`** (`crates/orion-core/src/engine/thread.rs:1-69`). `Project {id, label,
  path, is_git}` at `:16-22`; `Thread {id, project_id, worktree_path, pane_id}` at `:25-33`. Both mint
  a UUID once (`Project::new` `:37-44`; `Thread::new` `:47-62`) and the thread id is the same id its
  workspace carries, so the shell's workspace and pane activation paths need no translation
  (`thread.rs:48-49`). `is_git_repo` treats a `.git` directory or a worktree's `.git` file as a repo
  (`thread.rs:65-69`).
- **Store fields.** `SavedProject` (`store.rs:61-69`) and `SavedThread` (`store.rs:71-80`) are added to
  `SavedSession` (`store.rs:82-98`) with `#[serde(default)]` on both `projects` and `threads`
  (`:93-97`); `SavedProject::is_git` and `SavedThread::worktree_path` are also defaulted (`:67-68`,
  `:77-78`). An old file without the fields still loads; the session `version` is written as `1` and is
  otherwise inert (`store.rs:100-111`).
- **`GET /api/projects`** — `route_table.rs:628-649`, registered at `:143`. Answers
  `{"projects":[{"id","label","path","is_git","thread_count"}]}`.
- **`GET /api/threads[?project_id=…]`** — `route_table.rs:651-705`, registered at `:144`. Answers the
  sidebar row shape
  `{"threads":[{"id","project_id","project_label","label","worktree_path","branch","pane":{"pane_id","status","model","agent","agent_label"}}]}`.
  The branch is read with `git` after the session lock is released (`:681-686`, `branch_at` at
  `worktree.rs:105`), so a slow repository cannot stall the session; `?project_id=` filters the list.
- **`POST /api/thread/create`** — `route_table.rs:707-886`, registered at `:145`. Resolves the project
  from `project_path` (expanded like any other cwd) or a known `project_id` (`:888-916`), chooses the
  worktree once, spawns the single agent pane, and persists the workspace/tab/pane plus the project and
  thread records (`:826-873`). Answers
  `{"thread_id","project_id","pane_id","worktree_path","branch"}` (`:874-885`). Errors:
  `invalid_request`, `invalid_path`, `not_a_repository`, `worktree_create_failed`, `agent_failed`
  (`:729-733`, `:743-747`, `:762-767`, `:781-787`, `:844-849`), plus `invalid_cwd` when a known
  project's directory is gone (`:904-908`).
- **Project dedupe/creation.** The project is matched by exact path; a new path becomes a
  `Project::new` and is pushed (`route_table.rs:810-825`).
- **Worktree modes** (`route_table.rs:739-797`): `none` runs in the project; `new` calls
  `worktree::create`, i.e. `git worktree add -b <branch> <path> [<base>]`, with the default branch
  `thread/<8hex>` when none is named (`:755-760`, `worktree.rs:79`); `existing` calls
  `worktree::checkout`, i.e. `git worktree add <path> <branch>` (`:779`, `worktree.rs:97`). A worktree
  on a plain folder is refused with `not_a_repository` (`route_table.rs:742-748`).
- **Pane cwd.** The pane launches in the worktree when one was chosen, otherwise in the project
  (`route_table.rs:828-831`), and its workspace/tab carry the same cwd.
- **Thread fields on the pane snapshot.** `Pane::info()` gains no thread state; the session snapshot
  adds `worktree_path` and `git_branch` for a pane that a thread owns, since the session is the one
  owner of threads (`session.rs:262-279`). That is what makes `pane_location_line`
  (`sidebar.rs:2220-2234`) live for thread rows.
- **Restore.** `to_saved` writes projects and threads (`session.rs:345-360`). On load, projects are
  rebuilt with their stored ids and a project whose directory is gone is dropped
  (`session.rs:432-448`); a thread is dropped when its project, its pane, or its worktree is gone
  (`session.rs:449-482`), each with a `warn!` instead of an invented replacement.
- **Tests** in this slice: `store::tests::a_project_and_thread_survive_a_write_and_read`
  (`store.rs:331`), `session::tests::restoring_keeps_the_project_and_thread_ids` (`session.rs:733`),
  `session::tests::a_thread_whose_worktree_is_gone_is_dropped_on_restore` (`session.rs:764`), the four
  `thread_create_*` cases and `threads_list_filters_by_project` (`route_table.rs:3452-3573`), and
  `wire_shapes::thread_routes_keep_the_client_fields` (`tests/wire_shapes.rs:1725`).

## What shipped — slice 2: the shell (`6d97c77`)

- **Sidebar groups threads under their project.** `ThreadEntry` parses `/api/threads`
  (`sidebar.rs:144-199`) and the tree builds one `ProjectHeader` per project followed by its thread
  rows (`sidebar.rs:434-483`); a workspace that a thread owns is skipped so the thread appears once
  (`:485-487`). The thread row renders line 1 (status indicator, brand icon, label, model slot) and
  line 2 (`idle · <truncated worktree> · <branch>`) at `sidebar.rs:1210-1330`.
- **Click/Enter focuses the thread's pane.** The row's click calls `focus_pane_async` and emits
  `SidebarEvent::PaneFocused` (`sidebar.rs:1253-1262`); the keyboard activation path is the same
  `TreeRow::Thread` arm at `:869-906`.
- **Poll.** The sidebar fetches `/api/session` and `/api/threads` on a 5s timer
  (`sidebar.rs:1905-1907`), applies the thread list with a body-equality guard
  (`:1851-1878`), and keeps the last list when a fetch fails.
- **New-thread modal.** `new_workspace.rs` gains a known-project picker above the folder browser
  (`ProjectChoice` at `:104-112`; rows at `:497-517`), a worktree mode choice (`none` / `new` /
  `existing`) with a branch field (`:519-528`), and sends `POST /api/thread/create` when the primary
  action is taken (`:417-432`). The modal title is `New thread` (`:597`); the primary button reads
  `Open thread` and the secondary `Open workspace`, which posts the old `/api/workspace/create`
  (`:415-432`, `:782-799`). An existing-branch thread requires a branch before it posts
  (`:409-414`).
- **Tests** in this slice: `sidebar::tests::thread_rows_parse_the_list_route_and_describe_their_location`
  (`sidebar.rs:2663`), `sidebar::tests::threads_group_under_their_project_and_own_their_workspace_row`
  (`:2815`), `new_workspace::tests::project_choices_read_the_projects_route` (`:858`),
  `new_workspace::tests::branch_names_strip_the_ref_prefix_and_deduplicate` (`:885`), and
  `new_workspace::tests::worktree_modes_use_the_wire_spelling` (`:899`).

## Test evidence

All commands were run by the orchestrator at `6d97c77` with
`CARGO_TARGET_DIR=G:\Temp\rust\target` on Windows.

| Command | Result |
| --- | --- |
| `cargo fmt --all --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test -p orion-core --lib` | 363 passed, 0 failed |
| `cargo test -p orion-core --test wire_shapes` | 17 passed, 0 failed, including `thread_routes_keep_the_client_fields` |
| `cargo test -p orion-ui --lib` | 521 passed, 0 failed |

The core run includes the thread tests named above. The wire run's
`thread_routes_keep_the_client_fields` (`tests/wire_shapes.rs:1725-1838`) is the route-level gate: it
creates a thread without a worktree and asserts the five create fields with `worktree_path: null` and
`branch: null`; reads `/api/threads` and asserts the row and nested pane fields; reads `/api/projects`
and asserts the project fields with `thread_count: 1`; then creates a worktree thread on a real git
fixture, asserts `branch: "feat/wire"` and that the checkout is a directory, and sees two rows. `claude`
is on `PATH` on this host (the broken Node-26 build), so the test's `claude_available` guard ran it
rather than skipping.

The shell run includes the five UI tests named above: a thread row parses the list route and describes
its location, threads group under their project and suppress their workspace row, project choices read
`/api/projects`, branch names strip `refs/heads/` and deduplicate, and worktree modes use the wire
spelling (`none` / `new` / `existing`).

## Known limitations / deferred

- **Thread lifecycle is not implemented.** There is no pin, no active/settled/snoozed/archived
  sections, no drag reorder, no 5s undo, no auto-settlement, and no snooze wake. The sidebar shows one
  flat project-grouped list.
- **No settle-time worktree cleanup and no `runOnSettle` hooks.** `thread.rs:9-10` records the
  decision: the worktree is fixed at creation and closing a workspace does not remove it.
- **Scratch/no-project threads and moving a thread between projects are deferred.** A thread always
  names a project, and its `project_id` never changes.
- **Cross-device sync is deferred.** Threads live in the local `workspaces.json` only.
- **No thread delete or rename route.** `route_table.rs` has create and list, not delete/rename.
- **A new worktree is left on disk if pane spawn fails.** The worktree is created before
  `spawn_pane_request` (`route_table.rs:772-850`); an `agent_failed` answer leaves the checkout behind
  and no thread record.
- **Project dedupe is exact-path.** Two spellings of the same directory become two projects
  (`route_table.rs:812-816`); there is no case-fold, canonicalize, or symlink resolution.
- **Model slot shows `model unavailable` when nothing has been selected.** The row reads
  `pane.model`, which is null until the CLI reports one (`sidebar.rs:477-480`).
- **`/api/threads` runs one `git rev-parse` per worktree thread per poll.** The sidebar polls every
  5s, so a list of N worktree threads shells out N times per poll (`route_table.rs:681-686`); there is
  no cache.

## Telemetry check

No network call, analytics, or outbound telemetry was added. The only I/O is local: the three local
HTTP routes (`route_table.rs:143-145`), the local PTY spawn of the thread's agent pane, and local
`git` invocations for the branch read and the worktree create/check-out (`worktree.rs:79,97,105`).
The shell reads those routes over the same loopback/Tailscale gateway the rest of the shell uses
(`sidebar.rs:1847,1857`) and polls on a 5s timer. No provider API is contacted, no credential is read,
and nothing is reported anywhere — consistent with `docs/parity-plan.md:67-75` and the zero-telemetry
invariant.

## Verdict

The milestone 2 gate passes on the real surface. `store::tests::a_project_and_thread_survive_a_write_and_read`
and the restore tests prove the durable ids round-trip; `orion-rt list` records the runtime's health
and exit code (`exit=0`, `no terminals` in both runs) without over-claiming persistence; and two OS-level
captures in both themes show the project-grouped thread row and its focused pane, the second frame
restored from the store by a fresh process. 363 / 17 / 521 tests pass, fmt and clippy are clean.
