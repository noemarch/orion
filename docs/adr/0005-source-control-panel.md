# 0005 Source Control panel

Context: The Orion desktop operator runs several agent CLIs in parallel across git worktrees. The Changes lens and the right Review column already show read-only diffs, but staging, committing, pushing and opening a pull request still mean leaving the app. The same operator can reach the engine from a remote client over the shared runtime wire, and a viewer paired with the `observe` role watches without acting. A superseded plan proposed `git2`/zed-git and a push-approval card. Those conflict with the current no-new-dependency rule and the wire rules, so this decision records the contract that actually ships.

Decision: Add one native Source Control mode to the right column and expose git operations as additive JSON over the existing `http` verb. Use the `git` CLI for status and mutation and the `gh` CLI for pull requests, both through `silent_command` with explicit argument arrays. Add no Cargo dependency, no runtime verb, no `PROTOCOL_VERSION` change, and commit none of this work.

## Affected user

The primary user is the interactive desktop operator. They read real repository identity, pick a changed-file row, and drive one state-driven primary action from the right column. Every remote side effect starts with an explicit click.

A remote operator reaches the same engine through `RuntimeClient` or the Axum gateway. Gateway clients are token-authenticated by `engine/auth.rs` with a constant-time compare and default to `Role::Interact`. They can opt into `Role::Observe` with a `role` frame.

The `observe`-role remote viewer is an affected user too. They can read `GET /api/git/status`, which is a read-only route and still reaches the handler. Any mutating `/api/git/*` POST is refused with `read_only` at `frame_dispatch.rs` before a handler or a git process runs. The panel stays visible to them, but its actions do nothing. In-process UI calls carry no connection, so `require_interact(None)` succeeds and the desktop operator is unaffected.

## Right-column Source Control mode

`RightColumnMode` in `shell_model.rs` gains a `SourceControl` variant beside `Review` and `Transcript`. The mode control cycles Review, Transcript, SourceControl. `OrionApp::new` constructs the `SourceControl` entity with the shared `Entity<ChangesView>`, and `attach_pane_inner` binds it to the current runtime and pane. The default stays Review, and the existing Review and Transcript bodies keep working. Switching modes or lenses preserves the selected row and the Message draft.

This wiring ships as described: `RightColumnMode` carries the `SourceControl` variant beside `Review` and `Transcript` in `shell_model.rs`, `app.rs` matches all three variants, `OrionApp::new` constructs the entity with the shared `Entity<ChangesView>`, `render` mounts it as the third right-column mode, and `attach_pane_inner` binds it to the runtime and pane through `SourceControl::attach`. Todo 6 added the mode and todo 7 the row-to-diff selection; both are in the shipped code.

The panel itself is shipped in `source_control.rs`. It observes the shared `ChangesView` for repository identity and row selection, and it pumps `GET /api/git/status` from `render` or an explicit attach, refresh, reconnect or Retry on the background executor. It does not start a second diff poll. Selecting a row calls `select_file_in_scope` on the shared `ChangesView`: staged rows select `RepoDiffScope::Staged`, unstaged and untracked rows select `RepoDiffScope::Workspace`, and an unknown area refuses rather than guessing.

## The seven IN action states

`PrimaryAction` in `source_control_entities.rs` is the complete set. `primary_action(&SourceControlState)` returns exactly one value from `StageAll`, `Commit`, `Push`, `Pull`, `Sync`, `CreatePr` or `None`. Each state has one test in that module.

| State | When it is chosen | Test |
| --- | --- | --- |
| `StageAll` | Any entry is not in the `staged` area | `primary_action_dirty_unstaged_selects_stage_all` |
| `Commit` | All entries are staged and the Message draft is non-empty | `primary_action_all_staged_with_message_selects_commit` |
| `Push` | Clean tree, upstream present, ahead greater than zero, behind zero | `primary_action_clean_ahead_selects_push` |
| `Pull` | Clean tree, upstream present, behind greater than zero, ahead zero | `primary_action_clean_behind_selects_pull` |
| `Sync` | Clean tree, upstream present, both ahead and behind greater than zero | `primary_action_clean_ahead_and_behind_selects_sync` |
| `CreatePr` | Clean tree, upstream present, ahead and behind both zero | `primary_action_clean_synced_selects_create_pr` |
| `None` | No repository, unavailable status, missing upstream, or a `[gone]` upstream with no counts | `primary_action_missing_upstream_selects_none_with_unavailable_copy` |

A tracked branch that is exactly in sync prints no `[ahead N, behind N]` bracket, so `parse_branch` in `engine/source_control.rs` reads that bare tracking header as zero ahead and zero behind. Those zeros are what make `CreatePr` reachable on a genuinely synced branch; a `[gone]` upstream prints no counts either and stays null rather than guessing.

`no_repository_is_unavailable_without_a_guessed_pr` covers the no-repository case as a second `None` fixture. An unavailable status never produces a guessed `CreatePr`. An unknown JSON field still parses under the same protocol version, and an unknown status letter maps to `RepoDiffStatus::Unknown` rather than a fabricated value.

