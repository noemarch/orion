# Usage — provider usage from local state in the footer (2026-12-07)

Milestone 8 of `docs/parity-plan.md` (gate at `docs/parity-plan.md:94-95`). The branch is
`feat/usage`, cut from `main` at `26eb574`. The gate asks for three things: a fixture test for
quota parsing, a footer screenshot recorded here, and an audit grep proving no network dependency
was added. The footer shows provider usage windows read from **local agent state only** — no
outbound call of any kind.

## Captures

| File | Window | Shows | Bytes |
| --- | --- | --- | --- |
| `screenshots/2026-12-07-usage-footer.png` | 1280×800 | the real Orion window over a seeded `opencode` pane: status bar bottom-right reads `OpenCode session · 19k tok · $0.00 · Orion 0.1.0` | 35,306 |

Read back at exactly 1280×800. The session behind the footer is real: the fixture pane's working
directory (`G:\Temp\tmp\opencode`) binds the host's own OpenCode store, whose first session for
that directory holds three messages and roughly 20k tokens.

## Capture setup (real window, real local state)

- Binary: `G:\Temp\rust\target\debug\orion-ui.exe` and `orion.exe`, rebuilt from `feat/usage`
  (`cargo build --workspace`, exit 0).
- Script: `G:\Temp\tmp\opencode\evidsource\capture-usage.ps1` (outside the workspace), derived
  from the milestone 6/7 capture scripts. It finds the Orion window by exact title, resizes the
  client area to exactly 1280×800, and grabs the client rectangle with `Graphics.CopyFromScreen`.
  An earlier looser title match (`-match 'Orion'`) had grabbed a neighbouring OpenCode window;
  the script now requires the exact title `Orion` and logs every candidate.
- Isolation: `ORION_DATA_DIR=G:\Temp\tmp\opencode\evidsource\usage-data`,
  `ORION_RUNTIME_SESSION=evidusage`, `GPUI_DISABLE_DIRECT_COMPOSITION=1`, `RUST_LOG=warn`.
  `preferences.json` sets the dark theme, comfortable density, and a 1280×800 window.
- The pane is seeded: one `opencode` pane in `G:\Temp\tmp\opencode`, chosen because its bound
  session is short enough (3 messages) that the transcript fits the window; the pane's first
  session in the real `opencode.db` carries the tokens the footer aggregates.
- Waits 9 s so the sidebar's 5 s poll and the footer refresh have both run, then captures.

## A bug the captures found

The first capture showed the fallback `usage unavailable locally`. The real `opencode.db` stores
`session_v2.directory` with forward slashes (`C:/rust-projects/orion`), but the reader queried
the pane's exact Windows path (backslashes), so the OpenCode session never bound on this host.
`open_at` (`crates/orion-core/src/engine/introspect/opencode.rs:103-119`) now tries both the
native path and the slashed form with the same existing binding query — no new binding was
added. The fix also repairs conversation binding: the capture's transcript renders the bound
session's turns, where before it could not.

## What shipped

### One read route (`GET /api/pane/usage`)

- `crates/orion-core/src/engine/route_table.rs:179` arms the route; `pane_usage` (`:2550`)
  resolves the pane from `pane_id`, passes `pane.visible_text()` like the conversation handler,
  and answers **200** for every known pane: `{status:'quota',kind:'quota',…}` for Codex,
  `{status:'ok',kind:'tokens',…}` for Claude/OpenCode, or
  `{status:'unavailable',reason:'unsupported_provider'|'no_session_bound'|'no_usage_recorded'|'stale'}`.
  A missing `pane_id` is the house 400; an unknown pane is 404.
- `TranscriptManager::usage` (`crates/orion-core/src/engine/transcript_manager.rs:386`) reads
  only through the reader the manager already bound for the conversation — there is no second
  cwd-only lookup. The answer carries the bound `session_id`. Results are cached 30 s keyed by
  (pane, session, path, offset/len+mtime); `remove_pane` drops the reader and its cache.
- Counters accumulate inside each reader's existing incremental ingest, separate from the
  retained turns (which are trimmed): Claude sums `message.usage` respecting its
  sidechain/meta exclusions with cache tokens reported separately; Codex records the last
  `token_count` event's `rate_limits` (`primary`/`secondary`), with a bounded 4 MiB backwards
  tail-scan of the bound rollout as fallback behind the cache; OpenCode accumulates tokens by
  sequence and reads the bound session's persisted `cost` with one read-only single-row query
  (`session_v2.cost` — verified present and non-null on this host's real database; dollars are
  shown for OpenCode only, never for Claude/Codex, and there are no pricing tables).
