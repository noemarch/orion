# Changelog

One entry per shipped feature or fix. Newest first.

## 0.1.0

- Terminal history: scrollback now survives a restart for both the runtime daemon's terminals and the engine's agent/shell panes - the newest 5,000 rows and at most 8 MiB per terminal are kept as plain text by one shared trimmer, flushed every 5 s in the daemon and saved with the session, seeded back into a reopened pane's scrollback, replayed to a fresh attach before the live screen so the wheel can reach it, and answerable through `orion-rt read`/`attach` even after the process has ended.
- Permission modes: a per-pane access mode (Supervised, Auto-accept edits, Auto, Full access) picked from the composer and composed onto the agent's own launch flag at spawn and restart; Claude Code gets `--permission-mode`, OpenCode gets `--auto` for Full access, every other provider stays Supervised, and a mode is offered only where its flag was verified; the choice is saved with the session, replaces any previous flag instead of stacking, and a live pane says `(on restart)` until the change actually lands
- Composer: attach files and folders as local path chips from the platform picker, a drop, or the clipboard; `@` lists the project's real files and folders plus the pane's threads, projects and models, and `/` lists the provider's commands; a send while the agent works queues behind the turn or steers into it, with a queue panel (Send now / Remove / Resume) and the chip row kept on sent turns.
- Threads: projects and threads with durable ids, an optional git worktree fixed at creation, one owning agent pane; the sidebar groups threads under their project; threads and their panes survive a daemon restart.
- Provider UI: composer model picker — dropdown of per-provider models on the previously-inert model affordance; live /model switch for Claude Code, on-restart switch for Codex/OpenCode/Pi; disabled when a provider has no known models
- Providers: static model catalog for Claude Code / Codex / OpenCode / Pi, pane-level model selection, in-place /model switch for Claude Code, --model flag carried into pane restarts
- Runtime: exclusive OS-held session lock (crash-safe, no stale PID), `ORION_BIN` / dev target-dir binary discovery, daemon start errors logged to the runtime log and surfaced in the Offline banner; stray root `install.sh` removed.
