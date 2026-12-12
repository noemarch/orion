# Item 10b — MCP read-only MVP (2026-12-12)

Item 10b of `docs/parity-plan.md` (the MCP slice of deferred item 10, after the 10a device
foundation at `8aa4c29`). Branch `item-10b-mcp-readonly`, cut from `main` at `8aa4c29`; this slice
is not merged and not pushed — the orchestrator merges after verification.

## Scope and decisions

- **Transport:** Streamable HTTP at `POST /mcp` on the existing `orion serve` Axum gateway — no
  new listener, no new network surface. Hand-rolled minimal MCP JSON-RPC 2.0 over `serde_json`
  (already a dependency): methods `initialize`, `ping`, `tools/list`, `tools/call`, plus any
  notification (no `id`), notably `notifications/initialized`, answered `202` with no body.
  `GET /mcp` answers `405` with a JSON-RPC error — the documented MVP limitation (no
  server-initiated stream; notifications ride POST responses, and a notification-only batch is
  also a bare `202`).
- **Stateless:** no `Mcp-Session-Id` is issued or required back; each POST is self-contained.
- **Auth (user-approved, no OAuth):** the Item 10a device-token bearer gate, reused exactly.
  `POST /mcp` is registered behind that gate (`auth::requires_auth("/mcp")` is true with no
  exemptions, so gate-on + bad/no credential is `401` exactly like the `/api` routes). The caller
  is resolved once per HTTP request via the gateway's `resolve_caller` — owner token = drive,
  paired device token = its stored role, gate-off/no-token = local drive — and a JSON-RPC batch
  never re-resolves (the device `last_seen_at` touch still happens once per request). No credential
  material is logged; only role/via labels flow into tool payloads.
- **No write tools in this slice:** every tool is `readOnlyHint=true`, `destructiveHint=false`,
  `idempotentHint=true` (`openWorldHint=false`), for every caller — a `watch` token can never gain
  a write here, and even the owner/drive callers get reads only. MCP write operations are item
  10c, next. Tool data comes only from existing engine GET routes via
  `Engine::http_as(method, path, body, caller_role, via)`, so the 10a watch enforcement applies
  unchanged (every internal call is a safe GET).
- **No new crates:** `Cargo.toml`/`Cargo.lock` untouched (no `rmcp`); no telemetry, analytics, or
  outbound calls. `DESIGN.md` untouched.

## Protocol details

- `initialize` negotiates by echoing the client's `protocolVersion` when it is one of
  `2025-06-18`, `2025-03-26`, `2024-11-05`, otherwise answering the newest supported
  (`2025-06-18`); it returns `capabilities.tools` and `serverInfo` (`name: "orion"`, crate
  version).
- Unknown method → JSON-RPC `-32601`; unknown tool → `-32602` (chosen over a tool-result error
  and documented here); missing/invalid tool arguments (tool name, `pane_id`) → `-32602`;
  unparseable body → `-32700` with HTTP 400; malformed request object → `-32600`.
- Tool results are MCP text content blocks (`content: [{type: "text", text: <json>}]`); an
  engine failure rides the tool result as `isError: true`, not a JSON-RPC error.
- JSON-RPC batches are answered with a response array (notifications skipped).

## Tools shipped

| Tool | Engine route (as resolved caller) | Payload |
| --- | --- | --- |
| `orion_health` | `GET /api/health` | The health body, whose `auth.role`/`auth.via` come from the resolved caller (never hardcoded). |
| `orion_list_workspaces` | `GET /api/session` | `snapshot.workspaces` (id, label, focused, pane/tab counts, aggregate status). |
| `orion_list_agents` | `GET /api/session` | `snapshot.agents` projected to pane id, workspace, tab, agent/agent kind, status, focused, model — no prompts or secrets. |
| `orion_get_transcript` | `GET /api/pane/conversation?pane_id=…` | The newest `tail` turns (default 20, max 100; `pane_id` required, `agent_id`/`session_id` accepted as aliases), serialized-payload capped at 64 KiB by dropping oldest turns, with `total_turns`/`truncated` reported. |
| `orion_list_devices` | `GET /api/devices` | Defensively projected to id, label, role, `paired_at`, `last_seen_at` only — no token hashes or secret material even if the route changes. |
| `orion_get_pane_usage` | `GET /api/pane/usage?pane_id=…` | The per-pane usage body. (No clean summary/list usage route exists, so this per-pane tool replaced the candidate `orion_list_usage`.) |

