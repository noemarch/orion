# Terminal history — scrollback kept across a restart (2026-12-06)

Milestone 5 of `docs/parity-plan.md` (gate wording at `docs/parity-plan.md:73-74`). The branch is
`feat/terminal-history`: a shared retention module (`crates/orion-core/src/history.rs`), history
files for both terminal layers, a periodic flush in the daemon, restore seeding in the engine, and
an attach preamble that hands a fresh client the kept rows. The gate asks for three things: a
runtime persist round-trip test for history, an attach probe via `orion-rt`, and a post-restart
screenshot recorded here. The retention caps are the reference's: **5,000 rows and 8 MiB per
terminal** (`history.rs:12-15`).

## Captures

| File | Window | Pane | Shows | Bytes |
| --- | --- | --- | --- | --- |
| `screenshots/2026-12-06-terminal-history-before.png` | 1280×800 | `cmd` | the first run after `type rows.txt` and `echo END-OF-FIRST-RUN-MARKER`: twelve `history-row-*` lines, the marker, and the live prompt | 56,740 |
| `screenshots/2026-12-06-terminal-history-after.png` | 1280×800 | `cmd` | the same pane after the app and daemon were killed and the daemon restarted: only the new shell's banner and prompt on screen, which is where the old rows would have been erased before the fix | 33,012 |
| `screenshots/2026-12-06-terminal-history-after-scroll.png` | 1280×800 | `cmd` | the same post-restart pane after twelve wheel notches up: the whole first-run transcript above the new banner, status bar reading `idle scroll 22/22` | 68,931 |

All three read back at exactly 1280×800. They are frames of the same seeded pane, `pane-hist-evidence`,
in an isolated data directory — not a hand-painted mock and not a second pane.

## Capture setup (two-phase restart, real window)

- Binary: `G:\Temp\rust\target\debug\orion-ui.exe` and `orion.exe`, rebuilt from
  `feat/terminal-history` (`cargo build -p orion-core --bins` and `cargo build -p orion-ui`, both
  exit 0).
- Script: `G:\Temp\tmp\opencode\evidhistory-ui\probe-restore.ps1` (outside the workspace). It uses
  `Start-Process`, finds the Orion window by title, `SetWindowPos(…, SWP_NOZORDER)` until the
  **client area is exactly 1280×800**, takes the foreground, and grabs the client rectangle with
  `Graphics.CopyFromScreen`.
- Isolation: `ORION_DATA_DIR=G:\Temp\tmp\opencode\evidhistory-ui\data`,
  `ORION_RUNTIME_SESSION=evidhistory-ui`, `GPUI_DISABLE_DIRECT_COMPOSITION=1`, `RUST_LOG=warn`.
  `preferences.json` sets the dark theme, comfortable density, and a 1280×800 window.
- **The pane is seeded.** The script writes `workspaces.json` with one workspace, one tab, and one
  pane `pane-hist-evidence` whose agent is `cmd` and whose project is a local directory holding
  `rows.txt` (`history-row-1` … `history-row-12`). This is the same durable pane record the engine
  restores; the capture does not claim the pane was created by clicking New thread.
- Phase 1: start the daemon, launch the UI, click the terminal, type `type rows.txt{Enter}` and
  `echo END-OF-FIRST-RUN-MARKER{Enter}`, wait 8 s so the engine's 5 s flush runs, then capture
  `probe-before.png` and force-kill the app and daemon process trees.
- Phase 2: start the daemon again on the same data directory, launch the UI again, wait 3 s, capture
  `probe-after.png`, move the cursor over the terminal, send twelve wheel-up events, wait 1 s, and
  capture `probe-after-scroll.png`. Both processes are force-killed afterwards.
- The run printed `PERSISTED bytes=465` after phase 1 and `AFTER-DAEMON bytes=465` after the
  restart, with the full transcript still in `data\history\pane-hist-evidence.txt`. Before the fix
  the same run ended with 137 bytes — only the new banner.

