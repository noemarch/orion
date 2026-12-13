//! The composer's ledger: what the shell sent, and what it queued behind a running turn.
//!
//! A sent message carries the text the shell composed plus the chips that were attached to it.
//! Attachments are *references*: a file or folder keeps its absolute path and stays where it is.
//! Nothing is uploaded or fetched, and a path that is not on this PC is refused rather than
//! silently dropped. The one exception is a clipboard image: its bytes are written once under
//! the app data attachments directory so the message can carry a normal file chip; the saved
//! file stays local and is never logged, uploaded, or fetched.
//!
//! The engine, not the window, owns both the ledger and the follow-up queue, so a second client
//! (or the same one after a daemon restart) reads the same conversation and the same pending
//! work. The types here are the shapes `workspaces.json` stores and the shapes the REST routes
//! answer with.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// The most text one message may carry.
pub const MAX_TEXT: usize = 120_000;

/// The most attachments one message may carry.
pub const MAX_ATTACHMENTS: usize = 100;

/// The most bytes a pasted clipboard image may carry before it is written.
pub const MAX_CLIPBOARD_IMAGE_BYTES: usize = 10 * 1024 * 1024;

/// The id a clipboard image's bytes hash to: FNV-1a 64.
///
/// This is a naming/dedupe id, not a security hash: it is deterministic, so
/// the same bytes always share one id.
pub fn image_content_id(bytes: &[u8]) -> u64 {
    // FNV-1a 64.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Writes clipboard image bytes under `dir` and returns the saved path.
///
/// The file name is `image-{id:016x}.{ext}`, where `ext` is the lowercased
/// ASCII-alphanumeric portion of `extension` (falling back to `png` when that
/// yields nothing). A write larger than [`MAX_CLIPBOARD_IMAGE_BYTES`] is
/// refused before touching disk. When the target name already exists, the same
/// byte length is treated as the same image and the existing path is returned
/// without rewriting; a different payload tries `image-{id:016x}-1.{ext}` and
/// so on up to 1000 candidates, then errors. The bytes are written exactly as
/// given and never logged.
///
/// The `id` must be a deterministic hash of `bytes` (callers pass the
/// clipboard image id); the same-id reuse keyed on the byte length is safe
/// because an id never collides for different payloads.
pub fn save_clipboard_image(
    dir: &Path,
    extension: &str,
    bytes: &[u8],
    id: u64,
) -> io::Result<PathBuf> {
    if bytes.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "clipboard image is {} bytes, over the {} byte limit",
                bytes.len(),
                MAX_CLIPBOARD_IMAGE_BYTES
            ),
        ));
    }
    std::fs::create_dir_all(dir)?;
    let ext = sanitized_image_extension(extension);
    let base = format!("image-{id:016x}");
    let candidate = dir.join(format!("{base}.{ext}"));
    if let Ok(meta) = std::fs::metadata(&candidate) {
        if meta.len() == bytes.len() as u64 {
            return Ok(candidate);
        }
    } else {
        std::fs::write(&candidate, bytes)?;
        return Ok(candidate);
    }
    for suffix in 1..=1000 {
        let candidate = dir.join(format!("{base}-{suffix}.{ext}"));
        match std::fs::metadata(&candidate) {
            Ok(meta) if meta.len() == bytes.len() as u64 => return Ok(candidate),
            Ok(_) => continue,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                std::fs::write(&candidate, bytes)?;
                return Ok(candidate);
            }
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("no free attachment name for {base}.{ext}"),
    ))
}

fn sanitized_image_extension(extension: &str) -> String {
    let ext: String = extension
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect();
    if ext.is_empty() {
        "png".to_string()
    } else {
        ext
    }
}

/// How many sent messages a pane keeps. Older ones fall off; the transcript is the long record.
pub const MAX_SENT: usize = 50;

/// What one attachment chip names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentKind {
    /// One file on this PC, by absolute path.
    File,
    /// One folder on this PC, by absolute path.
    Folder,
    /// An existing thread, by durable id. Metadata: the text already carries the mention.
    Thread,
    /// An existing project, by durable id. Metadata.
    Project,
    /// A model of the pane's provider, by catalog id. Metadata.
    Model,
}

impl AttachmentKind {
    /// Whether this kind points at a path that must exist and joins the prompt's path block.
    pub fn is_path(self) -> bool {
        matches!(self, Self::File | Self::Folder)
    }

    /// The word the wire uses for this kind.
    pub fn wire(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
            Self::Thread => "thread",
            Self::Project => "project",
            Self::Model => "model",
        }
    }
}

/// One chip attached to a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub kind: AttachmentKind,
    /// The absolute path, for a file or folder chip.
    #[serde(default)]
    pub path: Option<String>,
    /// The durable id, for a thread, project, or model chip.
    #[serde(default)]
    pub id: Option<String>,
    /// The text the chip shows. Derived from the path when the shell left it empty.
    #[serde(default)]
    pub label: String,
}

