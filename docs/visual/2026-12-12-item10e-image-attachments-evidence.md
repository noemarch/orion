# Item 10e - Image attachment pipeline (clipboard image saving) (2026-12-12)

Item 10e of `docs/parity-plan.md` (the image-attachment slice of deferred item 10, after the
10c write tools at `7572a9c`). Implemented in the main checkout on top of `7572a9c`
("Docs: record Item 10c MCP write tools in changelog, parity plan and evidence") and left
**uncommitted** for verification; baseline `git status` showed only the five pre-existing
host edits (`AGENTS.md`, `DESIGN.md`, `GLOSSARY.md`, `README.md`, `scripts/check-named-tests.ps1`)
plus untracked `.ak/`, `.impeccable/`, `.opencode/`. `DESIGN.md` was not touched (its diff still
shows only the pre-existing §1 host hunk). `CHANGELOG.md` gained exactly one bullet under
`## 0.1.0`; no new crates: `Cargo.toml`/`Cargo.lock` untouched.

## Scope and decisions

- **Core `save_clipboard_image(dir, extension, bytes, id)`** writes the bytes under `dir` and
  returns the saved path; the file name is `image-{id:016x}.{ext}`; `ext` is the lowercased
  ASCII-alphanumeric portion of `extension` (falling back to `png` when that yields nothing); a
  write larger than `MAX_CLIPBOARD_IMAGE_BYTES` (10 MiB) is refused with `InvalidInput` before
  touching disk; when the target name already exists the same byte length is treated as the
  same image and the existing path is returned without rewriting; a different payload for the
  same `id` tries `image-{id:016x}-1.{ext}`, `-2`, ... up to 1000 candidates, then errors.
- **Dedupe invariant:** the same-id reuse keys on `id` + byte length; callers pass the clipboard
  image id, which must be a deterministic hash of the bytes for that reuse to be safe.
- **UI paste arm** (`Ctrl+V` with the platform/control modifier): the clipboard image's
  format, bytes, and id are snapshotted on the UI thread; the bytes are written to
  `default_data_dir()/attachments` on a background executor (`cx.background_executor()`); the
  saved path is attached as a normal file chip labeled "Pasted image". On save failure no
  chip is added and nothing is logged.
- **No new wire surface:** no new `AttachmentKind`, no wire kind, no prompt-format change.
  Saved images are `File` chips (absolute path), so the existing `POST /api/pane/message`
  send path validates them and expands the prompt with the path block ("Attached paths:"
  listing the path).

## What shipped (files)

- `crates/orion-core/src/engine/composer.rs` - `save_clipboard_image`,
  `MAX_CLIPBOARD_IMAGE_BYTES`, `sanitized_image_extension`, plus 5 tests.
- `crates/orion-ui/src/composer.rs` - the paste arm for `ClipboardEntry::Image` (off-thread
  save via `cx.background_executor()`), `ComposerModel::attach_saved_image_path` /
  `attach_clipboard_image`, plus 3 tests.
- Docs: one CHANGELOG bullet under `## 0.1.0`; parity-plan Status + row-3 Deferred updated
  (clipboard images done, drop deferred); this evidence doc.

## Tests and gates (Windows, `CARGO_TARGET_DIR=G:\Temp\rust\target`, cargo from
`G:\Temp\rust\home\bin`, cwd workspace root)

| Command | Result |
| --- | --- |
| `cargo fmt -p orion-core -p orion-ui -- --check` | clean (exit 0) |
| `cargo clippy -p orion-core -p orion-ui --all-targets -- -D warnings` | clean (exit 0) |
| `cargo test -p orion-core --lib` | 454 passed, 0 failed |
| `cargo test -p orion-ui --lib` (full) | 553 passed, 0 failed |

New tests (5 core, 3 UI):

- `save_clipboard_image_writes_exact_bytes_and_returns_path`
- `save_clipboard_image_same_id_and_bytes_reuses_path_without_rewrite`
- `save_clipboard_image_oversize_is_refused_before_touching_disk`
- `save_clipboard_image_sanitizes_extension_with_fallback`
- `save_clipboard_image_different_bytes_same_id_gets_suffix`
- `attach_clipboard_image_creates_file_chip_with_path_and_label`
- `attach_clipboard_image_different_images_create_two_chips`
- `attach_clipboard_image_chip_survives_into_send_request`

## Known limits

- **Per-image cap only:** no prune beyond the per-image 10 MiB cap; files are reused by
  id+length and never deleted automatically.
- **The attachments directory is user-clearable:** it lives under the app data dir
  (`default_data_dir()/attachments`); nothing prunes it automatically, but the user can
  clear it.
- **Dedupe is id+length:** reuse keys on the id and byte length only; it is safe because the
  id is a deterministic hash of the bytes.
- **Paste-save failure is silent:** no chip is added and nothing is logged for a failed save.
- **Chips still ride the existing send path:** path chips are validated by
  `POST /api/pane/message` and expanded into the prompt as before; no new delivery route
  or wire kind.
- **Remote/web paste is out of scope.**
- **In-memory image drop is still deferred** (row 3).
- **10f SnapShots is a separate slice.**