# Source control — commit history, branch comparison, PR link and read-only PR view (2026-12-07)

Milestone 6 of `docs/parity-plan.md` (gate wording at `docs/parity-plan.md:81-82`). The branch is
`feat/source-control`, cut from `main` at `f4c46f3`. The gate asks for three things: `git_actions::`
tests, `wire_shapes` git cases, and a Review-column screenshot with a PR link recorded here. The
reference behaviour is `docs/reference/t3code/user/source-control.md` and `diffs.md`; Orion keeps its
own Review layout, and the panel lives in the existing right-column `SourceControl` mode.

## Captures

| File | Window | Shows | Bytes |
| --- | --- | --- | --- |
| `screenshots/2026-12-07-source-control-panel.png` | 1280×800 | the Source Control column: branch `bagtoad/split-gh-skill-references`, the commit list, the Compare field with `main`, and the Pull request section before a fetch | 45,352 |
| `screenshots/2026-12-07-source-control-compare.png` | 1280×800 | the Review column after Compare: header `5d1f937 vs 953c815`, scope `Commit changes`, `+2 -0`, the `src.txt` `A` card, and its `@@ -0,0 +1,2 @@` patch | 37,555 |
| `screenshots/2026-12-07-source-control-pr.png` | 1280×800 | the Pull request section after an explicit Load: `https://github.com/cli/cli/pull/15276`, `#15276 · OPEN`, the title, `bagtoad/split-gh-skill-references → master`, and `9 checks · all passed`; the Review column behind still shows the commit-range diff | 46,104 |

All three read back at exactly 1280×800. They are frames of one seeded pane,
`pane-src-evidence`, in an isolated data directory.

## Capture setup (real window, real repository)

- Binary: `G:\Temp\rust\target\debug\orion-ui.exe` and `orion.exe`, rebuilt from
  `feat/source-control` (`cargo build -p orion-ui -p orion-core --bins`, exit 0).
- Script: `G:\Temp\tmp\opencode\evidsource\capture-source.ps1` (outside the workspace). It finds
  the Orion window by title, `SetWindowPos(…, SWP_NOZORDER)` until the client area is exactly
  1280×800, takes the foreground, and grabs the client rectangle with `Graphics.CopyFromScreen`.
- Isolation: `ORION_DATA_DIR=G:\Temp\tmp\opencode\evidsource\data`,
  `ORION_RUNTIME_SESSION=evidsource`, `GPUI_DISABLE_DIRECT_COMPOSITION=1`, `RUST_LOG=warn`.
  `preferences.json` sets the dark theme, comfortable density, and a 1280×800 window.
- The pane is seeded: `workspaces.json` names one workspace, one tab, and one `opencode` pane in
  the fixture project. The pane is an agent pane, not a shell, so the terminal's shell-pane rule
  does not hide the right column (`review_column_visible_for_terminal`).
- The fixture repository `G:\Temp\tmp\opencode\evidsource\project` has three commits:
  `953c815` (HEAD, branch `bagtoad/split-gh-skill-references`), `2d56453`, and `5d1f937`
  (`main`). Its `origin` is `https://github.com/cli/cli.git`.
- **The PR is real and public, and no PR was created.** `gh` 2.97.0 is authenticated on this
  host; because the fixture's `origin` is `cli/cli` and its branch is the real
  `bagtoad/split-gh-skill-references`, `gh pr view` resolves the existing public PR
  `cli/cli#15276`. The capture never runs a `POST` and never writes to GitHub.
- Clicks: the right-column mode button cycles Review → Transcript → Source Control at
  `(1020,58)`; Compare is typed as `main` and pressed at `(1220,545)`; Load PR is pressed at
  `(1220,466)` after returning to Source Control.

## What the captures show

- **The commit list is real git history.** The panel names the checked-out branch and lists the
  repository's commits, newest first, with author and date; the list is capped at 10 rows on
  screen behind a `100`-commit server cap.
- **Compare opens a real two-commit diff.** The Review header reads `5d1f937 vs 953c815` (the
  merge base and HEAD), the scope control reads `Commit changes`, and the `src.txt` card carries
  `A` with `+2 -0` and the file's own patch. This matches the hand-run
  `git diff 5d1f937 953c815 --name-status` → `A src.txt`.
- **The PR view is the real PR, normalized.** The URL is clickable, the state is `OPEN`, both
  branches are named, and the check summary counts 9 checks, all passed. The raw `gh` JSON is not
  shown; long text is clipped at 20,000 characters and list entries at 50.

## A bug the captures found

The Review column embeds the shared `ChangesView` without rendering it. `ChangesView` dispatches
its fetches from its own `render` (or its 5 s poll), so a commit row or Compare that only raised
the pending flags waited for the next poll. `show_commit_range`
(`crates/orion-ui/src/diff_view.rs:528`) now pumps its list and patch fetches in the same
interaction step, and the list handler pumps again after `install_list` so a selection created by
a fresh list gets its patch immediately. The Review body's empty copy is now scope-aware: a
commit range says `Nothing changed between these commits.` instead of claiming the working tree
is clean (`crates/orion-ui/src/review_pane.rs`).

## What shipped

### Read-only git data (`crates/orion-core/src/engine/source_control.rs`)

- `MAX_COMMITS = 100` (`:329`). `history` (`:409`) runs a bounded `git log` and returns the
  repository record plus commits (`sha`, `short`, `author`, `date`, `subject`), `total`,
  `truncated`, `unavailable`, and the limit echo. `parse_log` (`:372`) and `log_args` (`:395`)
  keep parsing and argument building separate and testable.
