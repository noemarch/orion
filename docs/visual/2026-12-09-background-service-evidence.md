# Background service and updates — scheduled daemon, manual update check (2026-12-09)

Milestone 9 of `docs/parity-plan.md` (gate at order item 9). The branch is
`feat/background-service`. The gate asks for `serve_smoke`, a real `orion service status` CLI
probe, and a settings screenshot recorded here. The update path stays manual and opt-in per
`docs/adr/desktop-shell-ownership.md`: one user-initiated check, no background daemon, no
auto-download, no auto-replace.

## Captures

| File | Window | Shows | Bytes |
| --- | --- | --- | --- |
| `screenshots/2026-12-09-settings-about.png` | 1280×800 | Settings → About: the Version card (`Orion v0.1.0 · wire protocol 1`), the **Check for updates** button, and the status line reading `Not checked yet` | 39,548 |

A 2× crop of the About rows was used to verify the button and status render (below).

## Capture setup (real window)

- Binary: `G:\Temp\rust\target\debug\orion-ui.exe` / `orion.exe`, rebuilt with
  `CARGO_TARGET_DIR=G:\Temp\rust\target cargo build --workspace` (exit 0). Two earlier captures
  used a stale binary (a build without the target-dir env wrote to the default target dir); the
  final exe was verified by timestamp and by the `settings-check-updates` string being present.
- Script: `G:\Temp\tmp\opencode\evidsource\capture-about.ps1` (derived from the milestone 7
  settings capture), isolated data dir `...\evidsource\data`, session `evidsource`, seeded
  `opencode` pane. Gear click `(38,780)`, then About nav row `(340,482)`, client exactly
  1280×800 via `SetWindowPos` + `CopyFromScreen`.
- **Bug the captures found:** the first About render (one `SettingItem::render` returning a
  multi-child `v_flex`) showed only the version row — the kit's virtualized settings list
  measures a custom element item from its first child and truncates the rest. Restructuring the
  Version group into three single-child rows (version / button / status) fixed the real app and
  the harness bounds test (`settings::tests::about_page_draws_the_update_check_controls`, which
  walks the nav column by simulated clicks and asserts
  `debug_bounds("settings-check-updates")` and `debug_bounds("settings-update-status")`).

## Service probe (real CLI, this host)

State dir with a space: `G:\Temp\tmp\opencode\evidsource\svc probe` (script
`svc-probe.ps1`, cleaned up afterwards).

```
status, no task      -> installed:false task_state:Unknown daemon_running:false   EXIT=1
daemon started by hand (pid 18340)
status, daemon up    -> daemon_running:true lock_pid:18340 (installed still false) EXIT=1
uninstall (running)  -> 'daemon still running (pid 18340) — stop it yourself';
                        nothing to delete; daemon STILL ALIVE                    EXIT=0
status, daemon down  -> daemon_running:false                                      EXIT=1
uninstall, no task   -> idempotent success                                        EXIT=0
```

Status prints installed, task state, daemon-running, lock pid, session, and state dir as
separate facts and exits 0 only when installed *and* the session lock is held; it never derives
"running" from task state alone.

**Install success is UNVERIFIED on this host — proven host policy, not code.** At Medium
integrity, `schtasks /Create` (root `ONLOGON`, and `/RU <user> /RL LIMITED`), `Register-ScheduledTask`,
and the `/XML` form are all denied (`ERROR: Access is denied`, exit 1 passthrough, no retry).
The XML is schema-valid (the failure moved from schema to ACL after a probe fix), so on a host
that permits per-user logon tasks the same command creates the hidden task. The differing-task
refusal is unit-tested; task-launched-daemon and no-visible-window-at-logon remain unverified
here and are stated as such.

## Live update-check probe (real `orion serve`, real GitHub API)

`probe-update.ps1` against a fresh `orion serve` on an ephemeral port (one outbound request —
the feature working as designed):

```
POST /api/orion/update  807ms  {ok:true, pending:true}
POST (again, immediate)  24ms  {ok:true, pending:true}      (single-flight, no second fetch)
GET  (immediate)               pending:true, checked_at empty
GET  (after poll)              supported:true, pending:false, phase:'idle',
                               binary_version:'0.1.0', latest_version:null,
                               update_available:false, error:'no_releases',
                               checked_at:'2026-12-09T09:06:26Z'
```

`no_releases` is the sanitized taxonomy word for the real 404 (this repository has no GitHub
release yet). Exactly one unauthenticated `GET api.github.com/repos/noemarch/orion/releases/latest`
per click; the slug is a named constant citing the git remote (the workspace `repository` field
points at a stale `orion-ai/orion` and is deliberately not used). POST returns before the fetch
finishes; GET only ever reads the cache.

## What shipped