## What the captures show

- **The rows survive a hard kill.** The before frame has the transcript and the marker.
  `data\history\pane-hist-evidence.txt` holds the same words after both processes were killed, and
  still holds them after the daemon starts again.
- **The restarted shell clears its screen, and the kept rows are above it.** The after frame is not
  a lost-history bug: Windows `cmd` opens with a ConPTY stream whose second chunk contains
  `ESC[2J` (erase screen). That erase is why the first implementation lost the seed — it had been
  processed into the live grid, and the erase removed it before the next flush could save it. The
  fix parks restored rows in scrollback, where an erase cannot reach them.
- **Reaching them is ordinary scrolling.** The after-scroll frame is the proof the gate asks for:
  the status bar reports `idle scroll 22/22`, and the visible rows include `history-row-1` through
  `history-row-12`, `END-OF-FIRST-RUN-MARKER`, the old prompt, and then the new banner and prompt.
  No `read` command or debug view was used; this is the GPUI terminal the user sees.
- **The rows are plain text.** Colours and styling are not kept; the old transcript renders in the
  terminal's default foreground. That is the documented limit of the plain-text store.

## What the captures do and do not prove

The captures prove the engine-pane path on the real surface: a durable pane record, a real `cmd`
process, a real 5 s persistence flush, a forced kill of both the shell and the daemon, a fresh
daemon and shell, and a wheel-scrolled view of the kept rows. They do **not** prove the daemon
registry's own path — that is covered by the `orion-rt` probe below, which reads and attaches to a
terminal whose process ended during the previous daemon's lifetime. The seeded pane is disclosed
rather than implied: clicking New thread is not part of this capture because the point is the
restore, not pane creation.

## The `orion-rt` attach probe (runtime layer)

`G:\Temp\tmp\opencode\probe-history.ps1`, run against the rebuilt binaries with
`ORION_RUNTIME_SESSION=evidhistory`. It spawns a short-lived terminal in one daemon, kills that
daemon, starts a second one, and asks the second daemon what the terminal said:

```
== spawned ==
9c7a2968
address \\.\pipe\orion-runtime-evidhistory:9c7a2968
== wait ==
ended
exit: 0
address: \\.\pipe\orion-runtime-evidhistory:9c7a2968
== read before restart ==
orion-kept-line
== list after restart ==
id	name	parent	status	cwd
9c7a2968	printer	-	exited(0)	C:\rust-projects\orion
== read after restart ==
orion-kept-line
== attach after restart ==
orion-kept-line
the terminal has already ended (exit 0); use `orion-rt read 9c7a2968 --lines 200` to see what it said.
== terminal id: 9c7a2968 ==
```

The second daemon has no process for `9c7a2968`; it answers from
`terminals.json` plus `history\9c7a2968.txt`. `read` uses the `terminal-read` fallback
(`runtime/daemon.rs:623-636`), and `attach` prints the kept history before the ended notice
(`bin/orion_rt.rs:537`). The same restart test exists at the registry level:
`a_restart_remembers_what_an_ended_terminal_said` (`runtime/registry.rs:1163`).

## What shipped

### One retention rule for both layers

- **`crates/orion-core/src/history.rs`** (new module, `pub mod history;` at `crates/orion-core/src/lib.rs:6`).
  `MAX_LINES = 5_000` (`:12`) and `MAX_BYTES = 8 * 1024 * 1024` (`:15`) are the reference caps.
  `bounded` (`:18`) drops the oldest whole rows until both caps hold, cuts multibyte text on a
  character boundary, and is idempotent; `tail` (`:27`) is the read-side view that never exceeds the
  same caps. Six unit tests include `the_caps_match_the_reference` (`:88`) and
  `a_document_over_the_byte_cap_keeps_whole_rows_and_its_tail` (`:123`). Both writers call this one
  function, so the daemon and the engine cannot disagree about what is kept.

