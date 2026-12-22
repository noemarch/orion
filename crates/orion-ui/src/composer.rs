//! The Chat Lens composer: the reader's message box.
//!
//! The composer is the only way the reader talks to the agent from the Chat
//! Lens, so its states are the contract with the reader: an empty draft cannot
//! be sent, a send on its way cannot be sent twice, a failed send keeps the
//! words and offers a retry, and a stop interrupts the agent's turn.
//!
//! The rules live in [`ComposerModel`], which is testable without a window;
//! [`Composer`] draws them and talks to the [`PaneSeam`].

use crate::pane_seam::{PaneSeam, AGENT_GONE};
use crate::theme::{Theme, TOUCH_TARGET_PX};
use crate::widgets::TouchTarget;
use gpui_kit::base::component_traits::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::*;
use gpui_kit::{
    div, px, App, Context, FocusHandle, ImageFormat, IntoElement, KeyDownEvent, MouseButton,
    Render, Window,
};
use orion_core::engine::composer::{save_clipboard_image, Attachment, Delivery};
use orion_core::engine::store::default_data_dir;
use orion_core::runtime::Runtime;
use serde_json::{json, Value};
use std::sync::Arc;

// Spacing tokens (DESIGN.md §4), as in chat.rs and sidebar.rs.
const SPACE_3: f32 = 12.0; // --space-3: control padding
const CONTENT_W: f32 = 820.0; // --content-w: composer column width

/// What the composer's send is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendState {
    /// Nothing is on its way: the reader may send.
    Idle,
    /// A message is on its way to the agent.
    Pending,
    /// The last action failed. `retry` holds the words to send again, when
    /// there are words to send again: a failed send has them, a failed stop
    /// does not.
    Failed {
        /// What went wrong, in plain language.
        message: String,
        /// The words to send again, when the reader may send them again.
        retry: Option<String>,
    },
}

impl SendState {
    /// Whether a send is on its way.
    pub fn is_pending(&self) -> bool {
        matches!(self, SendState::Pending)
    }

    /// Whether the last send failed.
    pub fn is_failed(&self) -> bool {
        matches!(self, SendState::Failed { .. })
    }
}

/// What the composer's Dictate affordance is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DictateState {
    /// Not recording: the button starts a capture.
    #[default]
    Idle,
    /// The microphone is being drained into memory.
    Recording,
    /// The samples are with Whisper.
    Transcribing,
}

/// What the Dictate affordance shows and whether it can act.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DictateAffordance {
    /// The button's text.
    label: &'static str,
    /// Whether a click does something.
    enabled: bool,
    /// What the click does, or why it cannot.
    hint: String,
}

/// Whether the Dictate affordance button is enabled.
///
/// Enabled when: not Recording/Transcribing, platform supported, not blocked,
/// voice enabled, and a model path is chosen.
fn is_dictate_affordance_enabled(
    platform_supported: bool,
    blocked: bool,
    voice_enabled: bool,
    model_path: &str,
    state: DictateState,
) -> bool {
    if state == DictateState::Recording || state == DictateState::Transcribing {
        return false;
    }
    platform_supported && !blocked && voice_enabled && !model_path.trim().is_empty()
}

/// The Dictate affordance's shape: a pure decision over the platform, the
/// prompt card, the reader's voice preferences and the recording state, so
/// it is testable without a microphone or a window.
fn dictate_affordance(
    platform_supported: bool,
    blocked: bool,
    voice_enabled: bool,
    model_path: &str,
    state: DictateState,
) -> DictateAffordance {
    if state == DictateState::Recording {
        // A recording is always stoppable: it holds the microphone.
        return DictateAffordance {
            label: "Stop",
            enabled: true,
            hint: "Stop recording and transcribe".to_string(),
        };
    }
    if state == DictateState::Transcribing {
        return DictateAffordance {
            label: "Transcribing…",
            enabled: false,
            hint: "Transcribing your recording…".to_string(),
        };
    }
    if is_dictate_affordance_enabled(
        platform_supported,
        blocked,
        voice_enabled,
        model_path,
        state,
    ) {
        return DictateAffordance {
            label: "Dictate",
            enabled: true,
            hint: "Dictate a message".to_string(),
        };
    }
    let hint = if !platform_supported {
        "Dictation is available on Windows only"
    } else if blocked {
        "Answer the question above first"
    } else if !voice_enabled {
        "Turn on voice dictation in Settings"
    } else {
        "Choose a Whisper model in Settings"
    };
    DictateAffordance {
        label: "Dictate",
        enabled: false,
        hint: hint.to_string(),
    }
}

/// One model the pane's provider offers, as the composer's picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    /// The id the pane is asked to switch to.
    pub id: String,
    /// The name the reader sees; the id is an internal wire name.
    pub label: String,
    /// Whether this is the provider's default model.
    pub default: bool,
}

/// One `@` source the pane can reference: a file, folder, thread, project or
/// model. The label is inserted; a path becomes a chip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionOption {
    /// `file`, `folder`, `thread`, `project` or `model`.
    pub kind: String,
    /// The name the reader sees and the draft carries.
    pub label: String,
    /// The local path, for file and folder mentions.
    pub path: Option<String>,
    /// The durable id, for thread, project and model mentions.
    pub id: Option<String>,
    /// A secondary line (the directory, the project's label).
    pub detail: String,
}

/// One slash command the pane's provider offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOption {
    /// The name without the slash.
    pub name: String,
    /// What it does, in the provider's words.
    pub description: String,
    /// `insert` writes text; `pick_model` opens the model picker.
    pub action: String,
}

/// One permission mode the pane's provider can be told to run in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessOption {
    /// The wire word the pane is asked to run under: `supervised`,
    /// `auto-accept`, `auto` or `full-access`.
    pub id: String,
    /// The name the reader sees.
    pub label: String,
    /// One plain sentence about what the mode does, in the provider's terms.
    pub detail: String,
}

/// The composer's state: the draft, the send on its way, the failure that
/// keeps the words for a retry, and the local-only affordance state.
#[derive(Debug, Clone)]
pub struct ComposerModel {
    draft: String,
    state: SendState,
    /// The words the pending or failed send carries, so a retry sends the same
    /// message rather than whatever the draft has become since.
    sending: Option<String>,
    /// The last token inserted through the `@` mention affordance. Local UI
    /// state: never sent on its own and never stored outside this model.
    mention: Option<String>,
    /// The last token inserted through the `/` command affordance. Local UI
    /// state: never sent on its own and never stored outside this model.
    slash_command: Option<String>,
    /// Plain-language label for the current access mode. Local UI state only.
    access_mode_label: String,
    /// The permission mode the pane runs under, as a wire word.
    access_mode: String,
    /// The modes the pane's provider can enforce, in the picker's order.
    access_options: Vec<AccessOption>,
    /// When a choice applies: `next_launch` while the agent is live, `now`
    /// when it has exited.
    access_applies: String,
    /// Plain-language label for the selected model. Local UI state only.
    model_label: String,
    /// The models the pane's provider names, empty when it names none.
    model_options: Vec<ModelOption>,
    /// How a choice reaches the pane: `in_place`, `relaunch` or `none`.
    model_switch: String,
    /// The last refused picker choice, in one plain sentence: the pane did
    /// not take the model or permission change, and the pickers still show
    /// what actually runs. The next accepted choice clears it.
    picker_error: Option<String>,
    /// The chips the reader attached: local paths and references, never file
    /// bytes. A pasted clipboard image is first saved as a local file under the
    /// app data attachments directory, then attached as a normal file chip. A
    /// chip is sent with the next message, not on its own.
    attachments: Vec<Attachment>,
    /// What Enter does while the agent is working: queue behind the turn, or
    /// steer into it.
    delivery: Delivery,
    /// The `@` sources the pane can reference, empty when none were read.
    mention_options: Vec<MentionOption>,
    /// The `/` commands the pane's provider names, empty when none.
    command_options: Vec<CommandOption>,
    /// Whether the composer is blocked from accepting actions.
    is_blocked: bool,
}

impl Default for ComposerModel {
    fn default() -> Self {
        Self::new()
    }
}

/// The model chip's short label: the model name alone, with the
/// ` (default)` suffix and any trailing provider parenthetical stripped.
/// The full label still names the model in the picker menu and its
/// accessible name; the chip surface just stays glanceable.
fn short_model_label(label: &str) -> String {
    let mut short = label.strip_suffix(" (default)").unwrap_or(label).trim_end();
    while short.ends_with(')') {
        match short.rfind(" (") {
            Some(open) => short = short[..open].trim_end(),
            None => break,
        }
    }
    short.to_string()
}

impl ComposerModel {
    /// A composer with an empty draft and nothing on its way.
    pub fn new() -> Self {
        Self {
            draft: String::new(),
            state: SendState::Idle,
            sending: None,
            mention: None,
            slash_command: None,
            access_mode_label: String::new(),
            access_mode: String::new(),
            access_options: Vec::new(),
            access_applies: String::new(),
            model_label: String::new(),
            model_options: Vec::new(),
            model_switch: "none".to_string(),
            picker_error: None,
            attachments: Vec::new(),
            delivery: Delivery::Queue,
            mention_options: Vec::new(),
            command_options: Vec::new(),
            is_blocked: false,
        }
    }

    /// The words the reader has typed.
    pub fn draft(&self) -> &str {
        &self.draft
    }

    /// What the send is doing.
    pub fn state(&self) -> &SendState {
        &self.state
    }

    /// The message the pending or failed send carries.
    pub fn sending(&self) -> Option<&str> {
        self.sending.as_deref()
    }

    /// Whether the composer is blocked from accepting actions.
    pub fn is_blocked(&self) -> bool {
        self.is_blocked
    }

    /// The chips attached to the next message, in the order they were added.
    pub fn attachments(&self) -> &[Attachment] {
        &self.attachments
    }

    /// Attach one chip. A path already attached is not attached twice: the
    /// reader sees one chip per file, folder, thread, project or model.
    pub fn add_attachment(&mut self, attachment: Attachment) {
        let duplicate = self.attachments.iter().any(|existing| {
            existing.kind == attachment.kind
                && existing.path == attachment.path
                && existing.id == attachment.id
        });
        if !duplicate {
            self.attachments.push(attachment);
        }
    }

    /// Attaches an already-saved local image file as a normal file chip.
    /// `label` is the chip's visible text: "Pasted image" for clipboard
    /// pastes, "Snapshot" for snapshots.
    fn attach_saved_image_path(&mut self, path: std::path::PathBuf, label: &str) {
        self.add_attachment(Attachment {
            kind: orion_core::engine::composer::AttachmentKind::File,
            path: Some(path.display().to_string()),
            id: None,
            label: label.to_string(),
        });
    }

    /// Saves clipboard image bytes under `dir` and attaches the resulting file
    /// as a normal chip. The file is local data only; nothing is uploaded or
    /// logged. Returns the saved path so callers can reason about the outcome.
    pub fn attach_clipboard_image(
        &mut self,
        dir: &std::path::Path,
        extension: &str,
        bytes: &[u8],
        id: u64,
    ) -> std::io::Result<std::path::PathBuf> {
        let path = save_clipboard_image(dir, extension, bytes, id)?;
        self.attach_saved_image_path(path.clone(), "Pasted image");
        Ok(path)
    }

    /// Attaches an already-saved snapshot file as a normal chip labeled
    /// "Snapshot". Used by the app drain after the save lands on a
    /// background executor.
    pub fn attach_snapshot_path(&mut self, path: std::path::PathBuf) {
        self.attach_saved_image_path(path, "Snapshot");
    }

    /// Saves snapshot PNG bytes under `dir` and attaches the resulting file
    /// as a normal chip labeled "Snapshot". The id is the deterministic
    /// content hash, so a second identical capture reuses the same file and
    /// the duplicate is dropped by the chip dedupe. The file is local data
    /// only; nothing is uploaded or logged.
    pub fn attach_snapshot_image(
        &mut self,
        dir: &std::path::Path,
        bytes: &[u8],
    ) -> std::io::Result<std::path::PathBuf> {
        let id = orion_core::engine::composer::image_content_id(bytes);
        let path = save_clipboard_image(dir, "png", bytes, id)?;
        self.attach_snapshot_path(path.clone());
        Ok(path)
    }

    /// Detach the chip at `index`, when there is one.
    pub fn remove_attachment(&mut self, index: usize) {
        if index < self.attachments.len() {
            self.attachments.remove(index);
        }
    }

    /// Detach every chip.
    pub fn clear_attachments(&mut self) {
        self.attachments.clear();
    }

