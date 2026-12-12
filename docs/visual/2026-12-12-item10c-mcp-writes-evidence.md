# Item 10c — MCP write operations (core agent control) (2026-12-12)

Item 10c of `docs/parity-plan.md` (the MCP write slice of deferred item 10, after the 10b
read-only MVP at `f757cd5`). Implemented in the main checkout on top of `f757cd5`
("Docs: record Item 10b MCP read-only MVP…") and left **uncommitted** for verification;
baseline `git status` showed only the five pre-existing host edits
(`AGENTS.md`, `DESIGN.md`, `GLOSSARY.md`, `README.md`, `scripts/check-named-tests.ps1`) plus
untracked `.ak/`, `.impeccable/`, `.opencode/`. `DESIGN.md` was not touched (its diff still
shows only the pre-existing §1 host hunk). No new crates: `Cargo.toml`/`Cargo.lock` untouched.

## Scope and decisions

- **Core agent control only:** exactly three write tools — `orion_send_prompt`,
  `orion_start_agent`, `orion_stop_agent`. No `orion_create_workspace`, no general
  `orion_close_pane`, and no other writes; the six Item 10b read tools are unchanged for
  every caller, `watch` included.
- **Existing routes only**, ridden through `Engine::http_as(method, path, body, caller_role,
  via)` as the resolved caller, exactly like the reads — handlers are never called directly
  and no new engine route was added:

  | Tool | Engine route | Arguments forwarded |
  | --- | --- | --- |
  | `orion_send_prompt` | `POST /api/pane/message` | `pane_id` (with `agent_id`/`session_id` aliases, as in 10b) + `text` (with `prompt` alias); empty/missing text → `-32602` before any engine call |
  | `orion_start_agent` | `POST /api/tab/create` (starts an agent in an *existing* workspace) | `workspace_id` + one known non-shell agent kind (`agent`, aliases `agent_kind`/`kind`, or an `{kind}` object; anything else → `-32602`) + optional `name`, forwarded as `agent.name`. The route has no initial-prompt field, so there is no prompt argument — send one afterwards with `orion_send_prompt` |
  | `orion_stop_agent` | `POST /api/pane/close` | `pane_id` (aliases as above) + **required `confirm: true`** |

- **Gap recorded, not invented around:** there is no interrupt-only engine route
  (`Pane::interrupt` exists but no HTTP route exposes it), so stop maps to the existing kill
  route, `POST /api/pane/close` — dropping the pane ends its whole process tree, and the
  pane (and its tab/workspace scaffolding, if last) is gone. The tool description says so.
- **Destructive confirmation:** `orion_stop_agent` without `"confirm": true` is refused at
  the MCP layer with JSON-RPC `-32602` (the documented choice, like every other
  invalid-params refusal here) **without calling the engine**. Annotations are honest:
  `readOnlyHint=false`, `destructiveHint=true`, `idempotentHint=false`. Send/start are
  `readOnlyHint=false`, `destructiveHint=false`, `idempotentHint=false`.
- **Drive/owner only:** an explicit MCP-layer role check refuses any non-`drive` caller for
  all three writes before argument validation or any engine call, returning a tool result
  with `isError: true` and the engine's 403 `forbidden` payload shape ("This watch device
  is read-only; MCP write tools require a drive device or the owner token.").
  `Engine::http_as` would refuse the POST with its own 403 besides — belt and braces, one
  clear error at the MCP layer. Unknown tool (`-32602`) and unknown method (`-32601`)
  behaviour from 10b is unchanged.
- **No secrets:** no tokens or payloads are logged; errors carry only the fixed messages
  above and the engine's own error bodies. No new logging, no new crates, no new listeners.

## Auth matrix for writes (verified)