## Auth matrix (verified)

| Caller | `POST /mcp` | `GET /mcp` | Tool reads | Health role/via reported |
| --- | --- | --- | --- | --- |
| Owner token | allow | 405 | all six read-only tools | `drive` / `owner` |
| `drive` device token | allow | 405 | all six read-only tools (**no writes in 10b**) | `drive` / `device` |
| `watch` device token | allow | 405 | all six read-only tools (safe GETs only) | `watch` / `device` |
| No credential, gate disabled | allow (local) | 405 | all six read-only tools | `drive` / `local` |
| No/invalid credential, gate enabled | **401** | **401** | — | — (health route itself keeps its historical anonymous answer) |

## What shipped (files)

- `crates/orion-core/src/bin/orion.rs` — `/mcp` routes on the gateway, auth-gated exactly like
  `/api`, caller resolved once per POST; hand-rolled MCP dispatch (`initialize`/`ping`/
  `tools/list`/`tools/call`, notifications, batches); the six tools above over `Engine::http_as`;
  unit tests for initialize negotiation, the all-read-only `tools/list`, unknown tool/method
  errors, notification/batch handling, caller reporting, and device-secret hygiene.
- `crates/orion-core/src/engine/auth.rs` — `requires_auth("/mcp")` (no exemptions) plus its test.
- `crates/orion-core/tests/serve_smoke.rs` — `serve_mcp_readonly_tools_behind_the_device_token_gate`:
  owner starts pairing → watch token → `initialize` + `notifications/initialized` (202, empty) →
  `tools/list` all read-only → `orion_health` reports watch/device → `orion_list_devices` clean →
  `GET /mcp` 405 with a JSON-RPC error → no-credential and bad-credential POSTs are 401.
- Docs: one CHANGELOG bullet under `## 0.1.0`; parity-plan Item 10 updated (10a done, 10b done,
  10c next); this evidence doc.

## Tests and gates (Windows, `CARGO_TARGET_DIR=G:\Temp\rust\target`, cargo from `G:\Temp\rust\home\bin`, cwd workspace root)

| Command | Result |
| --- | --- |
| `cargo fmt -p orion-core -- --check` | clean (exit 0) |
| `cargo clippy -p orion-core --all-targets -- -D warnings` | clean (exit 0) |
| `cargo test -p orion-core --lib` | 449 passed, 0 failed |
| `cargo test -p orion-core --test serve_smoke` | 4 passed, 0 failed (incl. the new MCP gate test) |
| `cargo test -p orion-core --bin orion` | 9 passed, 0 failed (4 pre-existing incl. caller classification + 5 new MCP dispatch tests) |

## Known limits

- **POST-only, stateless:** `GET /mcp` is a 405 JSON-RPC error, there is no server-initiated
  stream and no `Mcp-Session-Id`; notifications ride POST responses (a lone notification is a
  bare `202`).
- **No write tools:** even owner/drive callers are read-only over MCP in this slice; item 10c adds
  write operations, and a `watch` token must never gain them.
- **Transcript is capped:** tail-limited (default 20, max 100 turns) and 64 KiB serialized, with
  truncation reported rather than silent.
- **Usage is per-pane:** there is no summary usage route, so `orion_get_pane_usage` names a pane
  instead of the candidate summary tool.
- No OAuth, no new crates, no new listeners, no telemetry or outbound calls; `DESIGN.md` and
  `Cargo.toml`/`Cargo.lock` untouched.