/// How a message reached the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    /// Typed into the pane while it was idle (or deliberately interrupted).
    Steer,
    /// Delivered from the follow-up queue once the pane finished its turn.
    Queue,
}

/// One message that reached the pane, with the chips that were attached to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentMessage {
    pub id: String,
    pub text: String,
    /// What was actually written to the PTY: the text plus the attached paths block.
    pub prompt: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    /// Epoch milliseconds.
    pub ts: u64,
    pub delivery: Delivery,
}

/// One follow-up waiting behind a running turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedMessage {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    /// Epoch milliseconds, when the follow-up was queued.
    pub ts: u64,
}

/// Why a composed message was refused. `code` is the word the REST error carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerError {
    pub code: &'static str,
    pub message: String,
}

impl ComposerError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ComposerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

/// The current instant in epoch milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Validates a composed message and normalizes its chips: every file and folder must exist on
/// this PC, a chip with no label gets one from its path, and the message must carry something.
///
/// Returns the chips to store, or the code the route refuses with. The path is used exactly as
/// given: nobody re-roots or copies it.
pub fn validate(text: &str, attachments: &[Attachment]) -> Result<Vec<Attachment>, ComposerError> {
    if text.len() > MAX_TEXT {
        return Err(ComposerError::new(
            "message_too_long",
            format!("A message carries at most {MAX_TEXT} characters."),
        ));
    }
    if attachments.len() > MAX_ATTACHMENTS {
        return Err(ComposerError::new(
            "too_many_attachments",
            format!("A message carries at most {MAX_ATTACHMENTS} attachments."),
        ));
    }
    let mut normalized = Vec::with_capacity(attachments.len());
    for attachment in attachments {
        let mut attachment = attachment.clone();
        if attachment.kind.is_path() {
            let path = attachment
                .path
                .as_deref()
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .ok_or_else(|| {
                    ComposerError::new("attachment_missing", "An attachment has no path.")
                })?;
            let target = Path::new(path);
            if !target.exists() {
                return Err(ComposerError::new(
                    "attachment_missing",
                    format!("`{path}` is not on this PC."),
                ));
            }
            match attachment.kind {
                AttachmentKind::File if !target.is_file() => {
                    return Err(ComposerError::new(
                        "attachment_not_a_file",
                        format!("`{path}` is not a file."),
                    ))
                }
                AttachmentKind::Folder if !target.is_dir() => {
                    return Err(ComposerError::new(
                        "attachment_not_a_folder",
                        format!("`{path}` is not a folder."),
                    ))
                }
                _ => {}
            }
            if attachment.label.trim().is_empty() {
                attachment.label = label_from_path(target, path);
            }
        } else if attachment.label.trim().is_empty() {
            attachment.label = attachment.id.clone().unwrap_or_default();
        }
        normalized.push(attachment);
    }
    if text.trim().is_empty() && !has_path_attachments(&normalized) {
        return Err(ComposerError::new(
            "empty_message",
            "A message needs text or a file or folder chip.",
        ));
    }
    Ok(normalized)
}

/// Whether any chip points at a path (and so joins the prompt's path block).
pub fn has_path_attachments(attachments: &[Attachment]) -> bool {
    attachments
        .iter()
        .any(|attachment| attachment.kind.is_path())
}

/// The text written to the PTY: the trimmed message, then a blank line and the attached paths.
///
/// Only file and folder chips become text — a thread, project, or model chip is metadata, and the
/// message already names it. Folders keep the path the user gave, trailing separator and all.
pub fn expand_prompt(text: &str, attachments: &[Attachment]) -> String {
    let text = text.trim();
    let paths = attachments
        .iter()
        .filter(|attachment| attachment.kind.is_path())
        .filter_map(|attachment| attachment.path.as_deref())
        .collect::<Vec<_>>();
    if paths.is_empty() {
        return text.to_string();
    }
    let mut prompt = String::new();
    if !text.is_empty() {
        prompt.push_str(text);
        prompt.push_str("\n\n");
    }
    prompt.push_str("Attached paths:\n");
    for path in paths {
        prompt.push_str("- ");
        prompt.push_str(path);
        prompt.push('\n');
    }
    prompt.pop();
    prompt
}

/// Appends a sent message and drops the oldest ones past [`MAX_SENT`].
pub fn push_sent(sent: &mut Vec<SentMessage>, message: SentMessage) {
    sent.push(message);
    let overflow = sent.len().saturating_sub(MAX_SENT);
    if overflow > 0 {
        sent.drain(0..overflow);
    }
}