    /// Replace the chips, e.g. after a token was deleted from the draft.
    pub fn set_attachments(&mut self, attachments: Vec<Attachment>) {
        self.attachments = attachments;
    }

    /// What Enter does while the agent is working.
    pub fn delivery(&self) -> Delivery {
        self.delivery
    }

    /// Set what Enter does while the agent is working.
    pub fn set_delivery(&mut self, delivery: Delivery) {
        self.delivery = delivery;
    }

    /// Swap queue and steer: the opposite action follows on Ctrl/Cmd+Enter.
    pub fn toggle_delivery(&mut self) {
        self.delivery = match self.delivery {
            Delivery::Queue => Delivery::Steer,
            Delivery::Steer => Delivery::Queue,
        };
    }

    /// The `@` sources the picker lists.
    pub fn mention_options(&self) -> &[MentionOption] {
        &self.mention_options
    }

    /// Replace the `@` sources. Local UI state only.
    pub fn set_mention_options(&mut self, options: Vec<MentionOption>) {
        self.mention_options = options;
    }

    /// The `/` commands the picker lists.
    pub fn command_options(&self) -> &[CommandOption] {
        &self.command_options
    }

    /// Replace the `/` commands. Local UI state only.
    pub fn set_command_options(&mut self, options: Vec<CommandOption>) {
        self.command_options = options;
    }

    /// The draft is the textarea's text: keep the model's copy in step with
    /// the widget, which owns the cursor and the tokens.
    pub fn set_draft(&mut self, draft: String) {
        self.draft = draft;
    }

    /// Whether the reader may send: there are words or a chip, and no send is
    /// on its way.
    pub fn can_send(&self) -> bool {
        (!self.draft.trim().is_empty() || !self.attachments.is_empty()) && !self.state.is_pending()
    }

    /// Whether the agent may be stopped right now.
    pub fn can_stop(&self) -> bool {
        !self.state.is_pending()
    }

    /// The message the failure says, when the last send failed.
    pub fn failure(&self) -> Option<&str> {
        match &self.state {
            SendState::Failed { message, .. } => Some(message),
            _ => None,
        }
    }

    /// Whether there is a message to send again: a failed send keeps its
    /// words, a failed stop has none.
    pub fn can_retry(&self) -> bool {
        match &self.state {
            SendState::Failed { retry, .. } => retry.is_some(),
            _ => false,
        }
    }

    /// The reader typed something.
    pub fn type_text(&mut self, text: &str) {
        self.draft.push_str(text);
    }

    /// Append a dictation transcript to the draft. One space separates it
    /// from words already there, and only when the draft does not already
    /// end in whitespace; an empty transcript changes nothing. The trimmed
    /// transcript alone lands in an empty draft, with no leading space.
    pub fn append_transcript(&mut self, transcript: &str) {
        let transcript = transcript.trim();
        if transcript.is_empty() {
            return;
        }
        if !self.draft.is_empty() && !self.draft.ends_with(char::is_whitespace) {
            self.draft.push(' ');
        }
        self.draft.push_str(transcript);
    }

    /// Insert a mention token through the `@` affordance, e.g. `@file`.
    ///
    /// Only the draft and the local mention state change: nothing is sent.
    pub fn insert_mention(&mut self, token: &str) {
        self.draft.push_str(token);
        self.mention = Some(token.to_string());
    }

    /// Insert a slash command through the `/` affordance, e.g. `/review`.
    ///
    /// Only the draft and the local command state change: nothing is sent.
    pub fn insert_slash_command(&mut self, token: &str) {
        self.draft.push_str(token);
        self.slash_command = Some(token.to_string());
    }

    /// The last token inserted through the `@` affordance, when there is one.
    pub fn mention(&self) -> Option<&str> {
        self.mention.as_deref()
    }

    /// The last token inserted through the `/` affordance, when there is one.
    pub fn slash_command(&self) -> Option<&str> {
        self.slash_command.as_deref()
    }

    /// The access-mode label, readable without touching the draft.
    pub fn access_mode_label(&self) -> &str {
        &self.access_mode_label
    }

    /// Set the access-mode label. Local UI state only: the draft is untouched.
    pub fn set_access_mode_label(&mut self, label: String) {
        self.access_mode_label = label;
    }

    /// The permission mode the pane runs under, as a wire word.
    pub fn access_mode(&self) -> &str {
        &self.access_mode
    }

    /// Set the permission mode. Local UI state only.
    pub fn set_access_mode(&mut self, mode: String) {
        self.access_mode = mode;
    }

    /// The modes the pane's provider can enforce, in the picker's order.
    pub fn access_options(&self) -> &[AccessOption] {
        &self.access_options
    }

    /// Set the modes the access picker lists. Local UI state only.
    pub fn set_access_options(&mut self, options: Vec<AccessOption>) {
        self.access_options = options;
    }

    /// When a choice applies: `next_launch` while the agent is live, `now`
    /// when it has exited.
    pub fn access_applies(&self) -> &str {
        &self.access_applies
    }

    /// Set when a choice applies. Local UI state only.
    pub fn set_access_applies(&mut self, applies: String) {
        self.access_applies = applies;
    }

    /// The text the access affordance shows: the selected mode's label, the
    /// provider's current mode verbatim when the provider does not name it, or
    /// the fact that the mode is unavailable.
    pub fn access_button_label(&self) -> String {
        if let Some(option) = self
            .access_options
            .iter()
            .find(|option| option.id == self.access_mode)
        {
            return option.label.clone();
        }
        if !self.access_mode_label.is_empty() {
            return self.access_mode_label.clone();
        }
        "Access mode unavailable".to_string()
    }

    /// Whether the selected mode lets the agent act with no approval prompts
    /// at all (full access). Keyed off the mode's wire word, never off the
    /// label text a provider chose, so the access chip tints amber only for
    /// the genuinely permissive class.
    pub fn access_is_permissive(&self) -> bool {
        orion_core::access::AccessMode::from_wire(&self.access_mode)
            == Some(orion_core::access::AccessMode::FullAccess)
    }

    /// The model-selector label, readable without touching the draft.
    pub fn model_label(&self) -> &str {
        &self.model_label
    }

    /// Set the model-selector label. Local UI state only: the draft is
    /// untouched.
    pub fn set_model_label(&mut self, label: String) {
        self.model_label = label;
    }

    /// The models the pane's provider names, in the provider's order.
    pub fn model_options(&self) -> &[ModelOption] {
        &self.model_options
    }

    /// Set the models the picker lists. Local UI state only: the draft is
    /// untouched.
    pub fn set_model_options(&mut self, options: Vec<ModelOption>) {
        self.model_options = options;
    }

    /// How a model choice reaches the pane: `in_place`, `relaunch` or `none`.
    pub fn model_switch(&self) -> &str {
        &self.model_switch
    }

    /// Set how a model choice reaches the pane. Local UI state only.
    pub fn set_model_switch(&mut self, switch: String) {
        self.model_switch = switch;
    }

    /// The picker's last refused choice, when a model or permission change
    /// did not land.
    pub fn picker_error(&self) -> Option<&str> {
        self.picker_error.as_deref()
    }

    /// Set or clear the picker's refusal line. Local UI state only.
    pub fn set_picker_error(&mut self, error: Option<String>) {
        self.picker_error = error;
    }

    /// The text the model affordance shows: the selected model's name, the
    /// provider's default when nothing is chosen yet, or the id verbatim when
    /// the provider does not name it. A provider with neither a choice nor a
    /// list says the model is unavailable.
    pub fn model_button_label(&self) -> String {
        if let Some(option) = self
            .model_options
            .iter()
            .find(|option| option.id == self.model_label)
        {
            return option.label.clone();
        }
        if !self.model_label.is_empty() {
            return self.model_label.clone();
        }
        if let Some(option) = self.model_options.iter().find(|option| option.default) {
            return format!("{} (default)", option.label);
        }
        if let Some(option) = self.model_options.first() {
            return option.label.clone();
        }
        "Model unavailable".to_string()
    }

    /// A new agent: the old draft belongs to the old agent.
    pub fn reset(&mut self) {
        *self = ComposerModel::new();
    }

    /// The draft becomes a send: the words leave the draft and go on their
    /// way. `None` when there is nothing to send, or a send is already on its
    /// way.
    pub fn begin_send(&mut self) -> Option<String> {
        self.begin_send_request().map(|(text, _, _)| text)
    }

    /// The draft becomes a send, carrying the chips and the delivery the
    /// reader chose. The text, chips and delivery come back so the caller can
    /// POST them; a retry only carries the text, because chips live in the
    /// ledger with the sent message.
    pub fn begin_send_request(&mut self) -> Option<(String, Vec<Attachment>, Delivery)> {
        if !self.can_send() {
            return None;
        }
        let message = self.draft.trim().to_string();
        let attachments = std::mem::take(&mut self.attachments);
        self.draft.clear();
        self.sending = Some(message.clone());
        self.state = SendState::Pending;
        Some((message, attachments, self.delivery))
    }

    /// The send reached the agent, or the stop went through.
    pub fn settled(&mut self) {
        self.state = SendState::Idle;
        self.sending = None;
    }

    /// The send did not reach the agent: the message says why, and the words
    /// stay so the reader can send them again.
    pub fn failed(&mut self, message: String) {
        self.state = SendState::Failed {
            message,
            retry: self.sending.clone(),
        };
    }

    /// The stop did not reach the agent: the message says why. There are no
    /// words to send again, so nothing offers a retry.
    pub fn failed_stop(&mut self, message: String) {
        self.state = SendState::Failed {
            message,
            retry: None,
        };
    }

    /// The reader asks to send the failed message again.
    pub fn retry(&mut self) -> Option<String> {
        let SendState::Failed { retry, .. } = &self.state else {
            return None;
        };
        let message = retry.clone()?;
        self.state = SendState::Pending;
        Some(message)
    }
}

/// The character one key produced, when it produced one. Used by the prompt
/// card, which still reads raw key events; the composer itself edits through
/// its textarea.
pub fn typed_character(key: &str, key_char: Option<&str>, shift: bool) -> Option<String> {
    if let Some(character) = key_char.filter(|character| !character.is_empty()) {
        return Some(character.to_string());
    }
    let mut characters = key.chars();
    let first = characters.next()?;
    if characters.next().is_some() {
        return None;
    }
    if shift && first.is_ascii_alphabetic() {
        return Some(first.to_ascii_uppercase().to_string());
    }
    Some(first.to_string())
}

/// The message a failed send shows: one sentence, never a raw error.
pub fn send_error_message(error: &str) -> String {
    if error == AGENT_GONE {
        "This agent is no longer running.".to_string()
    } else {
        "Couldn't send the message. Try again.".to_string()
    }
}

/// The message a failed stop shows: one sentence, never a raw error.
pub fn stop_error_message(error: &str) -> String {
    if error == AGENT_GONE {
        "This agent is no longer running.".to_string()
    } else {
        "Couldn't stop the agent.".to_string()
    }
}

/// Settles the composer's state after a send: the agent has the message, or
/// the reader is told why it did not go.
pub fn settle_send(model: &mut ComposerModel, result: Result<(), String>) {
    match result {
        Ok(()) => model.settled(),
        Err(error) => model.failed(send_error_message(&error)),
    }
}

/// Settles the composer's state after a stop: the agent's turn was
/// interrupted, or the reader is told why it did not go.
pub fn settle_stop(model: &mut ComposerModel, result: Result<(), String>) {
    match result {
        Ok(()) => model.settled(),
        Err(error) => model.failed_stop(stop_error_message(&error)),
    }
}

fn clipboard_image_extension(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Webp => "webp",
        ImageFormat::Gif => "gif",
        ImageFormat::Svg => "svg",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Tiff => "tiff",
        ImageFormat::Ico => "ico",
        ImageFormat::Pnm => "pnm",
    }
}

/// What the wire's answer to a send means: a success settles it; an error
/// carries the engine's plain-language message, never a bare status code.
fn message_result(result: (u16, Value)) -> Result<(), String> {
    let (status, body) = result;
    if (200..300).contains(&status) {
        return Ok(());
    }
    let message = body
        .pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or("The message did not reach the agent.");
    Err(message.to_string())
}

