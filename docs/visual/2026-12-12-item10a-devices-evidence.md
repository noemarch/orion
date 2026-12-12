# Item 10a — remote-access device foundation hardening (2026-12-12)

Item 10a of `docs/parity-plan.md` (the device-foundation slice of deferred item 10). Branch
`item-10a-device-foundation`, cut from `main` at `0dc9497`:

- `f4f134a` Backend: enforce watch/drive device roles at the gateway and engine
- `5eace82` UI: add Settings Devices page with two-click revoke
- this docs commit (CHANGELOG, this evidence, parity-plan, pairing wording)

No merge to `main` is part of this change; the orchestrator merges after verification.

## How to reach it

Desktop app → gear/Settings → **Devices** page (last in the settings sidebar): paired devices
(label · role · paired time · last-seen time), **Pair new device** (shows the 6-digit code and
its expiry), **Refresh**, and per-device **Revoke** (first click arms a Confirm/Cancel state;
only the confirming click revokes). `docs/pairing.md`'s "Settings → Devices → Pair new device"
steps are accurate as written against this page.

## Design choices

- **Enforcement point:** `RouteTable::http_as(method, path, body, caller_role, via)` in
  `crates/orion-core/src/engine/route_table.rs`, wrapped by `Engine::http_as`. A watch mutation
  is refused there (403 `forbidden`) before any handler runs, so the Axum gateway and every
  other HTTP caller share one choke point. The pre-existing `http()` signature is unchanged and
  means the local/drive caller, so in-process and daemon-socket callers (the GPUI shell via the
  `http` envelope, `orion-rt`, tests) keep today's semantics exactly. The `Runtime` trait is
  untouched.
- **Transport for the Devices page:** the existing typed runtime wire. The GPUI shell already
  reaches every REST route through `Runtime::http` (in-process `Engine` or `RuntimeClient` over
  the length-prefixed socket, per AGENTS.md §2.3 "One Wire, Two Answers"), and preferences use
  exactly that seam. The page therefore calls `GET /api/devices`,
  `POST /api/devices/pair/start`, and `DELETE /api/devices/{id}` through the runtime — no HTTP
  client, no protocol change, no framing change.
- **Scope model:** scope derives from role, nothing per-endpoint. `watch` = safe methods
  (GET/HEAD/OPTIONS) plus the credential-exchange routes; `drive` = read + write. The shared
  helper is `engine::auth::watch_may` / `watch_exempt_route` / `is_safe_method`, shared by the
  route table and frame dispatch.
- **Gateway caller resolution:** `orion serve` resolves the presented credential once per HTTP
  request / WS connect / SSE connect (`resolve_caller` in `crates/orion-core/src/bin/orion.rs`):
  owner token (`ORION_TOKEN`, constant-time compare) → drive/owner; paired device token →
  its stored role/device and a `last_seen_at` touch (`DeviceStore::touch`, constant-time over
  stored SHA-256 hashes as before); no credential configured → drive/local as today. Auth
  comparisons remain `subtle::ConstantTimeEq`; no token is ever logged or rendered (the engine
  stores only hashes and `GET /api/devices` never returns one).
- **WebSocket:** a watch device's connection is pinned to Observe at connect
  (`Engine::lock_connection_observe` → `ConnectionRegistry::lock_role_observe`). Its own `role`
  frames cannot upgrade it (`try_set_role_from_client` honours the lock and the ack names the
  effective role), `input`/`keys`/`submit` already required Interact, resize is already
  ignored for Observe, and the `http` frame envelope now refuses *every* mutating route for
  Observe connections (previously git-only), credential-exchange routes exempt. Read
  subscriptions (`attach`, snapshot, ping, GET http envelopes, SSE events) keep working.
- **Health:** `GET /api/health` (both the plain and `?scope=bridge` shapes) now reports the
  caller's resolved `role` and `via` instead of the hardcoded drive/local. The historical
  no-credential local answer is unchanged, so existing local clients see the same fields.
- **Revoke route:** `DELETE /api/devices/{id}` (real segment) now works in addition to the
  pre-existing literal `/api/devices/:id?id=…` spelling, which is retained. Revocation goes
  through `DeviceStore::remove`.

## Auth matrix

| Caller | GET / safe HTTP | Mutating HTTP | WS subscription / reads | WS input, keys, submit, mutating http frames | Start pairing (`pair/start`) | Exchange code (`devices/pair`) | Health reports |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Owner token (`ORION_TOKEN`) | allow | allow | allow | allow | allow | allow (route is unauthenticated by design) | `drive` / `owner` |
| `drive` device token | allow | allow | allow | allow | allow | allow | `drive` / `device` |
| `watch` device token | allow | **403** | allow (Observe-locked) | **refused** (`read_only`, handler never runs) | **403** | allow | `watch` / `device` |
| No credential, gate disabled (empty `ORION_TOKEN`) | allow (local) | allow (local) | allow | allow | allow | allow | `drive` / `local` |
| No/invalid credential, gate enabled | 401 (except health/auth/pair) | 401 | 401 | 401 | 401 | allow (exchange is the door in) | `drive` / `local` (historical anonymous answer) |