`action_request` in `source_control.rs` maps each state to one route. `None` maps to no request at all, so no POST is fabricated from a missing action. `CreatePr` is the one state with explicit values: the panel shows Base branch, PR title and PR body inputs, and a draft missing any one of them sends nothing and says so in plain language, so `gh pr create` never receives an empty argument. The panel's `post` seam is called only from click handlers.

## Additive `/api/git/*` contract

`RouteTable::http` in `route_table.rs` owns these arms. `GET /api/git/status` takes the existing `pane_id` or `directory` query and returns the typed status payload from `engine::source_control::status`. The POST arms are `/api/git/stage`, `/api/git/unstage`, `/api/git/stage-all`, `/api/git/commit`, `/api/git/push`, `/api/git/pull`, `/api/git/sync` and `/api/git/create-pr`. `git_cwd` resolves the working directory from `pane_id`, `workspace_id` or `directory`. Each action returns `{ ok, action, ..., status }` with the same status payload, so a client reads one shape after every mutation. Failures come back through `api_error` and `git_error` with plain-language codes: `gh_unavailable`, `gh_unauthenticated`, `gh_rate_limited` and `gh_failed` each name one `gh` outcome, so the client never has to read a message to tell them apart.

The `http` arm of `frame_dispatch.rs` gates runtime-wire connections. When the method is mutating and the path starts with `/api/git/`, it calls `connections.require_interact(connection)` before the handler runs. `ConnectionRegistry::require_interact` returns `read_only` for `Role::Observe` and succeeds for `Role::Interact` or no connection. The test `git_routes_observe_refusal_never_calls_the_http_handler` proves the refusal reaches no handler and that a read-only GET still does.

No `session-changed` broadcast: `engine.rs` keeps a `mutating` allowlist for structure changes, and `/api/git/*` is deliberately absent from it. A git action changes repository state, not session structure. Remote panels refresh through the status endpoint's existing cadence. The wire test in todo 3 asserts that a git POST emits no `session-changed` frame while a later GET reflects the new state.

## Boundaries

No secret: `GitActionError` in `git_actions.rs` carries only static plain-language messages. A failing `gh` may print a token to stderr, and `classify_gh_failure` reads that stderr only to pick a variant. No stderr, token or URL reaches an error string, a log or a wire frame. `engine/auth.rs` compares tokens in constant time.

No auto-dispatch: `SourceControl::attach`, `refresh`, `reconnect` and `retry` issue GET only, and the `post` seam is reachable from click handlers alone, so no connection lifecycle event can send anything. The Message draft and the three PR values live in local `InputState`, and `draft_after_action` keeps the draft byte-for-byte after a failed action. This follows AGENTS.md 2.4 Draft Safety.

No protocol bump: the git data is additive JSON on the existing `http` verb. `PROTOCOL_VERSION` is unchanged, no runtime verb is added, and the diff and worktree response shapes are untouched. Serde ignores unknown fields through `#[serde(default)]` and `#[serde(other)]`, so an older client still parses a newer payload. This follows AGENTS.md 2.3 One Wire, Two Answers.

No commit on Orion's own repository: the panel performs git operations only on the repository the operator points it at, from an explicit click, and every `git` and `gh` call runs in that working tree. Orion's own source stays out of it.

## Why the CLI, not a git library

`git` and `gh` are external tools discovered on `PATH`, not Cargo dependencies. `silent_command` is the sanctioned process constructor in orion-core, and every call passes an explicit argument array with no shell wrapper. That keeps the no-new-dependency rule, avoids native build deps, and matches the bring-your-own-subscription model where the operator is already authenticated with `gh auth login`.

An injectable `CommandRunner` lets tests fake a missing `gh`, an unauthenticated exit and a rate-limit message without a live host. A library would add a second source of truth for repository identity. The status route reuses `engine::diff::repository` for branch and HEAD, so the panel and the diff routes report the same values.

Rejected alternatives: `git2` and zed-git were proposed in the superseded `docs/orion-pure-rust-plan.md`. They are rejected here because they add a native dependency and a second repository reader. A push-approval card is rejected as adjacent product surface outside the seven IN states. Neither is adopted by this decision.

## Explicitly deferred

Orca's `publish` state, its force-push variants and its in-progress states are out of scope. They add destructive remote side effects and a progress contract that the additive JSON shape does not carry. The approved audience for push and PR is the interactive operator, so these states stay out until a separate decision covers them.

Rate-limit breaker, retry policy and host fallback are deferred too. The shipped contract classifies a rate limit into `GhRateLimited` and shows a plain-language Retry affordance in the panel. A breaker or automatic retry would add hidden state and could repeat a remote side effect without a fresh click, which conflicts with the no-auto-dispatch boundary. Host fallback would add a new configuration surface. None is silently inherited from Orca.

## Consequences

- The right column has three modes, and the default remains Review.
- Every git mutation is a click on a runtime-wire connection with `Role::Interact`, or an in-process call with no connection.
- An `observe` viewer reads status but cannot mutate.
- Git actions do not repaint every client through `session-changed`; remote panels poll status.
- No new dependency, no WebView, no telemetry, no theme-token change, and no touch target below 44px.
- The seven IN states are the only primary actions. Adjacent Orca states need their own decision.