- **`orion service install|status|uninstall`** (`crates/orion-core/src/service.rs`, CLI in
  `src/bin/orion.rs`): schtasks via `Command` arg vectors only (no shell), fixed task
  `\Orion\OrionDaemon`, one quoted `/TR` argument (`"<exe>" daemon --state-dir "<dir>"`, plus
  `--session` when non-default; paths containing `"` are rejected), `/XML` with
  `<Hidden>true</Hidden>`, InteractiveToken, restart-on-failure; per-user logon trigger,
  `LIMITED` only — never SYSTEM/highest. Install queries first and refuses to clobber a
  different existing action; it does not start the daemon (opt-in `--start`). Uninstall deletes
  the task only and never kills a running daemon. Non-Windows service verbs print unsupported
  and exit 2.
- **`orion daemon --session`** (real flag threaded to `runtime::serve(&session)`; default is the
  existing env/default session, so current behaviour is unchanged) and path-taking lock helpers
  (`runtime/lock.rs`: `is_held_at`/`lock_owner_at`) so `service status --state-dir X` probes
  `X/runtime` explicitly instead of silently checking the default dir.
- **Manual update check** (`crates/orion-core/src/engine/update.rs` +
  `GET|POST /api/orion/update` in `route_table.rs`): POST spawns one thread and returns
  `{ok:true,pending:true}` immediately (single-flight); GET returns the cached result and never
  fetches. Reuses the existing `reqwest` blocking client (connect 3s / total 10s, no new
  dependency), caps the body at 1 MiB, parses only `tag_name`/`prerelease`/`draft`/`html_url`,
  and maps failures to the sanitized taxonomy (`network|timeout|rate_limited|http_error|parse|no_releases`)
  — raw errors never reach the UI, and a failed check preserves the last-good `checked_at`.
  Version comparison is hand-rolled (strip `v`, zero-padded numeric parts; prerelease/draft
  never "available").
- **Settings About** (`crates/orion-ui/src/settings.rs`): **Check for updates** button plus a
  status line (`Not checked yet` → `Checking for updates…` → outcome), driven through the same
  local runtime routes; the shared `SettingsStore` holds `update_status`.

## Test evidence

All commands run on Windows with `CARGO_TARGET_DIR=G:\Temp\rust\target`.

| Command | Result |
| --- | --- |
| `cargo fmt --all --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test -p orion-core --lib` | 443 passed, 0 failed |
| `cargo test -p orion-core --test wire_shapes` | 21 passed, 0 failed |
| `cargo test -p orion-core --test serve_smoke` | 2 passed, 0 failed |
| `cargo test -p orion-ui --lib` | 541 passed, 0 failed |
| `scripts/check-named-tests.ps1 -Crate orion-core -TestType all -Filter serve_answers_bridge_health_on_port_zero,serve_rejects_unauthenticated_ws_and_api_when_token_is_set` | both names matched, gate passed |

Targeted: `service` 8 passed, `update` 11 passed (version compare, release parsing, taxonomy),
`--bin orion` 3 passed, `settings` suite incl. `about_page_draws_the_update_check_controls`.
The known host failure `agent_smoke::claude_draws_a_grid_and_its_tree_dies_with_the_pane` is
unchanged (host `claude` CLI broken under Node 26); this milestone does not touch agent launching.

## Known limitations / deferred

- **Install unverified on this host** (above): the ACL denies per-user task creation at Medium
  integrity, so a successful install, task-launched daemon, and hidden-window-at-logon behaviour
  are proven only as far as "schema-valid, ACL-denied passthrough". Elevation flows (`/RL HIGHEST`,
  SYSTEM) are deliberately never used.
- **No releases exist yet** for `noemarch/orion`, so the live check answers `no_releases`; the
  available-update path is exercised by fixture tests, not by a real release.
- **macOS/Linux service units are not implemented** (non-Windows verbs answer unsupported);
  the daemon itself is unchanged and still starts on demand from the desktop shell.
- **No systemd/launchd, no autostart toggle in Settings** — the service is a CLI verb the user
  runs explicitly, and uninstall never stops a running daemon.

## Telemetry check

No analytics or background network activity was added. The only outbound call is the single,
user-clicked GitHub releases GET described above — no auth header, no parameters, no ids, no
retry loop, and nothing runs on a timer. Everything else is local (schtasks queries, the
session lock file, engine routes over the existing local wire).

## Verdict

The milestone 9 gate passes with one honestly-stated hole: `serve_smoke` is green under its
real test names, the `orion service status` probe truthfully reports installed/task/lock state
(including the uninstall-while-running case), and the Settings screenshot shows the manual
update check. Task *creation* cannot succeed on this host's policy, so install-success and
logon behaviour remain unverified here rather than claimed.