| Caller | Read tools (10b) | `orion_send_prompt` / `orion_start_agent` | `orion_stop_agent` |
| --- | --- | --- | --- |
| Owner token (`drive`/`owner`) | allow | allow | allow only with `confirm: true`; otherwise `-32602`, engine not called |
| `drive` device token | allow | allow | allow only with `confirm: true`; otherwise `-32602`, engine not called |
| `watch` device token | allow (unchanged) | **refused** — `isError` tool result, `forbidden` payload, engine not called | **refused** — same, even with `confirm: true` |
| No credential, gate disabled (`drive`/`local`) | allow | allow (local drive, as resolved by the gateway) | allow only with `confirm: true` |
| No/invalid credential, gate enabled | **401** | **401** (`POST /mcp` gate, unchanged) | **401** |

## What shipped (files)

- `crates/orion-core/src/bin/orion.rs` — the three write tools in `mcp_tools_list` with
  `inputSchema`s (required fields marked; `confirm` is a required boolean in the stop
  schema) and honest annotations; MCP-layer drive-only refusal; argument validation
  (non-empty text, known non-shell agent kind via `AgentKind::from_wire`, pane/workspace
  ids); dispatch over the existing POST routes above; updated `initialize` instructions.
  Unit tests: the `tools/list` test now asserts the six reads stay read-only and the three
  writes carry the annotations/schema above (and that no create-workspace/close-pane tool
  exists); new tests prove watch refusal for all three writes, `-32602` validation before
  the engine (invalid/shell kind, empty text, missing ids), and the stop confirm rule
  (missing/false → `-32602`; with `confirm: true` the engine's own `pane_not_found` tool
  error proves the call now reaches it).
- `crates/orion-core/tests/serve_smoke.rs` — the 10b gate test's `tools/list` expectations
  updated to nine tools with per-tool annotations; new
  `serve_mcp_write_tools_behind_the_device_token_gate`: owner pairs a `watch` and a `drive`
  device → watch writes refused (`forbidden`, `isError`) while watch `orion_health` still
  works → no-credential write call is 401 → the owner opens a fixture workspace → via MCP
  as the drive device, `orion_start_agent` starts a pane in it, `orion_send_prompt`
  delivers (non-error), `orion_stop_agent` without confirm is `-32602` with the pane
  provably still in `GET /api/session`, and with `confirm: true` it succeeds and the pane
  is gone → the fixture pane is closed via REST (cleanup). The agent-flow half follows the
  repo's agent-smoke pattern: it picks a PATH agent (`opencode` preferred, else `claude`)
  and skips with a printed line if none exists (on this host it ran — confirmed under
  `--nocapture` with no skip line).
- Docs: one CHANGELOG bullet under `## 0.1.0`; parity-plan Status + Deferred updated (10c
  done with the scope, confirm-arg, and drive-only decisions); this evidence doc.

## Tests and gates (Windows, `CARGO_TARGET_DIR=G:\Temp\rust\target`, cargo from `G:\Temp\rust\home\bin`, cwd workspace root)

| Command | Result |
| --- | --- |
| `cargo fmt -p orion-core -- --check` | clean (exit 0) |
| `cargo clippy -p orion-core --all-targets -- -D warnings` | clean (exit 0) |
| `cargo test -p orion-core --lib` | 449 passed, 0 failed |
| `cargo test -p orion-core --test serve_smoke` | 5 passed, 0 failed (4 pre-existing incl. the updated 10b MCP gate test + 1 new MCP write gate test) |
| `cargo test -p orion-core --bin orion` | 12 passed, 0 failed (9 pre-existing, with the `tools/list` test updated, + 3 new write-tool dispatch tests) |

## Known limits

- **POST-only transport inherited from 10b:** `GET /mcp` stays a 405 JSON-RPC error; there
  is no server-initiated stream.
- **No sessions:** still stateless — no `Mcp-Session-Id` is issued or required; each POST
  is self-contained and the caller is resolved once per HTTP request.
- **Start has no prompt argument:** the existing tab-create route takes no initial prompt,
  so a first prompt is a separate `orion_send_prompt` call.
- **Stop is close:** with no interrupt-only route in the existing API, `orion_stop_agent`
  ends the pane and its process tree (and the tab/workspace scaffolding if it was last) —
  it does not merely interrupt the current turn.
- No OAuth, no new crates, no new routes, no new listeners, no telemetry or outbound calls;
  `Cargo.toml`/`Cargo.lock` and `DESIGN.md` untouched.