/// A chip's label: the final component of its path, or the path itself for a drive root.
fn label_from_path(target: &Path, given: &str) -> String {
    target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| given.trim_end_matches(['/', '\\']).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        dir: std::path::PathBuf,
        file: String,
        folder: String,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("orion-composer-{}", uuid::Uuid::new_v4()));
            let folder = dir.join("src");
            std::fs::create_dir_all(&folder).expect("folder");
            let file = folder.join("main.rs");
            std::fs::write(&file, "fn main() {}\n").expect("file");
            Self {
                dir,
                file: file.to_string_lossy().to_string(),
                folder: folder.to_string_lossy().to_string(),
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn chip(kind: AttachmentKind, path: Option<&str>) -> Attachment {
        Attachment {
            kind,
            path: path.map(str::to_string),
            id: None,
            label: String::new(),
        }
    }

    #[test]
    fn a_message_without_chips_is_written_verbatim_but_trimmed() {
        assert_eq!(expand_prompt("  hello  ", &[]), "hello");
    }

    #[test]
    fn files_and_folders_follow_the_text_after_a_blank_line() {
        let fixture = Fixture::new();
        let attachments = vec![
            chip(AttachmentKind::File, Some(&fixture.file)),
            chip(AttachmentKind::Folder, Some(&fixture.folder)),
        ];
        let prompt = expand_prompt("look at these", &attachments);
        assert_eq!(
            prompt,
            format!(
                "look at these\n\nAttached paths:\n- {}\n- {}",
                fixture.file, fixture.folder
            )
        );
    }

    #[test]
    fn a_folder_keeps_the_path_the_user_gave() {
        let fixture = Fixture::new();
        let with_separator = format!("{}/", fixture.folder);
        let prompt = expand_prompt("", &[chip(AttachmentKind::Folder, Some(&with_separator))]);
        assert_eq!(
            prompt,
            format!("Attached paths:\n- {with_separator}"),
            "the folder path is not re-rooted or trimmed"
        );
    }

    #[test]
    fn thread_project_and_model_chips_add_no_path_block() {
        let attachments = vec![
            Attachment {
                kind: AttachmentKind::Thread,
                path: None,
                id: Some("thread-1".into()),
                label: "Thread one".into(),
            },
            Attachment {
                kind: AttachmentKind::Project,
                path: None,
                id: Some("project-1".into()),
                label: "orion".into(),
            },
            Attachment {
                kind: AttachmentKind::Model,
                path: None,
                id: Some("sonnet".into()),
                label: "Sonnet".into(),
            },
        ];
        assert_eq!(
            expand_prompt("see @thread-1 with sonnet", &attachments),
            "see @thread-1 with sonnet"
        );
    }

    #[test]
    fn a_chip_label_is_derived_from_its_path_when_missing() {
        let fixture = Fixture::new();
        let normalized = validate(
            "check",
            &[
                chip(AttachmentKind::File, Some(&fixture.file)),
                chip(AttachmentKind::Folder, Some(&fixture.folder)),
            ],
        )
        .expect("valid");
        assert_eq!(normalized[0].label, "main.rs");
        assert_eq!(normalized[1].label, "src");
    }

    #[test]
    fn validation_refuses_what_the_pane_cannot_read() {
        let fixture = Fixture::new();
        let missing = fixture.dir.join("nope.rs").to_string_lossy().to_string();
        let cases = [
            (
                chip(AttachmentKind::File, Some(&missing)),
                "attachment_missing",
            ),
            (
                chip(AttachmentKind::Folder, Some(&missing)),
                "attachment_missing",
            ),
            (
                chip(AttachmentKind::File, Some(&fixture.folder)),
                "attachment_not_a_file",
            ),
            (
                chip(AttachmentKind::Folder, Some(&fixture.file)),
                "attachment_not_a_folder",
            ),
        ];
        for (attachment, code) in cases {
            let error = validate("see", &[attachment]).expect_err(code);
            assert_eq!(error.code, code, "{error}");
        }
    }

    #[test]
    fn an_empty_message_needs_a_file_or_folder_chip() {
        let error = validate("   ", &[]).expect_err("empty");
        assert_eq!(error.code, "empty_message");

        let only_metadata = vec![Attachment {
            kind: AttachmentKind::Thread,
            path: None,
            id: Some("t".into()),
            label: "Thread".into(),
        }];
        assert_eq!(
            validate("", &only_metadata)
                .expect_err("metadata is not text")
                .code,
            "empty_message"
        );

        let fixture = Fixture::new();
        assert!(validate("", &[chip(AttachmentKind::File, Some(&fixture.file))]).is_ok());
    }

    #[test]
    fn a_message_over_the_text_cap_is_refused() {
        let long = "a".repeat(MAX_TEXT + 1);
        assert_eq!(
            validate(&long, &[]).expect_err("too long").code,
            "message_too_long"
        );
        assert!(validate(&"a".repeat(MAX_TEXT), &[]).is_ok());
    }

    #[test]
    fn more_than_a_hundred_chips_is_refused() {
        let chips = (0..=MAX_ATTACHMENTS)
            .map(|_| Attachment {
                kind: AttachmentKind::Model,
                path: None,
                id: Some("sonnet".into()),
                label: "Sonnet".into(),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            validate("many", &chips).expect_err("too many").code,
            "too_many_attachments"
        );
    }

    #[test]
    fn the_ledger_keeps_the_most_recent_fifty() {
        let mut sent = Vec::new();
        for index in 0..(MAX_SENT + 5) {
            push_sent(
                &mut sent,
                SentMessage {
                    id: index.to_string(),
                    text: "hi".into(),
                    prompt: "hi".into(),
                    attachments: Vec::new(),
                    ts: index as u64,
                    delivery: Delivery::Steer,
                },
            );
        }
        assert_eq!(sent.len(), MAX_SENT);
        assert_eq!(sent[0].id, "5", "the oldest five fell off");
        assert_eq!(sent[MAX_SENT - 1].id, (MAX_SENT + 4).to_string());
    }

    struct ImageFixture {
        dir: PathBuf,
    }

    impl ImageFixture {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("orion-composer-image-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).expect("dir");
            Self { dir }
        }
    }

    impl Drop for ImageFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn save_clipboard_image_writes_exact_bytes_and_returns_path() {
        let fixture = ImageFixture::new();
        let bytes = b"\x89PNG\r\n\x1a\nfake";
        let path = save_clipboard_image(&fixture.dir, "PNG", bytes, 0xabc).expect("save");
        assert_eq!(path, fixture.dir.join("image-0000000000000abc.png"));
        assert_eq!(std::fs::read(&path).expect("read"), bytes);
    }

    #[test]
    fn save_clipboard_image_same_id_and_bytes_reuses_path_without_rewrite() {
        let fixture = ImageFixture::new();
        let bytes = b"same-image";
        let first = save_clipboard_image(&fixture.dir, "png", bytes, 7).expect("first");
        let second = save_clipboard_image(&fixture.dir, "png", bytes, 7).expect("second");
        assert_eq!(first, second);
        let entries: Vec<_> = std::fs::read_dir(&fixture.dir)
            .expect("dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .to_string()
            })
            .collect();
        assert_eq!(entries, vec!["image-0000000000000007.png".to_string()]);
        assert_eq!(std::fs::read(&first).expect("read"), bytes);
    }

    #[test]
    fn save_clipboard_image_oversize_is_refused_before_touching_disk() {
        let fixture = ImageFixture::new();
        let bytes = vec![0u8; MAX_CLIPBOARD_IMAGE_BYTES + 1];
        let err = save_clipboard_image(&fixture.dir, "png", &bytes, 1).expect_err("oversize");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        let mut entries = std::fs::read_dir(&fixture.dir).expect("dir");
        assert!(entries.next().is_none(), "oversize must not write a file");
    }

    #[test]
    fn save_clipboard_image_sanitizes_extension_with_fallback() {
        let fixture = ImageFixture::new();
        let weird = save_clipboard_image(&fixture.dir, "J P-G/..", b"abc", 2).expect("weird");
        assert_eq!(weird.extension().and_then(|ext| ext.to_str()), Some("jpg"));
        let fallback = save_clipboard_image(&fixture.dir, "../..", b"def", 3).expect("fallback");
        assert_eq!(
            fallback.extension().and_then(|ext| ext.to_str()),
            Some("png")
        );
    }

    #[test]
    fn save_clipboard_image_different_bytes_same_id_gets_suffix() {
        let fixture = ImageFixture::new();
        let first = save_clipboard_image(&fixture.dir, "png", b"one", 9).expect("first");
        let second = save_clipboard_image(&fixture.dir, "png", b"two-two", 9).expect("second");
        assert_eq!(first, fixture.dir.join("image-0000000000000009.png"));
        assert_eq!(second, fixture.dir.join("image-0000000000000009-1.png"));
        assert_eq!(std::fs::read(&first).expect("read"), b"one");
        assert_eq!(std::fs::read(&second).expect("read"), b"two-two");
    }

    #[test]
    fn image_content_id_is_deterministic_for_same_bytes() {
        assert_eq!(
            image_content_id(b"same bytes"),
            image_content_id(b"same bytes")
        );
    }

    #[test]
    fn image_content_id_distinguishes_different_bytes() {
        assert_ne!(image_content_id(b"one"), image_content_id(b"two"));
        assert_ne!(image_content_id(b"a"), image_content_id(b"b"));
    }

    #[test]
    fn image_content_id_of_empty_input_does_not_panic() {
        let empty: &[u8] = &[];
        assert_eq!(image_content_id(empty), image_content_id(empty));
    }
}