- `compare` (`:447`) resolves the named base (default HEAD's upstream when omitted), reports both
  sides' branches and hashes, the merge base, `ahead`/`behind`, and the commits in the range,
  capped by the same `MAX_COMMITS`. A non-repository or a missing base is `unavailable`, never a
  guessed empty success.

### `gh` PR read (`crates/orion-core/src/engine/git_actions.rs`)

- `GitActions::pull_request` (`:264`) runs `gh pr view` with `PR_JSON_FIELDS` (`:314`) and
  `normalize_pull_request` (`:338`) keeps only known fields: `url`, `number`, `state`, `title`,
  `draft`, `author`, `base`, `head`, `updated_at`, a clipped `body`, up to 50 comments, 50
  reviews, and 50 check entries with a passed/failed/pending summary. Every string is clipped
  by `MAX_PR_TEXT` (`:320`) on a character boundary; the raw stderr and any token in it are never
  returned. `MAX_PR_ITEMS` is `:317`.
- The free wrapper `pull_request` (`:525`) mirrors the existing `create_pr` wrapper, so the
  route and its tests share one seam.

### Routes (`crates/orion-core/src/engine/route_table.rs`)

- `GET /api/git/history`, `GET /api/git/compare`, and `GET /api/git/pr` (`:193-195`) resolve the
  pane's repository and the `gh` binary the same way the existing git routes do. `ResolvedGh`
  (`:3776`) is the single `CommandRunner` used by both the PR read (`:3802`) and Create PR
  (`:3823`); no second `gh` lookup path was added.
- All three are reads: no git mutation and no session broadcast.

### UI (`crates/orion-ui`)

- `source_control_entities.rs` parses the three wire bodies into `GitCommit`, `CommitHistory`,
  `BranchCompare`, and `PullRequestView`.
- `source_control.rs` renders the history list, the Compare field and button, and the PR
  section. A commit row calls `select_commit` (`:600`), which opens `sha^..sha`; Compare
  (`:614`) opens `merge_base..head_sha` only after the compare read succeeds; `load_pr` (`:629`)
  is the only PR fetch, triggered by the button (or by a successful Create PR), never by attach.
  The PR link opens externally. Render sections are `render_pr` (`:910`), `render_compare`
  (`:1066`), and `render_commits` (`:1164`).
- `diff_view.rs`: `show_commit_range` (`:528`) sets the Commit scope with resolved hashes and
  dispatches both fetches.
- `review_pane.rs` shows the compared pair in the header, the scope in the toolbar, and a
  scope-specific empty state.

## Test evidence

All commands were run on Windows with `CARGO_TARGET_DIR=G:\Temp\rust\target` from
`C:\rust-projects\orion`, on the branch state that produced the captures.

| Command | Result |
| --- | --- |
| `cargo fmt --all --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test -p orion-core --lib` | 415 passed, 0 failed |
| `cargo test -p orion-core --test wire_shapes` | 20 passed, 0 failed |
| `cargo test -p orion-ui --lib` | 537 passed, 0 failed |

Targeted gate tests (all green):

- `orion-core` source control: `history_lists_newest_commits_first_and_caps_at_one_hundred`
  and `compare_reports_both_sides_and_the_merge_base` in `engine/source_control.rs` (12
  source-control tests in all).
- `orion-core` PR read: `pull_request_reads_a_pr_through_gh_and_normalizes_it`
  (`engine/git_actions.rs:722`) and its clipping/normalization companion (2 PR-view tests).
- `wire_shapes`: `git_routes_history_compare_and_pr_view_are_read_only`
  (`crates/orion-core/tests/wire_shapes.rs:891`) asserts the three routes answer real JSON, are
  reads, and never leak a token from a failing `gh`.
- `orion-ui`: `cargo test -p orion-ui --lib source_control::tests` → 21 passed, including
  `commit_history_and_branch_compare_open_the_review_diff`, which clicks a commit row and asserts
  the immediate commit-scope file-list fetch, then compares `main` and asserts the range is the
  merge base and head; `review_pane::tests` → 13 passed; `diff_view::tests` → 23 passed.

The known host-environment failure
`agent_smoke::claude_draws_a_grid_and_its_tree_dies_with_the_pane` is unchanged: the host
`claude` CLI is unusable under Node 26. This milestone does not touch agent launching, and the
captured pane is OpenCode.

## Known limitations / deferred

- **The PR view is read-only and minimal.** It shows the URL, number, state, title, branches, and
  a checks summary. There is no comment thread, review submission, merge control, file list, or
  check detail; merging stays outside Orion.
- **The PR is fetched explicitly.** Attach, reconnect, and polling never call `gh`; only the Load
  button (or a successful Create PR) does. That keeps an unauthenticated or absent `gh` from
  turning an ordinary panel render into an error.
- **`gh` must be installed and authenticated.** Without it the panel shows a plain-language
  unavailable state; it does not fall back to a web call.
- **The history list is bounded.** The server caps at 100 commits (`MAX_COMMITS`), and the panel
  draws the newest 10; the Compare view is bounded the same way. A repository whose base branch
  is gone is `unavailable`, not an empty diff.
- **No multi-repo or multi-host support, no issue integration, and no AI-written commit or PR
  text**; those are listed as missing in `docs/parity-plan.md` row 6.

## Telemetry check

No analytics, crash reporting, or outbound telemetry was added. The only external process is the
user's own `gh` CLI, invoked locally exactly as Create PR already did; no provider API is
contacted, no credential is read by Orion, and nothing is reported anywhere.

## Verdict

The milestone 6 gate passes. Commit history and branch comparison are real read-only git data
served by the engine, the PR view is the user's own `gh` output normalized and clipped, and the
three captures record the panel, a commit-range diff in the Review column, and a PR link for the
real public PR `cli/cli#15276`. The limits are stated rather than hidden: the PR surface is a
read-only summary, the fetch is explicit, and the history is capped.