### Runtime daemon terminals

- **`runtime/persist.rs`**: `save_history` (`:93`) trims through `history::bounded` and writes
  atomically to `history\<sanitized id>.txt`; `load_history` (`:103`) trims an old file on read;
  `forget` (`:114`) removes the screen and history together. Tests: `a_saved_history_is_read_back`
  (`:232`), `saved_history_is_trimmed_to_the_retained_cap` (`:249`), and the path-escape case
  (`:268`, `:302`).
- **`runtime/registry.rs`**: the registry writes each live terminal's `history()` with the records
  (`:143-151`) and again on a clean `Drop` (`:221-248`). The last run's records are remembered
  (at most 32, `MAX_REMEMBERED` at `:45`) so `list` still names a terminal whose process went away;
  `saved_history` (`:518`) is the file read that the daemon falls back to.
- **`runtime/daemon.rs`**: `history_task` (`:191-198`) flushes the engine's histories every 5 s
  because the desktop app may start the daemon detached and a kill never runs `Drop`; the task is
  aborted on `shutdown` (`:221`). `terminal-read` (`:623-636`) answers from the live terminal when
  there is one, otherwise from `saved_history` trimmed by `history::tail`.
- **`bin/orion_rt.rs`**: `read` asks for `MAX_LINES` and `attach` prints persisted history before the
  ended notice (`:537`), which is what the probe transcript above exercises.

### Engine panes (the UI's terminals)

- **`engine/store.rs`**: `save_pane_history` (`:224`), `load_pane_history` (`:242`), and
  `forget_pane_history` (`:248`) keep `history\<sanitized pane id>.txt` beside `workspaces.json`,
  trimmed by the same rule. Tests: `a_pane_history_survives_a_write_and_read` (`:617`),
  `a_pane_history_is_trimmed_and_can_be_forgotten` (`:632`), `a_pane_id_cannot_escape_the_history_directory`
  (`:653`).
- **`engine/pane.rs`**: `history_text` (`:343`) reads the newest `MAX_LINES` rows as plain text;
  `seed_history` (`:357`) normalises line endings, feeds the words into the screen, then emits one
  blank screen of line breaks so the words land in scrollback — the fix for the `ESC[2J` erase.
- **`screen.rs`**: `attach_history` (`:387`) returns the scrollback rows above the live screen,
  trimmed by `history::bounded`, followed by a blank screen of breaks so a fresh client's own grid
  scrolls them into its scrollback. `Pane::attach` sends this as a `pty-data` frame **before** the
  repaint (`engine/pane.rs:428`), so a reopened window can wheel to the old rows immediately.
- **`engine/route_table.rs`**: `save_histories` (`:3312`) writes each pane whose screen revision
  changed, skips unchanged panes, drops entries for closed panes, and returns rather than waiting
  when a handler holds the session write lock (the timer retries). The daemon calls it every 5 s
  (`runtime/daemon.rs:192`), and `save()` calls it once (`route_table.rs:3303`). `restore` seeds a
  spawned pane from its saved history (`:3633-3636`); an in-place `restart_pane` carries the previous
  screen's text forward with `seed_history` (`:3468`, `:3534`); the close paths forget the file
  (`:1383`, `:1462`, `:1794`).
- **The route-level gate**: `a_restart_restores_the_scrollback_a_shell_pane_had`
  (`engine/route_table.rs:5863`) starts a real `cmd` pane, has it print `orion-history`, saves the
  histories, drops the routes, reopens them on the same directory, restores, waits until the new
  shell's second banner is on screen (so the `ESC[2J` has happened), asserts the marker is still in
  `history_text()`, then attaches a fresh sink and asserts the replay contains the marker. The last
  assertion is what makes the attach preamble a contract rather than an implementation detail.

## Retention and navigation