- Pure parsers live in `crates/orion-core/src/engine/introspect/usage.rs`:
  `claude_entry_tokens` (`:75`), `codex_quota_from_entry` (`:94`),
  `last_codex_quota_in_lines` (`:132`), `opencode_entry_tokens` (`:153`),
  `opencode_cost_from_value` (`:168`).

### The footer (`crates/orion-ui/src/app.rs`)

- `refresh_local_status` also fetches `GET /api/pane/usage?pane_id=<focused>` on the existing
  ~5 s sidebar cadence and caches `cached_usage`/`cached_usage_aria` (`:141-143`). The status
  bar slot (`global-status-cost`) renders the cached string, or the honest fallback
  `usage unavailable locally` when the answer is unavailable.
- Copy is self-labeling, per the design review: Codex `Codex 5h · 42% used · resets 14:30`,
  Claude `Claude session · 1.2M tok (not quota)`, OpenCode `OpenCode session · 84k tok · $1.23`.
  A bare percent or dollar figure is treated as a defect. Exact figures ride in the aria label.

## Test evidence

All commands were run on Windows with `CARGO_TARGET_DIR=G:\Temp\rust\target` from
`C:\rust-projects\orion`, on the branch state that produced the capture.

| Command | Result |
| --- | --- |
| `cargo fmt --all --check` | exit 0 (after `cargo fmt --all`) |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test -p orion-core --lib` | 426 passed, 0 failed |
| `cargo test -p orion-core --test wire_shapes` | 21 passed, 0 failed |
| `cargo test -p orion-ui --lib` | 539 passed, 0 failed |

Targeted gate tests (all green before the full run):

- `cargo test -p orion-core --lib usage` → 4 passed (Codex quota last-event-wins and
  missing-event path, Claude usage sums with sidechain/meta excluded, OpenCode token/cost
  mapping).
- `cargo test -p orion-core --test wire_shapes the_usage_route` → 1 passed (400 without
  `pane_id`, 404 for an unknown pane, 200 `unsupported_provider` for a shell pane).
- `cargo test -p orion-ui --lib usage` → 1 passed
  (`usage_labels_are_self_labeling_with_exact_aria_figures`).
- `cargo test -p orion-core --lib introspect::opencode` → 6 passed (the slash-candidate
  binding fix).

The known host-environment failure
`agent_smoke::claude_draws_a_grid_and_its_tree_dies_with_the_pane` is unchanged: the host
`claude` CLI is unusable under Node 26. This milestone reads local state only and launches no
agent.

## Audit grep (no network dependency)

- `git diff -- '*Cargo.toml' '*Cargo.lock'` is empty: no dependency added or changed.
- `git diff -U0 -- crates/` contains no `reqwest`, `ureq`, `hyper`, `TcpStream`, or `http(s)://`
  addition. The only transport is the existing local `engine.http` runtime call the footer
  already made.

## Known limitations / deferred

- **Quota windows exist only for Codex.** Claude and OpenCode write no quota windows to local
  state; their footers show honest session token totals (`not quota`), never a percent.
- **Codex is absent on this host**, so the quota path is proven by fixture, not by a live
  session. Until a real Codex session exists locally, its footer stays
  `usage unavailable locally`.
- **Token totals are per bound session.** The inherited binding (OpenCode first session for a
  directory, Claude newest file) can collide when two panes share a directory; the copy labels
  the provider, not a precise per-pane promise.
- **Cost is OpenCode-only and may round to `$0.00`** (this host's sessions ran free models, so
  the persisted cost is genuinely 0). No dollars are ever shown for Claude/Codex.
- **pi/omo/omp/hermes/grok/cursor and shell panes** answer `unsupported_provider`; showing
  their unverified counters would be fabrication.
- **No usage explorer, sign-in, or retention store** (the reference aggregates 92 days across
  providers). Orion shows the focused pane's current local counters only.

## Telemetry check

No network call, analytics, or outbound telemetry was added. The new reads are local files and a
read-only SQLite query against the agent's own store, served over the existing local runtime;
the audit grep above proves no HTTP client entered the dependency graph.

## Verdict

The milestone 8 gate passes. The footer shows self-labeling provider usage — Codex quota windows
where a real `token_count` exists, Claude/OpenCode session token totals (OpenCode with its
persisted cost) — read incrementally from the readers already bound for the conversation, cached
server-side, and never invented. The fixture tests, the wire case, the footer capture over a
real bound session, and the empty network audit are all green. The limits are stated rather
than hidden: quota windows are Codex-only and fixture-proven on this host, token totals are not
quota, and unsupported providers stay honestly unavailable.