/// The Chat Lens composer: the reader's message box.
///
/// The box is the only way the reader drives the conversation from the Chat
/// Lens: it types the draft, sends it through the [`PaneSeam`], and stops the
/// agent's turn. The rules live in [`ComposerModel`]; this draws them and
/// talks to the seam.
pub struct Composer {
    model: ComposerModel,
    seam: Option<Arc<dyn PaneSeam>>,
    /// The wire, when the box sends through the engine's message route: the
    /// ledger and the queue live behind it, not behind the raw PTY write.
    engine: Option<Arc<dyn Runtime>>,
    /// The pane the wire talks about.
    pane_id: String,
    /// The real text field: caret, selection, undo/redo and IME live here.
    /// `model.draft` mirrors its value (see `sync_draft_from_textarea`).
    textarea: gpui_kit::Entity<TextareaState>,
    _textarea_subscription: Subscription,
    /// The textarea's own focus handle, cloned at construction so
    /// `focus_handle()` names the field the reader actually types into.
    focus_handle: FocusHandle,
    /// The two read-only affordance labels are tab stops so a keyboard or
    /// screen reader can reach them in the same order as the two buttons.
    access_mode_focus: FocusHandle,
    model_focus: FocusHandle,
    /// A prompt card is waiting: the agent wants an answer, not a message.
    blocked: bool,
    /// How the box says to answer the agent's question.
    answer_hint: Option<String>,
    /// The agent is working: the stop control is live.
    running: bool,
    /// What the Dictate affordance is doing.
    dictate: DictateState,
    /// A short note about the last dictation attempt, shown in the tooltip.
    dictate_note: Option<String>,
    /// The running capture, so Stop can end it. Windows only: the voice seam
    /// (WASAPI capture + whisper-rs) is a Windows-only dependency.
    #[cfg(windows)]
    voice_capture: Option<crate::voice::capture::VoiceCaptureService>,
}

/// What the composer asks its owner to do: the pane's pickers can only name a
/// choice, because the chat owns the runtime and the pane id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerEvent {
    /// The reader picked this model id in the picker.
    ModelSelected(String),
    /// The reader picked this permission mode in the picker.
    AccessSelected(String),
}

impl gpui_kit::EventEmitter<ComposerEvent> for Composer {}