- Kept: the newest **5,000 rows**, and never more than **8 MiB**, per terminal, oldest rows first.
  The live in-memory screen keeps its own 10,000-row ring during a session (`screen.rs:19`); the
  persisted document is the bounded subset, so restoring cannot grow without limit.
- Navigation today is the terminal's wheel and scrollbar. The reference's keymap
  (`Shift+PageUp`/`Shift+PageDown`, `Ctrl+Shift+Home`/`End`, `Ctrl+Shift+A`, `Ctrl+Alt+]`/`[`) is not
  added in this milestone; that is recorded as deferred rather than implied. The capture's
  `idle scroll 22/22` indicator is the current navigation surface.
- Flush cadence: the daemon's engine history task runs every 5 s and the runtime registry writes on
  record changes and on a clean drop. A hard kill can therefore lose at most the last 5 s of output
  in an engine pane; everything already flushed survives.

## Test evidence

All commands were run by the orchestrator on Windows with
`CARGO_TARGET_DIR=G:\Temp\rust\target` from `C:\rust-projects\orion`, on the branch state that
produced the captures.

| Command | Result |
| --- | --- |
| `cargo fmt --all --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test -p orion-core --lib` | 411 passed, 0 failed |
| `cargo test -p orion-core --test wire_shapes` | 19 passed, 0 failed |
| `cargo test -p orion-ui --lib` | 535 passed, 0 failed |

The targeted gate tests are the persist round trips above, the registry restart test
(`runtime/registry.rs:1163`), the route-level reopen and attach test (`engine/route_table.rs:5863`),
and the six `history.rs` unit tests. The known host-environment failure
`agent_smoke::claude_draws_a_grid_and_its_tree_dies_with_the_pane` is unchanged: the host `claude`
CLI is broken under Node 26, and this milestone does not touch agent launching. No agent is needed
for terminal history; the captured pane is a real shell.

## Known limitations / deferred

- **Plain text, not a terminal image.** Colours, styles, cursor position, and alternate-screen state
  are not kept. A restored transcript renders in the current theme's default foreground. The file is
  a readable document, not an ANSI replay.
- **The old rows are in scrollback, not reprinted on the visible screen.** A restarted shell owns a
  fresh screen; the kept transcript sits immediately above it. The after frame shows the banner and
  the after-scroll frame shows the history — both are the intended state, and the second is the
  evidence that the history is reachable.
- **A hard kill loses at most 5 s of the newest engine output**, because the engine flush is a
  timer. A clean daemon stop/drop writes immediately; the timer exists precisely because the desktop
  app may kill a detached daemon.
- **The reference keymap is deferred.** Wheel and scrollbar reach the history today; the key
  bindings listed above are not wired.
- **Runtime screens still have no reader.** `save_screen` still writes `screens\<id>.ansi` on drop,
  but nothing consumes those files; `terminal-read` uses the history file instead. The screen file is
  left in place for a future visual replay rather than being removed in this milestone.
- **No cross-device sync.** History is local to the data directory, consistent with the local-first
  invariant.

## Telemetry check

No network call, analytics, or outbound telemetry was added. The new I/O is entirely local: two
directories of bounded text files (`<runtime dir>\history\`, `<data dir>\history\`), one timer in the
daemon, and the existing local wire frames (`terminal-read`, `pty-data`, `pane-geometry`). No
provider API is contacted, no credential is read, and nothing is reported anywhere.

## Verdict

The milestone 5 gate passes. Terminal scrollback is saved as bounded plain text for both the
runtime daemon's terminals and the engine's panes, survives a forced kill and a daemon restart,
is seeded back into a reopened pane's scrollback, and is replayed to a fresh client before the live
screen so the wheel can reach it. The persist round trips, the registry restart test, the route-level
reopen-and-attach test, and the `orion-rt` read/attach probe are green; the three captures record the
before, the post-restart screen, and the restored rows one scroll away. The limits are stated rather
than hidden: plain text loses styling, a hard kill can lose the last 5 s, and the reference keymap is
still deferred.