Notes: `POST /api/auth` and `POST /api/devices/pair` are the only watch-exempt mutations;
`pair/start` and `pairing-code` are deliberately *not* exempt (a watch device must not mint a
new device). Successful device-token auth advances `last_seen_at` once per HTTP request and
once per WS/SSE connect — never per WS frame.

## What shipped

- Backend (`f4f134a`): role-aware `http_as` enforcement + health role/via; `DeviceStore::
  role_for_token/touch/remove`; gateway caller resolution with touch; Observe-locked WS for
  watch devices; Observe read-only http envelopes in frame dispatch; real-segment device
  revoke. Files: `engine/auth.rs`, `engine/devices.rs`, `engine/connection_registry.rs`,
  `engine/frame_dispatch.rs`, `engine/route_table.rs`, `engine.rs`, `bin/orion.rs`,
  `tests/serve_smoke.rs`.
- UI (`5eace82`): Settings → Devices page in `crates/orion-ui/src/settings.rs` following the
  neighbouring pages' patterns (shared `SettingsStore`, `Runtime::http`, single-child render
  items, `debug_selector` ids `settings-device-pair`, `settings-devices-refresh`,
  `settings-device-pairing-code`, `settings-device-{id}`, `settings-device-revoke-{id}`,
  `…-confirm-{id}`, `…-cancel-{id}`). Buttons are ordinary tab stops inside the modal focus
  trap and carry the 44px touch target (`TOUCH_TARGET_PX` min height/width). One layout bug
  the element test caught: the kit's virtualized list measures items wider than the content
  column, so a flush-right row overflowed the panel (revoke bounds measured at x=1116px in a
  1280px window); rows are now capped to the content-column width and the test asserts the
  revoke control stays inside the panel bounds.
- Docs (this commit): one CHANGELOG bullet; this evidence; parity-plan Item 10a marked done
  with commit refs (rest of item 10 still deferred); `docs/pairing.md` expiry/role wording
  aligned with the page and backend (ten-minute codes).

## Tests and gates (Windows, `CARGO_TARGET_DIR=G:\Temp\rust\target`, cargo from `G:\Temp\rust\home\bin`)

| Command | Result |
| --- | --- |
| `cargo fmt -p orion-core -p orion-ui -- --check` | clean (exit 0) |
| `cargo test -p orion-core --lib` | 449 passed, 0 failed |
| `cargo test -p orion-core --test serve_smoke` | 3 passed, 0 failed (incl. new `serve_enforces_watch_read_only_and_owner_drive_access`: owner starts pairing → watch token → health says watch/device → watch POST is 403 → owner PUT is 200 → watch WS upgrades read-only) |
| `cargo test -p orion-core --test wire_shapes` | 21 passed, 0 failed |
| `cargo test -p orion-core --bin orion` | 4 passed, 0 failed (incl. `resolve_caller_classifies_owner_devices_and_local`) |
| `cargo test -p orion-ui --lib` | 550 passed, 0 failed |
| `cargo clippy -p orion-core -p orion-ui --all-targets -- -D warnings` | clean (exit 0) |

New tests: `auth::watch_may_read_but_not_mutate_except_credential_exchange`;
`devices::role_lookup_touch_and_remove_follow_the_token` (incl. stale `last_seen_at` advance);
`connection_registry::a_locked_observe_role_cannot_be_upgraded_by_the_client`;
`frame_dispatch::observe_http_mutations_never_reach_the_handler` (handler call-count proves
refusal-before-handler, plus locked-role upgrade attempt);
`engine::watch_callers_read_but_cannot_mutate_and_health_names_the_role` (real pairing flow,
drive + local/owner still write, `last_seen_at` advances through the API);
`engine::device_delete_accepts_the_real_id_segment`;
`settings::devices_parse_from_the_wire_body`, `settings::revoke_arms_before_it_removes_anything`,
and the element-tree test `settings::devices_page_lists_a_device_and_revokes_only_on_confirm`
(pair + revoke buttons ≥44px and inside the panel, first click arms without revoking, confirm
revokes in the engine and drops the row, Pair shows the code line).

## Known limits / deferred

- **The device chooses its own role at exchange time.** This is the pre-existing flow (the
  pairing code carries no role; `pair` reads `role` from the exchanging device's request,
  defaulting to drive). The Devices page says so next to the code. Letting the PC pin
  watch-vs-drive when it mints the code is the natural follow-up and would need the
  pairing-code exchange to carry the owner's choice.
- **No live push into the Devices page:** the list refreshes when the modal attaches and on
  the Refresh button (and after a revoke); a device that pairs while Settings is open appears
  on Refresh.
- **Anonymous health** with the gate enabled still answers the historical drive/local shape
  (it is the unauthenticated liveness route); presenting a device/owner bearer reports the
  real role.
- Client-chosen Observe connections (the `role` frame over the local wire) are now read-only
  on the http envelope as a whole, not just git — consistent with what Observe already meant
  for input, but a behaviour tightening for any hypothetical observe-mode writer.
- No screenshots were captured for this item; the element-tree test asserts the drawn bounds
  (sizes/positions/selectors) instead. No telemetry, no new outbound calls, no
  `tailscale funnel` anywhere; DESIGN.md untouched.