impl Composer {
    /// A composer with no agent behind it yet.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let textarea = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(2)
                .auto_grow(2, 8)
                .placeholder("Ask anything, @ to mention files, / for commands")
                .submit_on_enter(true)
        });
        let focus_handle = textarea.read(cx).focus_handle(cx);
        let subscription =
            cx.subscribe_in(
                &textarea,
                window,
                |this, state, event, window, cx| match event {
                    InputEvent::Change => {
                        this.model.set_draft(state.read(cx).value().to_string());
                        cx.notify();
                    }
                    // `secondary` is Ctrl/Cmd+Enter (the opposite delivery);
                    // a shifted Enter already inserted its newline in the
                    // textarea and emitted PressEnter after the Change, so it
                    // must not send.
                    InputEvent::PressEnter { secondary, shift } => {
                        if !shift {
                            this.submit(*secondary, window, cx);
                        }
                    }
                    InputEvent::Focus | InputEvent::Blur => cx.notify(),
                },
            );
        Self {
            model: ComposerModel::new(),
            seam: None,
            engine: None,
            pane_id: String::new(),
            textarea,
            _textarea_subscription: subscription,
            focus_handle,
            access_mode_focus: cx.focus_handle().tab_stop(true),
            model_focus: cx.focus_handle().tab_stop(true),
            blocked: false,
            answer_hint: None,
            running: false,
            dictate: DictateState::Idle,
            dictate_note: None,
            #[cfg(windows)]
            voice_capture: None,
        }
    }

    /// Keep the textarea (and its placeholder) in step with the model when
    /// the model moved without the widget — a reset for a new agent, a token
    /// a caller recorded. Typing already mirrors the other way on every
    /// `Change`, so this is a no-op while the reader types.
    fn sync_textarea_to_model(
        &mut self,
        placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.model.draft().to_string();
        if self.textarea.read(cx).value() != draft {
            self.textarea
                .update(cx, |state, cx| state.set_value(draft, window, cx));
        }
        let current = self
            .textarea
            .read(cx)
            .presentation()
            .placeholder()
            .to_string();
        if current != placeholder {
            let placeholder = placeholder.to_string();
            self.textarea.update(cx, |state, cx| {
                state.set_placeholder(placeholder, window, cx)
            });
        }
    }

    /// Mirror the textarea's value into the model, the draft the send rules
    /// read. The textarea owns the caret and the text; the model is a copy.
    fn sync_draft_from_textarea(&mut self, cx: &App) {
        let value = self.textarea.read(cx).value().to_string();
        self.model.set_draft(value);
    }

    /// Insert text at the textarea's caret (a mention, a command, a paste),
    /// then re-mirror the draft from the widget.
    fn insert_text_at_caret(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.textarea
            .update(cx, |state, cx| state.insert(text.to_string(), window, cx));
        self.sync_draft_from_textarea(cx);
    }

    /// Clear the textarea after its words went on their way. The model draft
    /// was already cleared by `begin_send_request`.
    fn clear_textarea(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.textarea
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.model.set_draft(String::new());
    }

    /// Send on Enter: a plain Enter uses the chosen delivery, a secondary
    /// (Ctrl/Cmd+) Enter uses the opposite for this one send — the delivery
    /// the chip promises — without changing the reader's chosen preference.
    /// A blocked composer (a prompt card is waiting) never sends.
    fn submit(&mut self, secondary: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.blocked {
            return;
        }
        if secondary {
            self.model.toggle_delivery();
        }
        let sent = self.send(cx);
        if secondary {
            self.model.toggle_delivery();
        }
        if sent {
            self.clear_textarea(window, cx);
            cx.notify();
        }
    }

    /// The agent this composer talks to.
    pub fn attach(&mut self, seam: Arc<dyn PaneSeam>) {
        self.seam = Some(seam);
    }

    /// The wire the composer sends through: the engine records the message and
    /// its chips, and queues it behind the agent's turn when asked.
    pub fn attach_wire(&mut self, engine: Arc<dyn Runtime>, pane_id: String) {
        self.engine = Some(engine);
        self.pane_id = pane_id;
    }

    /// Attach the paths the reader picked or dropped. A directory becomes a
    /// folder chip; anything else a file chip. Nothing is read or copied: the
    /// chip is the path, and the agent opens it.
    fn add_paths(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) {
        use orion_core::engine::composer::AttachmentKind;
        for path in paths {
            let label = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string());
            let kind = if path.is_dir() {
                AttachmentKind::Folder
            } else {
                AttachmentKind::File
            };
            self.model.add_attachment(Attachment {
                kind,
                path: Some(path.display().to_string()),
                id: None,
                label,
            });
        }
        cx.notify();
    }

    /// Open the platform's path picker and attach what the reader chose.
    fn pick_attachments(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("Attach files or folders".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = match receiver.await {
                Ok(Ok(Some(paths))) => paths,
                _ => return,
            };
            let _ = this.update(cx, |this, cx| this.add_paths(&paths, cx));
        })
        .detach();
    }

    /// Whether the agent is working: the stop control is live while it is,
    /// and quiet while it does not.
    pub fn set_running(&mut self, running: bool) {
        self.running = running;
    }

    /// A new agent: the old draft belonged to the old agent, and a
    /// recording in flight is ended rather than appended to the new one.
    pub fn reset(&mut self) {
        #[cfg(windows)]
        if let Some(service) = self.voice_capture.take() {
            service.stop();
        }
        self.dictate = DictateState::Idle;
        self.model.reset();
    }

    /// A prompt card is waiting: the composer stops accepting messages.
    pub fn set_blocked(&mut self, blocked: bool) {
        self.blocked = blocked;
    }

    /// How the box says to answer the agent's question.
    pub fn set_answer_hint(&mut self, hint: Option<String>) {
        self.answer_hint = hint;
    }

    /// The state behind the box.
    pub fn model(&self) -> &ComposerModel {
        &self.model
    }

    /// Mutable access to the state behind the box, for local affordances
    /// such as attaching a snapshot chip.
    pub fn model_mut(&mut self) -> &mut ComposerModel {
        &mut self.model
    }

    /// Set the models the picker lists. Local UI state only.
    pub fn set_model_options(&mut self, options: Vec<ModelOption>) {
        self.model.set_model_options(options);
    }

    /// Set the selected model, by the provider's id. Local UI state only.
    pub fn set_model_label(&mut self, label: String) {
        self.model.set_model_label(label);
    }

    /// Set how a model choice reaches the pane. Local UI state only.
    pub fn set_model_switch(&mut self, switch: String) {
        self.model.set_model_switch(switch);
    }

    /// The picker's last refused choice, when a model or permission change
    /// did not land.
    pub fn picker_error(&self) -> Option<&str> {
        self.model.picker_error()
    }

    /// Set or clear the picker's refusal line. Local UI state only.
    pub fn set_picker_error(&mut self, error: Option<String>) {
        self.model.set_picker_error(error);
    }

    /// Replace the `@` sources the picker lists.
    pub fn set_mention_options(&mut self, options: Vec<MentionOption>) {
        self.model.set_mention_options(options);
    }

    /// Replace the `/` commands the picker lists.
    pub fn set_command_options(&mut self, options: Vec<CommandOption>) {
        self.model.set_command_options(options);
    }

    /// Set the permission mode the picker points at, by wire word.
    pub fn set_access_mode(&mut self, mode: String) {
        self.model.set_access_mode(mode);
    }

    /// Replace the modes the access picker lists.
    pub fn set_access_options(&mut self, options: Vec<AccessOption>) {
        self.model.set_access_options(options);
    }

    /// Set when an access choice applies. Local UI state only.
    pub fn set_access_applies(&mut self, applies: String) {
        self.model.set_access_applies(applies);
    }

    /// Set the mode's plain-language name, which the picker shows when the
    /// provider's list has not arrived yet.
    pub fn set_access_mode_label(&mut self, label: String) {
        self.model.set_access_mode_label(label);
    }

    /// The handle the box takes the focus with.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    /// Give the box the focus.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus_handle.focus(window, cx);
    }

    /// Whether the composer is waiting on a prompt card.
    pub fn is_blocked(&self) -> bool {
        self.blocked
    }

    /// Escape stops a running agent. The textarea owns every text key and
    /// propagates Escape, so the wrapper's `on_key_down` is the only place
    /// left that needs it. Only a running agent can be stopped: an idle
    /// agent must not be sent an interrupt, and a blocked composer leaves
    /// the keyboard to the prompt card.
    fn on_escape_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.blocked {
            return;
        }
        if ev.keystroke.key.eq_ignore_ascii_case("escape") && self.running {
            self.stop(cx);
        }
    }

    /// Handle one clipboard paste through the textarea's `on_paste` hook.
    /// Plain text falls through to the textarea's own insertion at the
    /// caret; files and folders become chips, and an image is saved as a
    /// local file under the app data attachments dir on a background
    /// thread, then attached as a normal file chip. No bytes are logged,
    /// uploaded, or fetched. Returns true when the paste was consumed.
    fn handle_paste(
        &mut self,
        item: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.blocked {
            // The agent is waiting for an answer: the card owns the keyboard.
            return true;
        }
        let has_non_text = item
            .entries
            .iter()
            .any(|entry| !matches!(entry, ClipboardEntry::String(_)));
        if !has_non_text {
            return false;
        }
        for entry in &item.entries {
            match entry {
                ClipboardEntry::String(string) => {
                    self.insert_text_at_caret(string.text(), window, cx);
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    self.add_paths(&paths.0, cx);
                }
                ClipboardEntry::Image(image) => {
                    let ext = clipboard_image_extension(image.format).to_string();
                    let bytes = image.bytes.clone();
                    let id = image.id;
                    let dir = default_data_dir().join("attachments");
                    cx.spawn(async move |this, cx| {
                        let saved = cx
                            .background_executor()
                            .spawn(async move { save_clipboard_image(&dir, &ext, &bytes, id) })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if let Ok(path) = saved {
                                this.model.attach_saved_image_path(path, "Pasted image");
                                cx.notify();
                            }
                            // On failure no chip is added and nothing is logged.
                        });
                    })
                    .detach();
                }
            }
        }
        cx.notify();
        true
    }

    /// Send the draft to the agent. Returns whether a send began.
    fn send(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((message, attachments, delivery)) = self.model.begin_send_request() else {
            return false;
        };
        self.deliver_with(message, attachments, delivery, cx);
        true
    }

    /// Send the failed message again. The chips went with the first attempt:
    /// the ledger kept them.
    fn retry(&mut self, cx: &mut Context<Self>) {
        let Some(message) = self.model.retry() else {
            return;
        };
        let delivery = self.model.delivery();
        self.deliver_with(message, Vec::new(), delivery, cx);
    }

    /// Deliver a message to the agent.
    ///
    /// Through the wire, the engine writes the prompt, records the ledger row
    /// and the chips, and queues it behind the turn when asked. Without a
    /// wire, the seam writes the prompt straight to the pane. Either way the
    /// write happens off the UI thread, so the box shows the message on its
    /// way and a pane that has gone says so when the answer comes back.
    fn deliver_with(
        &mut self,
        message: String,
        attachments: Vec<Attachment>,
        delivery: Delivery,
        cx: &mut Context<Self>,
    ) {
        if let (Some(engine), false) = (self.engine.clone(), self.pane_id.is_empty()) {
            self.running = true;
            let pane_id = self.pane_id.clone();
            let body = json!({
                "pane_id": pane_id,
                "text": message,
                "attachments": attachments,
                "delivery": match delivery {
                    Delivery::Queue => "queue",
                    Delivery::Steer => "steer",
                },
            });
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { engine.http("POST", "/api/pane/message", &body) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.pane_id != pane_id {
                        return;
                    }
                    settle_send(&mut this.model, message_result(result));
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        let Some(seam) = self.seam.clone() else {
            self.model
                .failed("This agent is no longer running.".to_string());
            cx.notify();
            return;
        };
        // The agent starts working on the message the moment it goes out.
        self.running = true;
        let sent_to = Arc::clone(&seam);
        cx.spawn(async move |this, cx| {
            let writer = Arc::clone(&sent_to);
            let result = cx
                .background_executor()
                .spawn(async move { writer.submit(&message) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Another agent took the box meanwhile: this answer belongs to
                // a pane that is no longer on screen.
                if !this
                    .seam
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &sent_to))
                {
                    return;
                }
                settle_send(&mut this.model, result);
                cx.notify();
            });
        })
        .detach();
    }

    /// Interrupt the agent's turn.
    ///
    /// The write happens off the UI thread, like the send: the frame never
    /// waits on the agent's pipe.
    fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(seam) = self.seam.clone() else {
            self.model
                .failed_stop("This agent is no longer running.".to_string());
            cx.notify();
            return;
        };
        let stopped = Arc::clone(&seam);
        cx.spawn(async move |this, cx| {
            let writer = Arc::clone(&stopped);
            let result = cx
                .background_executor()
                .spawn(async move { writer.stop() })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Another agent took the box meanwhile: this answer belongs to
                // a pane that is no longer on screen.
                if !this
                    .seam
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &stopped))
                {
                    return;
                }
                settle_stop(&mut this.model, result);
                cx.notify();
            });
        })
        .detach();
    }

    /// The Dictate affordance: start a recording, stop one, or wait out a
    /// transcription already in progress.
    fn toggle_dictation(&mut self, cx: &mut Context<Self>) {
        match self.dictate {
            DictateState::Idle => self.start_dictation(cx),
            DictateState::Recording => self.stop_dictation(cx),
            DictateState::Transcribing => {}
        }
    }

    /// Start capturing the microphone. The capture runs on its own thread;
    /// this stores the handle, then drains the samples in the background
    /// until the channel closes, and only then transcribes and appends.
    #[cfg(windows)]
    fn start_dictation(&mut self, cx: &mut Context<Self>) {
        let (voice_enabled, voice_model_path) = crate::settings::voice_prefs(cx);
        if self.blocked
            || !voice_enabled
            || voice_model_path.trim().is_empty()
            || self.dictate != DictateState::Idle
        {
            return;
        }
        let model_path = voice_model_path.trim().to_string();
        self.dictate_note = None;
        let (service, samples) = crate::voice::capture::start_capture();
        self.voice_capture = Some(service);
        self.dictate = DictateState::Recording;
        cx.notify();
        cx.spawn(async move |this, cx| {
            // The capture thread drops its sender on stop, on the 60 s cap
            // or on error: the closed channel is the signal to transcribe.
            // Samples stay in memory; nothing is logged or persisted.
            let mut audio = Vec::new();
            while let Ok(chunk) = samples.recv_async().await {
                audio.extend_from_slice(&chunk);
            }
            let transcribe = this
                .update(cx, |this, cx| {
                    if this.dictate != DictateState::Recording {
                        // The box was reset while recording: the audio
                        // belongs to the agent that is gone.
                        return false;
                    }
                    this.dictate = DictateState::Transcribing;
                    this.voice_capture = None;
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !transcribe || audio.is_empty() {
                let _ = this.update(cx, |this, cx| {
                    this.dictate = DictateState::Idle;
                    cx.notify();
                });
                return;
            }
            let path = std::path::PathBuf::from(model_path);
            let text = cx
                .background_executor()
                .spawn(async move {
                    use crate::voice::transcribe::{
                        is_whisper_runtime_active, load_model, transcribe_bytes,
                    };
                    if !is_whisper_runtime_active() && !load_model(&path) {
                        // The samples are dropped with this task.
                        return None;
                    }
                    Some(transcribe_bytes(&audio))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.dictate = DictateState::Idle;
                match text {
                    Some(text) => this.model.append_transcript(&text),
                    None => {
                        this.dictate_note =
                            Some("The voice model could not be loaded.".to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Non-Windows: the voice seam is not compiled (whisper-rs is a
    /// Windows-only dependency), so there is nothing to start.
    #[cfg(not(windows))]
    fn start_dictation(&mut self, _cx: &mut Context<Self>) {}

    /// Stop the capture. The capture thread exits on its own and the drain
    /// task picks the transcription up; the UI thread never waits on it.
    fn stop_dictation(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        if let Some(service) = self.voice_capture.as_ref() {
            service.stop();
        }
        cx.notify();
    }

    /// The Dictate affordance: records the microphone, transcribes the
    /// samples locally with Whisper, and appends the words to the draft.
    /// It is disabled until voice is enabled with a model path, says Stop
    /// while recording, and Transcribing… while the model works.
    fn dictate_button(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (voice_enabled, voice_model_path) = crate::settings::voice_prefs(cx);
        let shape = dictate_affordance(
            cfg!(windows),
            self.blocked,
            voice_enabled,
            &voice_model_path,
            self.dictate,
        );
        let hint = match (self.dictate, &self.dictate_note) {
            (DictateState::Idle, Some(note)) => note.clone(),
            _ => shape.hint.clone(),
        };
        Button::new("composer-affordance-dictate-button")
            .label(shape.label)
            .ghost()
            .xsmall()
            .accessibility_label(format!("Dictate: {hint}"))
            .tooltip(hint)
            .disabled(!shape.enabled)
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_dictation(cx);
            }))
            .into_any_element()
    }

    /// The model affordance: a picker when the provider names models, and a
    /// plain disabled label when it does not. Picking a model asks the owner to
    /// send the choice; the label moves only once the pane accepts it.
    fn model_picker(&self, cx: &mut Context<Self>, text: String) -> gpui_kit::AnyElement {
        let options = self.model.model_options().to_vec();
        let current = self.model.model_label().to_string();
        let suffix = match self.model.model_switch() {
            "in_place" => " (live)",
            "relaunch" => " (on restart)",
            _ => "",
        };
        let picker = Button::new("composer-affordance-model-button")
            .label(short_model_label(&text))
            .ghost()
            .xsmall()
            .accessibility_label(format!("Model: {text}"))
            .tooltip("Choose the model")
            .disabled(options.is_empty());
        if options.is_empty() {
            // A provider with no known models offers nothing to pick.
            return picker.into_any_element();
        }
        let view = cx.entity();
        picker
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu;
                for option in &options {
                    let id = option.id.clone();
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("{}{suffix}", option.label))
                            .checked(option.id == current)
                            .on_click(move |_, _, cx| {
                                view.update(cx, |_this, cx| {
                                    cx.emit(ComposerEvent::ModelSelected(id.clone()));
                                });
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    /// The access affordance: a picker over the modes the pane's provider can
    /// enforce, and a plain label when it names none. Picking a mode asks the
    /// owner to record it; the label moves only once the pane accepts it. A
    /// live agent keeps the mode it was launched with, so a choice made while
    /// it runs lands on the next launch and the control says so.
    fn access_picker(&self, cx: &mut Context<Self>, text: String) -> gpui_kit::AnyElement {
        let options = self.model.access_options().to_vec();
        let current = self.model.access_mode().to_string();
        let suffix = if self.model.access_applies() == "next_launch" {
            " (on restart)"
        } else {
            ""
        };
        let button_text = format!("{text}{suffix}");
        let picker = Button::new("composer-affordance-access-button")
            .label(button_text.clone())
            .ghost()
            .xsmall()
            .accessibility_label(format!("Permissions: {button_text}"))
            .tooltip("Choose when the agent asks before it acts")
            .disabled(options.is_empty());
        if options.is_empty() {
            // A provider with no verified flag offers nothing to pick.
            return picker.into_any_element();
        }
        let view = cx.entity();
        picker
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu.min_w(px(300.0));
                for option in &options {
                    let id = option.id.clone();
                    let label = option.label.clone();
                    let detail = option.detail.clone();
                    let checked = option.id == current;
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            let theme = Theme::current();
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(div().child(label.clone()))
                                .child(
                                    div()
                                        .text_size(px(theme.font_ui_secondary()))
                                        .text_color(theme.token_text_muted())
                                        .child(detail.clone()),
                                )
                        })
                        .checked(checked)
                        .on_click(move |_, _, cx| {
                            view.update(cx, |_this, cx| {
                                cx.emit(ComposerEvent::AccessSelected(id.clone()));
                            });
                        }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    /// The `@` affordance: a plain token when no sources were read, otherwise
    /// the engine's list. A path inserts its label and becomes a chip; a
    /// thread, project or model is a reference chip and adds no text.
    fn mention_menu(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let button = Button::new("composer-affordance-mention-button")
            .label("@")
            .text()
            .xsmall()
            .accessibility_label("Insert mention")
            .tooltip("Reference a file, folder, thread, project or model")
            .disabled(self.blocked);
        let options = self.model.mention_options().to_vec();
        if options.is_empty() {
            return button
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.blocked {
                        return;
                    }
                    // Records the token; the insert re-mirrors the draft
                    // from the textarea, at the caret.
                    this.model.insert_mention("@file");
                    this.insert_text_at_caret("@file", window, cx);
                    cx.notify();
                }))
                .into_any_element();
        }
        let view = cx.entity();
        button
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu;
                for option in &options {
                    let option = option.clone();
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(format!("@{}", option.label)).on_click(
                        move |_, window, cx| {
                            view.update(cx, |this, cx| {
                                this.choose_mention(option.clone(), window, cx);
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            })
            .into_any_element()
    }

    /// The `/` affordance: the provider's commands, or a plain token when the
    /// provider names none. `pick_model` opens the model picker's list by
    /// writing `/model`; the reader picks from the model button.
    fn command_menu(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let button = Button::new("composer-affordance-command-button")
            .label("/")
            .text()
            .xsmall()
            .accessibility_label("Insert slash command")
            .tooltip("Insert slash command")
            .disabled(self.blocked);
        let options = self.model.command_options().to_vec();
        if options.is_empty() {
            return button
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.blocked {
                        return;
                    }
                    // Records the token; the insert re-mirrors the draft
                    // from the textarea, at the caret.
                    this.model.insert_slash_command("/review");
                    this.insert_text_at_caret("/review", window, cx);
                    cx.notify();
                }))
                .into_any_element();
        }
        let view = cx.entity();
        button
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu;
                for option in &options {
                    let option = option.clone();
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(format!("/{}", option.name)).on_click(
                        move |_, window, cx| {
                            view.update(cx, |this, cx| {
                                let token = format!("/{} ", option.name);
                                // Records the token; the insert re-mirrors
                                // the draft from the textarea, at the caret.
                                this.model.insert_slash_command(&token);
                                this.insert_text_at_caret(&token, window, cx);
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            })
            .into_any_element()
    }

    /// A chosen `@` source: a path becomes a chip, and a reference chip is
    /// kept without adding text to the prompt.
    fn choose_mention(
        &mut self,
        option: MentionOption,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use orion_core::engine::composer::AttachmentKind;
        let kind = match option.kind.as_str() {
            "file" => Some(AttachmentKind::File),
            "folder" => Some(AttachmentKind::Folder),
            "thread" => Some(AttachmentKind::Thread),
            "project" => Some(AttachmentKind::Project),
            "model" => Some(AttachmentKind::Model),
            _ => None,
        };
        if let Some(kind) = kind {
            self.model.add_attachment(Attachment {
                kind,
                path: option.path.clone(),
                id: option.id.clone(),
                label: option.label.clone(),
            });
        }
        if let Some(path) = &option.path {
            let name = std::path::Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.clone());
            self.insert_text_at_caret(&format!("@{name} "), window, cx);
        } else {
            self.insert_text_at_caret(&format!("@{} ", option.label), window, cx);
        }
    }

    /// The local-only affordance row: mention, command, access mode and model.
    /// The buttons insert tokens into the draft; the labels only read local
    /// state. Nothing here fetches data, stores a secret, or sends a message.
    fn render_affordances(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let theme = Theme::current();
        let access_text = self.model.access_button_label();
        let model_text = self.model.model_button_label();

        let mention = div()
            .id("composer-affordance-mention")
            .debug_selector(|| "composer-affordance-mention".to_string())
            .test_support()
            .aria_label("Insert mention")
            .flex()
            .items_center()
            .justify_center()
            .h(px(TOUCH_TARGET_PX))
            .min_w(px(TOUCH_TARGET_PX))
            .child(self.mention_menu(cx));

        let command = div()
            .id("composer-affordance-command")
            .debug_selector(|| "composer-affordance-command".to_string())
            .test_support()
            .aria_label("Insert slash command")
            .flex()
            .items_center()
            .justify_center()
            .h(px(TOUCH_TARGET_PX))
            .min_w(px(TOUCH_TARGET_PX))
            .child(self.command_menu(cx));

        let attach = TouchTarget::new("composer-affordance-attach")
            .debug_selector(|| "composer-affordance-attach".to_string())
            .aria_label("Attach files or folders")
            .child(
                Button::new("composer-affordance-attach-button")
                    .label("Attach")
                    .ghost()
                    .xsmall()
                    .accessibility_label("Attach files or folders")
                    .tooltip("Attach files or folders")
                    .disabled(self.blocked)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.blocked {
                            return;
                        }
                        this.pick_attachments(cx);
                    })),
            );

        let delivery = self.model.delivery();
        let delivery_label = match delivery {
            Delivery::Queue => "Queue",
            Delivery::Steer => "Steer",
        };
        let delivery_hint = match delivery {
            Delivery::Queue => "Enter queues behind the turn; Ctrl+Enter steers into it",
            Delivery::Steer => "Enter steers into the turn; Ctrl+Enter queues behind it",
        };
        let delivery_button = TouchTarget::new("composer-affordance-delivery")
            .debug_selector(|| "composer-affordance-delivery".to_string())
            .child(
                Button::new("composer-affordance-delivery-button")
                    .label(delivery_label)
                    .ghost()
                    .xsmall()
                    .accessibility_label(format!("Delivery: {delivery_hint}"))
                    .tooltip(delivery_hint)
                    .disabled(self.blocked)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.blocked {
                            return;
                        }
                        this.model.toggle_delivery();
                        cx.notify();
                    })),
            );

        let dictate = TouchTarget::new("composer-affordance-dictate")
            .debug_selector(|| "composer-affordance-dictate".to_string())
            .aria_label("Dictate a message")
            .child(self.dictate_button(cx));

        // The permissive class (full access) tints the chip amber; every
        // other mode stays on the neutral panel fill.
        let permissive = self.model.access_is_permissive();
        let access_label = div()
            .id("composer-affordance-access")
            .debug_selector(|| "composer-affordance-access".to_string())
            .test_support()
            .track_focus(&self.access_mode_focus)
            .flex()
            .items_center()
            .h(px(TOUCH_TARGET_PX))
            .px(px(theme.space_2()))
            .rounded(px(theme.radius_control()))
            .bg(if permissive {
                theme.status_blocked_tint
            } else {
                theme.panel_bg()
            })
            .text_size(px(theme.font_ui_secondary()))
            .text_color(if permissive {
                theme.warning_amber
            } else {
                theme.token_text_muted()
            })
            .child(self.access_picker(cx, access_text));

        let model = div()
            .id("composer-affordance-model")
            .debug_selector(|| "composer-affordance-model".to_string())
            .test_support()
            .track_focus(&self.model_focus)
            .flex()
            .items_center()
            .h(px(TOUCH_TARGET_PX))
            .px(px(theme.space_2()))
            .rounded(px(theme.radius_control()))
            .bg(theme.panel_bg())
            .text_size(px(theme.font_ui_secondary()))
            .text_color(theme.token_text_muted())
            .child(self.model_picker(cx, model_text));

        // A refused model or permission change says so under the pickers it
        // belongs to, in one sentence, until the next accepted choice clears
        // it. The pickers keep showing what actually runs.
        let picker_error = self.model.picker_error().map(|message| {
            div()
                .id("composer-picker-error")
                .debug_selector(|| "composer-picker-error".to_string())
                .test_support()
                .text_size(px(theme.font_ui_secondary()))
                .text_color(theme.danger_text)
                .aria_label(message.to_string())
                .child(message.to_string())
        });

        div()
            .id("composer-affordances")
            .debug_selector(|| "composer-affordances".to_string())
            .flex()
            .flex_row()
            // Top, not center: a refusal line under the pickers must not
            // shift the control row it describes.
            .items_start()
            .justify_between()
            .gap(px(theme.space_2()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(theme.space_2()))
                    .child(mention)
                    .child(command)
                    .child(attach)
                    .child(delivery_button)
                    .child(dictate),
            )
            .child(
                // The two pickers and their shared refusal line are one
                // trailing cluster: the line sits under the pickers, on their
                // trailing spine.
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(theme.space_1()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(theme.space_2()))
                            .child(access_label)
                            .child(model),
                    )
                    .children(picker_error),
            )
            .into_any_element()
    }

    /// The chip shelf above the box: one pill per attached path or reference.
    /// Removing a pill detaches it; nothing is read or copied.
    fn render_chips(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        if self.model.attachments().is_empty() {
            return None;
        }
        let theme = Theme::current();
        let mut row = div()
            .id("composer-chips")
            .debug_selector(|| "composer-chips".to_string())
            .test_support()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(theme.space_1()))
            .w_full();
        for (index, chip) in self.model.attachments().iter().enumerate() {
            let label = if chip.label.is_empty() {
                chip.path
                    .as_deref()
                    .map(|path| {
                        std::path::Path::new(path)
                            .file_name()
                            .map(|name| name.to_string_lossy().to_string())
                            .unwrap_or_else(|| path.to_string())
                    })
                    .unwrap_or_else(|| "reference".to_string())
            } else {
                chip.label.clone()
            };
            row = row.child(
                div()
                    .id(("composer-chip", index))
                    .debug_selector(|| "composer-chip".to_string())
                    .test_support()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(theme.space_1()))
                    .h(px(28.0))
                    .px(px(theme.space_2()))
                    .rounded(px(theme.radius_control()))
                    .bg(theme.panel_bg())
                    .border_1()
                    .border_color(theme.border_subtle())
                    .text_size(px(theme.font_ui_caption()))
                    .text_color(theme.token_text_muted())
                    .child(
                        div()
                            .min_w(px(0.0))
                            .max_w(px(220.0))
                            .truncate()
                            .child(label),
                    )
                    .child(
                        Button::new(("composer-chip-remove", index))
                            .label("×")
                            .text()
                            .xsmall()
                            .min_w(px(28.0))
                            .min_h(px(28.0))
                            .accessibility_label("Remove attachment")
                            .tooltip("Remove attachment")
                            .disabled(self.blocked)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.model.remove_attachment(index);
                                cx.notify();
                            })),
                    ),
            );
        }
        Some(row.into_any_element())
    }

    /// The note under the box: why a send failed, or what the box is waiting
    /// for.
    fn render_note(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let theme = Theme::current();
        if let Some(failure) = self.model.failure() {
            let mut note = div()
                .id("composer-note-failed")
                .debug_selector(|| "composer-failed".to_string())
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(SPACE_3))
                .px_3()
                .text_size(px(theme.font_ui_secondary()))
                .text_color(theme.danger_text)
                .child(failure.to_string());
            // Only a send has words to send again: a failed stop offers no
            // retry, because there is nothing to retry.
            if self.model.can_retry() {
                note = note.child(
                    div()
                        .id("composer-retry")
                        .debug_selector(|| "composer-retry".to_string())
                        .flex()
                        .child(
                            Button::new("composer-retry")
                                .label("Try again")
                                .primary()
                                .min_h(px(TOUCH_TARGET_PX))
                                .min_w(px(TOUCH_TARGET_PX))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.retry(cx);
                                    cx.notify();
                                })),
                        ),
                );
            }
            return Some(note.into_any_element());
        }
        if self.blocked {
            return Some(
                div()
                    .id("composer-note-blocked")
                    .debug_selector(|| "composer-blocked".to_string())
                    .test_support()
                    .aria_label("Answer the question above to continue.")
                    .px_3()
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.text_dim)
                    .child("Answer the question above to continue.")
                    .into_any_element(),
            );
        }
        if self.model.state().is_pending() {
            return Some(
                div()
                    .id("composer-note-pending")
                    .debug_selector(|| "composer-pending".to_string())
                    .px_3()
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.text_dim)
                    .child("Sending…")
                    .into_any_element(),
            );
        }
        None
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        let placeholder = if self.blocked {
            self.answer_hint
                .clone()
                .unwrap_or_else(|| "Waiting for your answer…".to_string())
        } else {
            "Ask anything, @ to mention files, / for commands".to_string()
        };
        self.sync_textarea_to_model(&placeholder, window, cx);

        // The textarea owns the text keys, the caret and the paste; the
        // wrapper keeps the box's look, its click target and Escape (stop).
        let view = cx.entity().downgrade();
        let textarea = Textarea::new(&self.textarea)
            .appearance(false)
            .bordered(false)
            .disabled(self.blocked)
            .text_size(px(theme.font_ui_body()))
            .aria_label("Message")
            .on_paste(move |item, window, cx| {
                matches!(
                    view.update(cx, |this, cx| this.handle_paste(item, window, cx)),
                    Ok(true)
                )
            });

        // One hairline, not the kit's 3px half-opacity ring: the ring is the
        // heaviest line on a light screen and all but vanishes on the dark
        // ground. A neutral edge that steps up on focus reads in both themes.
        let focused = self.focus_handle.is_focused(window);
        let input = div()
            .id("composer-input")
            .debug_selector(|| "composer-input".to_string())
            .border_1()
            .border_color(if focused {
                theme.text_dim
            } else {
                theme.border_subtle()
            })
            .flex()
            .flex_col()
            .gap(px(theme.space_1()))
            .w_full()
            .min_h(px(50.0))
            .px(px(theme.space_3()))
            .py(px(theme.space_2()))
            .text_size(px(theme.font_ui_body()))
            .text_color(if self.blocked {
                theme.token_text_dim()
            } else {
                theme.text_primary()
            })
            .on_key_down(cx.listener(|this, ev, _, cx| {
                this.on_escape_key(ev, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    // While the agent waits for an answer the card owns the
                    // keyboard: the box must not take the focus away from it.
                    if !this.blocked {
                        this.focus_handle.focus(window, cx);
                    }
                }),
            )
            .child(textarea);

        let can_send = self.model.can_send() && !self.blocked;
        let can_stop = self.running && self.model.can_stop() && !self.blocked;

        // The wrapper stays sized so the click tests can always find it; only
        // the icon button inside comes and goes with the state it belongs to.
        let mut send = div()
            .id("composer-send")
            .debug_selector(|| "composer-send".to_string())
            .flex()
            .items_center()
            .justify_center()
            .w(px(TOUCH_TARGET_PX))
            .h(px(TOUCH_TARGET_PX));
        if can_send {
            send = send.child(
                Button::new("composer-send-button")
                    .icon(Icon::new(IconName::ArrowUp).size(theme.scaled_icon_size()))
                    .small()
                    .primary()
                    .accessibility_label("Send")
                    .tooltip("Send")
                    .disabled(!can_send)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.submit(false, window, cx);
                    })),
            );
        }

        let mut stop = div()
            .id("composer-stop")
            .debug_selector(|| "composer-stop".to_string())
            .flex()
            .items_center()
            .justify_center()
            .w(px(TOUCH_TARGET_PX))
            .h(px(TOUCH_TARGET_PX));
        if can_stop {
            stop = stop.child(
                Button::new("composer-stop")
                    .icon(Icon::new(IconName::Square))
                    .small()
                    .secondary()
                    .accessibility_label("Stop")
                    .tooltip("Stop")
                    .disabled(!can_stop)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stop(cx);
                        cx.notify();
                    })),
            );
        }

        let mut column = div()
            .id("chat-composer")
            .debug_selector(|| "chat-composer".to_string())
            .flex()
            .flex_col()
            .gap(px(theme.space_2()))
            .w_full()
            .max_w(px(CONTENT_W))
            .px(px(theme.space_3()))
            .pb(px(theme.space_2()))
            .mb_3()
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if !this.blocked {
                    this.add_paths(&paths.0, cx);
                }
            }));

        if let Some(chips) = self.render_chips(cx) {
            column = column.child(chips);
        }
        column = column.child(div().w_full().h(px(1.0)).bg(theme.border_subtle()));
        column = column.child(input);
        column = column.child(self.render_affordances(cx));
        if let Some(note) = self.render_note(cx) {
            column = column.child(note);
        }
        column = column.child(
            div()
                .id("composer-actions")
                .debug_selector(|| "composer-actions".to_string())
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(theme.space_2()))
                .child(stop)
                .child(send),
        );
        column.child(div().w_full().h(px(1.0)).bg(theme.border_subtle()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::test::TestQueryExt;
    use gpui_kit::test::TestWindowExt;
    #[::core::prelude::v1::test]
    fn an_empty_draft_cannot_be_sent() {
        let mut model = ComposerModel::new();
        assert!(!model.can_send());
        model.type_text("   ");
        assert!(!model.can_send(), "a draft of spaces is not a message");
        model.type_text("hello");
        assert!(model.can_send());
    }

    #[::core::prelude::v1::test]
    fn a_send_leaves_the_draft_and_goes_on_its_way() {
        let mut model = ComposerModel::new();
        model.type_text("  hello  ");
        let message = model.begin_send().expect("the draft has words");
        assert_eq!(message, "hello", "the message is trimmed");
        assert_eq!(model.draft(), "", "the draft is empty again");
        assert!(model.state().is_pending());
        assert!(!model.can_send(), "a send on its way cannot be sent twice");
        assert_eq!(model.sending(), Some("hello"));
    }

    #[::core::prelude::v1::test]
    fn a_failed_send_keeps_the_words_and_offers_a_retry() {
        let mut model = ComposerModel::new();
        model.type_text("hello");
        model.begin_send();
        model.failed("Couldn't send the message. Try again.".to_string());
        assert!(model.state().is_failed());
        assert_eq!(
            model.failure(),
            Some("Couldn't send the message. Try again.")
        );
        assert_eq!(
            model.retry(),
            Some("hello".to_string()),
            "a retry sends the same words"
        );
        assert!(model.state().is_pending());
    }

    #[::core::prelude::v1::test]
    fn a_retry_without_a_failed_send_does_nothing() {
        let mut model = ComposerModel::new();
        assert_eq!(model.retry(), None);
        model.type_text("hello");
        model.begin_send();
        assert_eq!(
            model.retry(),
            None,
            "a send on its way is not a failed send"
        );
    }

    /// A seam that records what the composer sent and stopped.
    #[derive(Default)]
    struct RecordingSeam {
        submitted: std::sync::Mutex<Vec<String>>,
        stops: std::sync::Mutex<usize>,
    }

    impl PaneSeam for RecordingSeam {
        fn submit(&self, message: &str) -> Result<(), String> {
            self.submitted
                .lock()
                .expect("lock")
                .push(message.to_string());
            Ok(())
        }

        fn stop(&self) -> Result<(), String> {
            *self.stops.lock().expect("lock") += 1;
            Ok(())
        }

        fn answer(&self, _prompt_id: &str, _option_index: usize) -> Result<(), String> {
            Err("unused".to_string())
        }

        fn answer_typed(&self, _prompt_id: &str, _text: &str) -> Result<(), String> {
            Err("unused".to_string())
        }

        fn prompt(&self) -> Option<orion_core::prompt::DetectedPrompt> {
            None
        }

        fn is_working(&self) -> bool {
            false
        }

        fn status(&self) -> orion_core::protocol::AgentStatus {
            orion_core::protocol::AgentStatus::Idle
        }

        fn agent_label(&self) -> String {
            "Agent".to_string()
        }
    }

    /// A composer in a window, clicked into focus the way a reader does.
    fn focused_composer(
        cx: &mut gpui_kit::TestAppContext,
    ) -> (gpui_kit::Entity<Composer>, gpui_kit::VisualTestContext) {
        let (root, cx) = cx.add_window_view(Composer::new);
        cx.update(|window, cx| window.render_frame(cx));
        let bounds = cx.debug_bounds("composer-input").expect("the box");
        cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
        (root, cx.clone())
    }

    fn dispatch(cx: &mut gpui_kit::VisualTestContext, keystroke: &'static str) {
        cx.update(|window, app| {
            window.dispatch_keystroke(gpui_kit::Keystroke::parse(keystroke).unwrap(), app);
        });
    }

    crate::orion_test!(
        fn typing_in_the_textarea_updates_the_draft(cx: &mut gpui_kit::TestAppContext) {
            let (root, mut cx) = focused_composer(cx);
            cx.simulate_input("hello");

            assert_eq!(
                cx.update(|_, app| root.read(app).model().draft().to_string()),
                "hello",
                "typed words land in the model draft"
            );
            assert_eq!(
                cx.update(|_, app| root.read(app).textarea.read(app).value().to_string()),
                "hello",
                "and in the textarea that shows them"
            );

            dispatch(&mut cx, "backspace");
            assert_eq!(
                cx.update(|_, app| root.read(app).model().draft().to_string()),
                "hell",
                "the textarea's own editing reaches the draft"
            );
        }
    );

    crate::orion_test!(
        fn shift_enter_writes_the_next_line_and_enter_sends(cx: &mut gpui_kit::TestAppContext) {
            let recording = Arc::new(RecordingSeam::default());
            let seam: Arc<dyn PaneSeam> = recording.clone();
            let (root, mut cx) = focused_composer(cx);
            cx.update(|_, app| root.update(app, |view, _| view.attach(seam)));
            cx.simulate_input("hello");

            dispatch(&mut cx, "shift-enter");
            assert_eq!(
                cx.update(|_, app| root.read(app).model().draft().to_string()),
                "hello\n",
                "shift+enter inserts a newline instead of sending"
            );
            assert!(
                recording.submitted.lock().expect("lock").is_empty(),
                "shift+enter never sends"
            );

            dispatch(&mut cx, "enter");
            cx.run_until_parked();
            assert_eq!(
                recording.submitted.lock().expect("lock").clone(),
                vec!["hello".to_string()],
                "enter sends the trimmed draft"
            );
            assert_eq!(
                cx.update(|_, app| root.read(app).model().draft().to_string()),
                "",
                "the draft leaves with the send"
            );
            assert_eq!(
                cx.update(|_, app| root.read(app).textarea.read(app).value().to_string()),
                "",
                "and the textarea is cleared with it"
            );
        }
    );

    crate::orion_test!(
        fn escape_stops_the_agent_only_while_it_is_running(cx: &mut gpui_kit::TestAppContext) {
            let recording = Arc::new(RecordingSeam::default());
            let seam: Arc<dyn PaneSeam> = recording.clone();
            let (root, mut cx) = focused_composer(cx);
            cx.update(|_, app| {
                root.update(app, |view, _| {
                    view.attach(seam);
                    view.set_running(true);
                })
            });

            dispatch(&mut cx, "escape");
            cx.run_until_parked();
            assert_eq!(
                *recording.stops.lock().expect("lock"),
                1,
                "escape interrupts a running agent"
            );

            cx.update(|_, app| root.update(app, |view, _| view.set_running(false)));
            dispatch(&mut cx, "escape");
            cx.run_until_parked();
            assert_eq!(
                *recording.stops.lock().expect("lock"),
                1,
                "an idle agent is not sent an interrupt"
            );
        }
    );

    crate::orion_test!(
        fn a_blocked_composer_does_not_send(cx: &mut gpui_kit::TestAppContext) {
            let recording = Arc::new(RecordingSeam::default());
            let seam: Arc<dyn PaneSeam> = recording.clone();
            let (root, mut cx) = focused_composer(cx);
            cx.update(|_, app| {
                root.update(app, |view, _| {
                    view.attach(seam);
                    view.set_blocked(true);
                    view.model_mut().type_text("hello");
                })
            });
            cx.update(|window, cx| window.render_frame(cx));

            dispatch(&mut cx, "enter");
            cx.simulate_input("more");
            cx.run_until_parked();

            assert!(
                recording.submitted.lock().expect("lock").is_empty(),
                "a blocked composer sends nothing"
            );
            assert!(
                !cx.update(|_, app| root.read(app).model().state().is_pending()),
                "and no send is left on its way"
            );
            assert_eq!(
                cx.update(|_, app| root.read(app).model().draft().to_string()),
                "hello",
                "the words stay put while the card owns the keyboard"
            );
        }
    );

    crate::orion_test!(
        fn pasted_paths_become_chips(cx: &mut gpui_kit::TestAppContext) {
            let (root, mut cx) = focused_composer(cx);

            cx.write_to_clipboard(gpui_kit::ClipboardItem {
                entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
                    vec![std::path::PathBuf::from("README.md")]
                        .into_iter()
                        .collect(),
                ))],
            });
            cx.simulate_keystrokes("ctrl-v");

            let attachments = cx.update(|_, app| {
                root.read(app)
                    .model()
                    .attachments()
                    .iter()
                    .map(|chip| (chip.path.clone().unwrap_or_default(), chip.label.clone()))
                    .collect::<Vec<_>>()
            });
            assert_eq!(
                attachments,
                vec![("README.md".to_string(), "README.md".to_string())],
                "a pasted path is one chip, and no text is typed for it"
            );
        }
    );

    #[::core::prelude::v1::test]
    fn typed_character_reports_the_character_the_key_produced() {
        // The platform reports the character a shifted key produced.
        assert_eq!(typed_character("h", Some("H"), true), Some("H".to_string()));

        // A platform that reports no character falls back to the key name.
        assert_eq!(
            typed_character("h", None, true),
            Some("H".to_string()),
            "a shifted letter is a capital"
        );
        assert_eq!(typed_character("h", None, false), Some("h".to_string()));
    }

    #[::core::prelude::v1::test]
    fn a_send_that_reaches_the_agent_settles_the_box() {
        let mut model = ComposerModel::new();
        model.type_text("hello");
        model.begin_send().expect("the draft has words");
        settle_send(&mut model, Ok(()));
        assert!(!model.state().is_pending(), "the agent has the message");
        assert_eq!(model.sending(), None);
    }

    #[::core::prelude::v1::test]
    fn a_failed_send_says_so_and_keeps_the_words() {
        let mut model = ComposerModel::new();
        model.type_text("hello");
        model.begin_send().expect("the draft has words");
        settle_send(&mut model, Err("pty closed".to_string()));
        assert!(model.state().is_failed());
        assert_eq!(
            model.failure(),
            Some("Couldn't send the message. Try again.")
        );
        assert_eq!(model.sending(), Some("hello"));
    }

    #[::core::prelude::v1::test]
    fn a_stop_that_goes_through_settles_the_box() {
        let mut model = ComposerModel::new();
        settle_stop(&mut model, Ok(()));
        assert!(!model.state().is_failed());
        assert!(!model.state().is_pending());
    }

    #[::core::prelude::v1::test]
    fn a_stop_that_fails_says_so_in_plain_language() {
        let mut model = ComposerModel::new();
        settle_stop(&mut model, Err("pty closed".to_string()));
        assert_eq!(model.failure(), Some("Couldn't stop the agent."));
    }

    #[::core::prelude::v1::test]
    fn a_failed_send_can_be_tried_again_and_a_failed_stop_cannot() {
        let mut model = ComposerModel::new();
        model.type_text("hello");
        model.begin_send().expect("the draft has words");
        settle_send(&mut model, Err("pty closed".to_string()));
        assert!(model.can_retry(), "the words are still there to send");
        assert_eq!(model.retry(), Some("hello".to_string()));

        let mut model = ComposerModel::new();
        settle_stop(&mut model, Err("pty closed".to_string()));
        assert!(
            !model.can_retry(),
            "a stop has no words to send again: no dead retry is offered"
        );
        assert_eq!(model.retry(), None);
    }

    #[::core::prelude::v1::test]
    fn a_new_agent_takes_the_draft_with_it() {
        let mut model = ComposerModel::new();
        model.type_text("for the first agent");
        model.reset();
        assert_eq!(model.draft(), "");
        assert!(!model.state().is_pending());
    }

    #[::core::prelude::v1::test]
    fn a_mention_insertion_only_touches_the_draft() {
        let mut model = ComposerModel::new();
        model.insert_mention("@file");
        assert_eq!(model.draft(), "@file", "the token lands in the draft");
        assert_eq!(model.mention(), Some("@file"));
        assert!(!model.state().is_pending(), "insertion never sends");
        assert!(
            model.can_send(),
            "the inserted words are the reader's to send"
        );
    }

    #[::core::prelude::v1::test]
    fn a_slash_command_insertion_only_touches_the_draft() {
        let mut model = ComposerModel::new();
        model.insert_slash_command("/review");
        assert_eq!(model.draft(), "/review", "the command lands in the draft");
        assert_eq!(model.slash_command(), Some("/review"));
        assert!(!model.state().is_pending(), "insertion never sends");
    }

    #[::core::prelude::v1::test]
    fn affordance_labels_are_readable_without_mutating_the_draft() {
        let mut model = ComposerModel::new();
        model.set_access_mode_label("Read-write".to_string());
        model.set_model_label("claude-sonnet-4".to_string());
        assert_eq!(model.access_mode_label(), "Read-write");
        assert_eq!(model.model_label(), "claude-sonnet-4");
        assert_eq!(model.draft(), "", "reading labels leaves the draft empty");
        assert!(!model.can_send(), "labels alone are not a message");
    }

    #[::core::prelude::v1::test]
    fn the_model_chip_short_label_strips_default_and_provider() {
        assert_eq!(super::short_model_label("Sonnet (default)"), "Sonnet");
        assert_eq!(
            super::short_model_label("Claude Opus 4.5 (Anthropic) (default)"),
            "Claude Opus 4.5"
        );
        assert_eq!(super::short_model_label("gpt-5-codex"), "gpt-5-codex");
        assert_eq!(
            super::short_model_label("Model unavailable"),
            "Model unavailable"
        );
    }

    #[::core::prelude::v1::test]
    fn only_full_access_is_permissive_and_the_label_never_decides() {
        let mut model = ComposerModel::new();
        model.set_access_mode_label("Full access".to_string());
        assert!(
            !model.access_is_permissive(),
            "a permissive-sounding label on an unselected mode tints nothing"
        );
        model.set_access_mode("supervised".to_string());
        assert!(!model.access_is_permissive());
        model.set_access_mode("auto-accept".to_string());
        assert!(
            !model.access_is_permissive(),
            "auto-accept still asks for commands"
        );
        model.set_access_mode("full-access".to_string());
        assert!(
            model.access_is_permissive(),
            "full access runs without prompts"
        );
    }

    #[::core::prelude::v1::test]
    fn a_failed_send_keeps_affordance_state_and_never_auto_sends() {
        let mut model = ComposerModel::new();
        model.insert_mention("@file");
        model.set_access_mode_label("Read-write".to_string());
        model.set_model_label("claude-sonnet-4".to_string());
        model.type_text(" please review");
        let original = model.begin_send().expect("the draft has words");
        assert_eq!(original, "@file please review");

        settle_send(&mut model, Err("pty closed".to_string()));

        assert!(model.state().is_failed());
        assert_eq!(
            model.draft(),
            "",
            "the failure does not re-dispatch the draft"
        );
        assert!(!model.can_send(), "no affordance auto-sent a new message");
        assert_eq!(model.access_mode_label(), "Read-write");
        assert_eq!(model.model_label(), "claude-sonnet-4");
        assert_eq!(model.mention(), Some("@file"));
        assert_eq!(
            model.retry(),
            Some(original),
            "retry returns the original draft, not the affordance state"
        );
    }

    crate::orion_test!(
        fn the_composer_input_is_a_keyboard_tab_stop(cx: &mut gpui_kit::TestAppContext) {
            let composer = cx.add_window_view(Composer::new).0;
            cx.update(|app| {
                assert!(
                    composer.read(app).focus_handle().tab_stop,
                    "the composer input must be reachable by Tab"
                );
            });
        }
    );

    crate::orion_test!(
        fn affordance_controls_render_at_touch_target_height(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(Composer::new);
            cx.update(|_, app| {
                root.update(app, |view, _| {
                    view.model.set_access_mode_label("Read-write".to_string());
                    view.model.set_model_label("claude-sonnet-4".to_string());
                });
            });
            cx.update(|window, cx| window.render_frame(cx));

            for id in [
                "composer-affordance-mention",
                "composer-affordance-command",
                "composer-affordance-access",
                "composer-affordance-model",
            ] {
                let height = cx.update(|window, _| {
                    f32::from(
                        window
                            .try_find(id)
                            .unwrap_or_else(|| panic!("{id} is rendered"))
                            .bounds()
                            .size
                            .height,
                    )
                });
                assert_eq!(height, TOUCH_TARGET_PX, "{id} keeps the 44px touch target");
            }

            assert!(
                cx.update(|window, _| window.try_find("composer-send-button").is_none()),
                "a whitespace draft has no enabled send control"
            );
            cx.update(|_, app| root.update(app, |view, _| view.model.type_text("hello")));
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window.try_find("composer-send-button").is_some()),
                "words enable the send control"
            );
        }
    );

    crate::orion_test!(
        fn affordance_clicks_insert_local_tokens(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(Composer::new);
            cx.update(|window, cx| window.render_frame(cx));

            cx.update(|window, cx| window.click("composer-affordance-mention-button", cx));
            cx.update(|window, cx| window.click("composer-affordance-command-button", cx));

            assert_eq!(
                cx.update(|_, app| root.read(app).model().draft().to_string()),
                "@file/review",
                "both affordances edit only the draft"
            );
            assert!(
                cx.update(|_, app| !root.read(app).model().state().is_pending()),
                "inserting a token never sends"
            );
        }
    );

    crate::orion_test!(
        fn the_delivery_button_names_what_enter_and_ctrl_enter_do(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx) = cx.add_window_view(Composer::new);
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window
                    .try_find_by_label(
                        "Delivery: Enter queues behind the turn; Ctrl+Enter steers into it"
                    )
                    .is_some()),
                "in Queue mode the accessible label explains Enter and Ctrl+Enter"
            );

            cx.update(|window, cx| window.click("composer-affordance-delivery-button", cx));
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window
                    .try_find_by_label(
                        "Delivery: Enter steers into the turn; Ctrl+Enter queues behind it"
                    )
                    .is_some()),
                "toggling to Steer flips the label and hint to match submit"
            );
            assert!(
                cx.update(|window, _| window
                    .try_find_by_label(
                        "Delivery: Enter queues behind the turn; Ctrl+Enter steers into it"
                    )
                    .is_none()),
                "the old Queue hint is gone after the toggle"
            );
            assert_eq!(
                cx.update(|_, app| root.read(app).model().delivery()),
                Delivery::Steer,
                "the click toggled the delivery mode the hint describes"
            );
        }
    );

    crate::orion_test!(
        fn there_is_no_mic_affordance(cx: &mut gpui_kit::TestAppContext) {
            let (_root, cx) = cx.add_window_view(Composer::new);
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window.try_find("composer-affordance-mic").is_none()),
                "the dead mic affordance is not rendered"
            );
            assert!(
                cx.update(|window, _| window.try_find("composer-affordance-mic-button").is_none()),
                "no mic button is rendered"
            );
        }
    );

    crate::orion_test!(
        fn a_blocked_prompt_keeps_affordances_inert(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(Composer::new);
            cx.update(|_, app| root.update(app, |view, _| view.set_blocked(true)));
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.update(|window, _| window.try_find("composer-note-blocked").is_some()),
                "the blocked state stays explicit"
            );
            for id in [
                "composer-affordance-mention-button",
                "composer-affordance-command-button",
            ] {
                cx.update(|window, cx| window.click(id, cx));
            }
            cx.update(|window, cx| window.render_frame(cx));

            assert_eq!(
                cx.update(|_, app| root.read(app).model().draft().to_string()),
                "",
                "a blocked composer does not dispatch an inserted token"
            );
            assert!(
                cx.update(|window, _| window.try_find("composer-note-blocked").is_some()),
                "the blocked note survives the clicks"
            );
        }
    );

    crate::orion_test!(
        fn the_model_picker_shows_the_selected_option_label(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(Composer::new);
            cx.update(|_, app| {
                root.update(app, |view, _| {
                    view.model.set_model_options(vec![
                        ModelOption {
                            id: "sonnet".to_string(),
                            label: "Sonnet".to_string(),
                            default: true,
                        },
                        ModelOption {
                            id: "opus".to_string(),
                            label: "Opus".to_string(),
                            default: false,
                        },
                    ]);
                    view.model.set_model_label("sonnet".to_string());
                });
            });
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.update(|window, _| window.try_find_by_label("Model: Sonnet").is_some()),
                "the picker shows the model's label, not its wire id"
            );
        }
    );

    crate::orion_test!(
        fn the_model_picker_is_disabled_without_known_models(cx: &mut gpui_kit::TestAppContext) {
            let (_root, cx) = cx.add_window_view(Composer::new);
            cx.update(|window, cx| window.render_frame(cx));

            let disabled = cx.update(|window, _| {
                window
                    .try_find("composer-affordance-model-button")
                    .unwrap_or_else(|| panic!("the model affordance is rendered"))
                    .disabled()
            });
            assert_eq!(
                disabled,
                Some(true),
                "a provider with no known models offers nothing to pick"
            );
        }
    );

    crate::orion_test!(
        fn the_access_picker_names_the_mode_and_where_it_lands(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(Composer::new);
            cx.update(|_, app| {
                root.update(app, |view, _| {
                    view.model.set_access_options(vec![
                        AccessOption {
                            id: "supervised".to_string(),
                            label: "Supervised".to_string(),
                            detail: "Asks before commands and file edits.".to_string(),
                        },
                        AccessOption {
                            id: "full-access".to_string(),
                            label: "Full access".to_string(),
                            detail: "Runs commands and edits without approval prompts.".to_string(),
                        },
                    ]);
                    view.model.set_access_mode("full-access".to_string());
                    view.model.set_access_applies("next_launch".to_string());
                });
            });
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.update(|window, _| window
                    .try_find_by_label("Permissions: Full access (on restart)")
                    .is_some()),
                "a live pane says the choice lands on the next launch"
            );
        }
    );

    crate::orion_test!(
        fn a_refused_picker_choice_says_so_and_a_success_clears_it(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx) = cx.add_window_view(Composer::new);
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window.try_find("composer-picker-error").is_none()),
                "no refusal line at rest"
            );

            cx.update(|_, app| {
                root.update(app, |view, _| {
                    view.set_picker_error(Some(
                        "Couldn’t switch the model. Try again.".to_string(),
                    ));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window
                    .try_find_by_label("Couldn’t switch the model. Try again.")
                    .is_some()),
                "a refused choice names the failure and the recovery"
            );

            cx.update(|_, app| {
                root.update(app, |view, _| view.set_picker_error(None));
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window.try_find("composer-picker-error").is_none()),
                "an accepted choice clears the line"
            );
        }
    );

    crate::orion_test!(
        fn the_access_picker_is_disabled_without_a_verified_flag(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (_root, cx) = cx.add_window_view(Composer::new);
            cx.update(|window, cx| window.render_frame(cx));

            let disabled = cx.update(|window, _| {
                window
                    .try_find("composer-affordance-access-button")
                    .unwrap_or_else(|| panic!("the access affordance is rendered"))
                    .disabled()
            });
            assert_eq!(
                disabled,
                Some(true),
                "a provider with no verified permission flag offers nothing to pick"
            );
        }
    );

    fn chip(path: &str) -> Attachment {
        Attachment {
            kind: orion_core::engine::composer::AttachmentKind::File,
            path: Some(path.to_string()),
            id: None,
            label: String::new(),
        }
    }

    #[::core::prelude::v1::test]
    fn a_chip_alone_is_a_sendable_message() {
        let mut model = ComposerModel::new();
        assert!(!model.can_send(), "an empty composer sends nothing");
        model.add_attachment(chip("README.md"));
        assert!(
            model.can_send(),
            "a chip is a message: the prompt may carry it alone"
        );
    }

    #[::core::prelude::v1::test]
    fn one_path_is_attached_only_once() {
        let mut model = ComposerModel::new();
        model.add_attachment(chip("src/main.rs"));
        model.add_attachment(chip("src/main.rs"));
        assert_eq!(
            model.attachments().len(),
            1,
            "the same path is one chip, not two"
        );
    }

    #[::core::prelude::v1::test]
    fn chips_can_be_removed_and_cleared() {
        let mut model = ComposerModel::new();
        model.add_attachment(chip("a.rs"));
        model.add_attachment(chip("b.rs"));
        model.remove_attachment(0);
        assert_eq!(model.attachments().len(), 1);
        assert_eq!(
            model.attachments()[0].path.as_deref(),
            Some("b.rs"),
            "removing a chip keeps the others in order"
        );
        model.clear_attachments();
        assert!(model.attachments().is_empty());
        assert!(
            !model.can_send(),
            "with no text and no chips there is nothing to send"
        );
    }

    #[::core::prelude::v1::test]
    fn delivery_starts_queued_and_toggles() {
        let mut model = ComposerModel::new();
        assert_eq!(model.delivery(), Delivery::Queue);
        model.toggle_delivery();
        assert_eq!(model.delivery(), Delivery::Steer);
        model.toggle_delivery();
        assert_eq!(model.delivery(), Delivery::Queue);
    }

    #[::core::prelude::v1::test]
    fn a_send_request_carries_the_text_chips_and_delivery() {
        let mut model = ComposerModel::new();
        model.type_text("please review");
        model.add_attachment(chip("Cargo.toml"));
        model.toggle_delivery();

        let (text, attachments, delivery) = model
            .begin_send_request()
            .expect("text and a chip are sendable");
        assert_eq!(text, "please review");
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].path.as_deref(), Some("Cargo.toml"));
        assert_eq!(delivery, Delivery::Steer);
        assert_eq!(model.state(), &SendState::Pending);
        assert!(
            model.attachments().is_empty(),
            "the chips left with the send, not duplicated on the next one"
        );
    }

    #[::core::prelude::v1::test]
    fn reset_clears_chips_and_restores_queue_delivery() {
        let mut model = ComposerModel::new();
        model.add_attachment(chip("a.rs"));
        model.toggle_delivery();
        model.reset();
        assert!(model.attachments().is_empty());
        assert_eq!(model.delivery(), Delivery::Queue);
    }

    struct ImageFixture {
        dir: std::path::PathBuf,
    }

    impl ImageFixture {
        fn new() -> Self {
            let uniq = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "orion-ui-composer-image-{}-{uniq}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("dir");
            Self { dir }
        }
    }

    impl Drop for ImageFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[::core::prelude::v1::test]
    fn attach_clipboard_image_creates_file_chip_with_path_and_label() {
        let fixture = ImageFixture::new();
        let mut model = ComposerModel::new();
        let path = model
            .attach_clipboard_image(&fixture.dir, "png", b"fake-png", 0x42)
            .expect("attach");
        assert!(path.exists(), "saved image should exist on disk");
        assert_eq!(model.attachments().len(), 1);
        let attachment = &model.attachments()[0];
        assert_eq!(
            attachment.kind,
            orion_core::engine::composer::AttachmentKind::File
        );
        assert_eq!(
            attachment.path.as_deref(),
            Some(path.to_string_lossy().as_ref())
        );
        assert_eq!(attachment.label, "Pasted image");
        assert!(attachment.id.is_none());
    }

    #[::core::prelude::v1::test]
    fn attach_clipboard_image_different_images_create_two_chips() {
        let fixture = ImageFixture::new();
        let mut model = ComposerModel::new();
        let first = model
            .attach_clipboard_image(&fixture.dir, "png", b"one", 1)
            .expect("first");
        let second = model
            .attach_clipboard_image(&fixture.dir, "png", b"two", 2)
            .expect("second");
        assert_ne!(first, second);
        assert_eq!(model.attachments().len(), 2);
        assert_eq!(model.attachments()[0].label, "Pasted image");
        assert_eq!(model.attachments()[1].label, "Pasted image");
    }

    #[::core::prelude::v1::test]
    fn attach_clipboard_image_chip_survives_into_send_request() {
        let fixture = ImageFixture::new();
        let mut model = ComposerModel::new();
        let path = model
            .attach_clipboard_image(&fixture.dir, "png", b"pixels", 9)
            .expect("attach");
        let (text, attachments, delivery) = model
            .begin_send_request()
            .expect("image chip makes the message sendable");
        assert_eq!(text, "");
        assert_eq!(delivery, Delivery::Queue);
        assert_eq!(attachments.len(), 1);
        assert_eq!(
            attachments[0].path.as_deref(),
            Some(path.to_string_lossy().as_ref())
        );
        assert_eq!(attachments[0].label, "Pasted image");
        assert!(
            model.attachments().is_empty(),
            "chip is taken by the send request"
        );
    }

    /// A minimal valid 1x1 RGBA PNG, so the snapshot tests can assert the
    /// exact PNG bytes land on disk.
    const SNAPSHOT_PNG: [u8; 70] = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240,
        31, 0, 5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    #[::core::prelude::v1::test]
    fn attach_snapshot_image_saves_png_bytes_and_labels_the_chip_snapshot() {
        let fixture = ImageFixture::new();
        let mut model = ComposerModel::new();
        let path = model
            .attach_snapshot_image(&fixture.dir, &SNAPSHOT_PNG)
            .expect("attach");
        assert_eq!(std::fs::read(&path).expect("read"), SNAPSHOT_PNG);
        assert_eq!(model.attachments().len(), 1);
        let attachment = &model.attachments()[0];
        assert_eq!(
            attachment.kind,
            orion_core::engine::composer::AttachmentKind::File
        );
        assert_eq!(
            attachment.path.as_deref(),
            Some(path.to_string_lossy().as_ref())
        );
        assert_eq!(attachment.label, "Snapshot");
        // The chip survives the send request.
        let (text, attachments, delivery) = model
            .begin_send_request()
            .expect("snapshot chip makes the message sendable");
        assert_eq!(text, "");
        assert_eq!(delivery, Delivery::Queue);
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].label, "Snapshot");
        assert_eq!(
            attachments[0].path.as_deref(),
            Some(path.to_string_lossy().as_ref())
        );
    }

    #[::core::prelude::v1::test]
    fn attach_snapshot_image_second_identical_capture_dedupes() {
        let fixture = ImageFixture::new();
        let mut model = ComposerModel::new();
        let first = model
            .attach_snapshot_image(&fixture.dir, &SNAPSHOT_PNG)
            .expect("first");
        let second = model
            .attach_snapshot_image(&fixture.dir, &SNAPSHOT_PNG)
            .expect("second");
        assert_eq!(first, second, "the same bytes reuse the same file");
        assert_eq!(
            model.attachments().len(),
            1,
            "a second identical capture adds no second chip"
        );
    }

    #[::core::prelude::v1::test]
    fn a_transcript_appends_with_exactly_one_separating_space() {
        let mut model = ComposerModel::new();
        model.append_transcript("  hello  ");
        assert_eq!(
            model.draft(),
            "hello",
            "an empty draft gets the words with no leading space"
        );

        model.append_transcript("world");
        assert_eq!(
            model.draft(),
            "hello world",
            "one space separates the words"
        );

        model.type_text(" ");
        model.append_transcript("again");
        assert_eq!(
            model.draft(),
            "hello world again",
            "a draft that already ends in whitespace is not given a second space"
        );

        model.append_transcript("   ");
        assert_eq!(
            model.draft(),
            "hello world again",
            "an empty transcript changes nothing"
        );
    }

    #[::core::prelude::v1::test]
    fn dictate_waits_for_voice_to_be_enabled_with_a_model() {
        let no_voice = dictate_affordance(true, false, false, "model.bin", DictateState::Idle);
        assert!(!no_voice.enabled);
        assert_eq!(no_voice.label, "Dictate");
        assert!(
            no_voice.hint.contains("Settings"),
            "the disabled affordance says where to turn voice on"
        );

        let no_model = dictate_affordance(true, false, true, "  ", DictateState::Idle);
        assert!(
            !no_model.enabled,
            "an empty model path offers nothing to load"
        );

        let ready = dictate_affordance(true, false, true, "model.bin", DictateState::Idle);
        assert!(ready.enabled);
        assert_eq!(ready.label, "Dictate");
    }

    #[::core::prelude::v1::test]
    fn dictate_stops_a_recording_and_is_disabled_while_transcribing() {
        let recording = dictate_affordance(true, true, true, "model.bin", DictateState::Recording);
        assert!(
            recording.enabled,
            "a recording holds the mic and must be stoppable"
        );
        assert_eq!(recording.label, "Stop");

        let transcribing =
            dictate_affordance(true, false, true, "model.bin", DictateState::Transcribing);
        assert!(!transcribing.enabled);
        assert_eq!(transcribing.label, "Transcribing…");
    }

    #[::core::prelude::v1::test]
    fn dictate_is_disabled_off_windows() {
        let off = dictate_affordance(false, false, true, "model.bin", DictateState::Idle);
        assert!(!off.enabled, "the voice seam is Windows-only");
        assert!(off.hint.contains("Windows"));
    }

    #[::core::prelude::v1::test]
    fn dictate_is_disabled_while_a_prompt_card_waits() {
        let blocked = dictate_affordance(true, true, true, "model.bin", DictateState::Idle);
        assert!(!blocked.enabled);
        assert_eq!(blocked.hint, "Answer the question above first");
    }

    /// Mic affordance enabled predicate tests.
    #[::core::prelude::v1::test]
    fn dictate_affordance_enabled_when_all_satisfied() {
        assert!(is_dictate_affordance_enabled(
            true,               // platform_supported
            false,              // blocked
            true,               // voice_enabled
            "model.bin",        // model_path
            DictateState::Idle, // state
        ));
    }

    #[::core::prelude::v1::test]
    fn dictate_affordance_disabled_when_voice_off() {
        assert!(!is_dictate_affordance_enabled(
            true,
            false,
            false, // voice off
            "model.bin",
            DictateState::Idle,
        ));
    }

    #[::core::prelude::v1::test]
    fn dictate_affordance_disabled_when_model_path_empty() {
        assert!(!is_dictate_affordance_enabled(
            true,
            false,
            true,
            "", // empty model path
            DictateState::Idle,
        ));
    }

    #[::core::prelude::v1::test]
    fn dictate_affordance_disabled_when_blocked() {
        assert!(!is_dictate_affordance_enabled(
            true,
            true, // blocked
            true,
            "model.bin",
            DictateState::Idle,
        ));
    }

    #[::core::prelude::v1::test]
    fn dictate_affordance_disabled_when_not_platform_supported() {
        assert!(!is_dictate_affordance_enabled(
            false, // not windows
            false,
            true,
            "model.bin",
            DictateState::Idle,
        ));
    }

    #[::core::prelude::v1::test]
    fn dictate_affordance_disabled_while_recording() {
        assert!(!is_dictate_affordance_enabled(
            true,
            false,
            true,
            "model.bin",
            DictateState::Recording,
        ));
    }

    #[::core::prelude::v1::test]
    fn dictate_affordance_disabled_while_transcribing() {
        assert!(!is_dictate_affordance_enabled(
            true,
            false,
            true,
            "model.bin",
            DictateState::Transcribing,
        ));
    }

    /// Voice error has NO retry: failed_stop sets retry=None, unlike failed
    /// which preserves the sending words for retry.
    #[::core::prelude::v1::test]
    fn voice_error_has_no_retry_failed_stop_sets_retry_none() {
        let mut model = ComposerModel::new();
        model.type_text("hello");
        model.begin_send();
        model.failed_stop("Couldn't stop the agent.".to_string());
        assert!(model.state().is_failed());
        assert_eq!(model.failure(), Some("Couldn't stop the agent."));
        // failed_stop must not offer a retry — retry is None.
        assert_eq!(model.retry(), None, "failed_stop sets retry=None");
    }

    #[::core::prelude::v1::test]
    fn voice_error_has_no_retry_failed_preserves_retry() {
        let mut model = ComposerModel::new();
        model.type_text("hello");
        model.begin_send();
        model.failed("Couldn't send the message. Try again.".to_string());
        assert!(model.state().is_failed());
        assert_eq!(
            model.failure(),
            Some("Couldn't send the message. Try again.")
        );
        // failed preserves the sending words for retry.
        assert_eq!(
            model.retry(),
            Some("hello".to_string()),
            "failed preserves sending words for retry"
        );
    }

    /// Reset stops recording: draft is cleared, state returns to Idle,
    /// and no transcript is appended.
    #[::core::prelude::v1::test]
    fn reset_stops_recording() {
        let mut model = ComposerModel::new();
        model.type_text("hello world");
        model.reset();
        assert_eq!(model.draft(), "", "draft cleared after reset");
        assert_eq!(model.state(), &SendState::Idle, "state is Idle after reset");
    }

    /// Settings voice preference defaults test.
    #[::core::prelude::v1::test]
    fn settings_voice_pref_defaults() {
        // The Preferences::default() sets voice_enabled=false and voice_model_path=""
        // as documented in settings.rs. This test verifies those defaults are correct.
        let prefs = crate::settings::Preferences::default();
        assert!(!prefs.voice_enabled, "voice_enabled defaults to false");
        assert_eq!(
            prefs.voice_model_path, "",
            "voice_model_path defaults to empty string"
        );
    }
}
