# Changelog

One entry per shipped feature or fix. Newest first.

## 0.1.0

- Providers: static model catalog for Claude Code / Codex / OpenCode / Pi, pane-level model selection, in-place /model switch for Claude Code, --model flag carried into pane restarts
- Runtime: exclusive OS-held session lock (crash-safe, no stale PID), `ORION_BIN` / dev target-dir binary discovery, daemon start errors logged to the runtime log and surfaced in the Offline banner; stray root `install.sh` removed.
