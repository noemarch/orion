//! Chat lens view: the runtime's Transcript as a conversation.
//!
//! `ChatView` polls `Runtime::http("GET", "/api/pane/conversation?pane_id=…")`
//! on a 5s timer (the wire seam — `engine.rs` untouched) and rerenders when the
//! body changes. What the transcript means for the surface — which phase the
//! column is in, which thinking rows are open, whether new turns still follow
//! the bottom — lives in [`crate::chat_model`], so the rules are testable
//! without a window and this file only draws.
//!
//! Rendering is a plain scrollable column with a recent-N cap (last 200
//! turns): GPUI virtualization is deliberately not used; the cap mirrors the
//! terminal scrollback bound and keeps oversized tool outputs truncated with a
//! "View full in Terminal" control (see [`crate::tool_card::clipped_output`]).
//! A [`PromptCard`] sits at the top whenever `pane.prompt()` is `Some`.
//!
//! The chat asks the shell for two things through [`ChatEvent`]: the Terminal
//! Lens, which has the whole output, and a file, which the Changes Lens
//! opens.
//!
//! The terminal grid never becomes a turn: the chat reads the agent's own
//! transcript, and an agent that keeps none shows the empty state, not its
//! screen.

mod markdown;
mod parsers;
mod parts;
mod queue;
mod render;
#[cfg(test)]
mod tests;
mod tools;
mod turns;
mod view;

/// The bound on the output a tool card shows, and the marker that says where
/// the rest is.
pub use crate::tool_card::MAX_TOOL_CHARS;
pub use parsers::worked_line;

use self::markdown::MarkdownCache;
use crate::chat_entities::QueueResponse;
use crate::chat_model::ChatModel;
use crate::composer::Composer;
use crate::pane_seam::PaneSeam;
use crate::prompt_card::PromptCard;
use chrono::{DateTime, Utc};
use gpui_kit::{Entity, ScrollHandle, Subscription};
use orion_core::runtime::Runtime;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Recent-turn cap: chat renders the newest `MAX_RECENT_TURNS` turns only.
pub const MAX_RECENT_TURNS: usize = 200;
/// How long a menu the reader just answered stays answered. The agent's
/// screen may still show the menu for a moment, and the card must not come
/// back and block the composer. After the grace, the same menu is a new
/// question.
pub const ANSWERED_PROMPT_GRACE: Duration = Duration::from_secs(3);

/// Tight gap between the runs of one row (caret, verb, object, status).
const ROW_GAP: f32 = 6.0;

/// What the chat asks the shell for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatEvent {
    /// The reader wants the whole output: the Terminal Lens has it.
    ShowTerminal,
    /// The reader clicked a file path.
    OpenFile(String),
    /// The reader clicked a terminal this agent started: the Terminal Lens
    /// is where that terminal lives.
    FocusTerminal { id: String },
}

impl gpui_kit::EventEmitter<ChatEvent> for ChatView {}

/// Whether the menu the reader answered is the menu on screen.
///
/// The agent's screen may still show the menu it was given for a moment, and
/// it is done with: the card must not come back and block the composer. After
/// the grace, the same menu is a new question.
pub fn answered_menu_still_shows(
    answered: Option<&(String, Instant)>,
    prompt_id: &str,
    now: Instant,
) -> bool {
    answered
        .is_some_and(|(id, at)| id == prompt_id && now.duration_since(*at) < ANSWERED_PROMPT_GRACE)
}

/// What must take the focus on the next draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusWanted {
    /// Nothing is waiting for the focus.
    None,
    /// The composer: the reader's message box.
    Composer,
    /// The prompt card: the agent is waiting for an answer.
    Prompt,
}

pub struct ChatView {
    engine: Option<Arc<dyn Runtime>>,
    /// The agent this lens talks to.
    seam: Option<Arc<dyn PaneSeam>>,
    pane_id: String,
    /// The agent's name for the role label. The pane handle does not name its
    /// agent; the runtime's session snapshot does.
    agent_name: Option<String>,
    /// When this pane's process started, RFC 3339. The pane's own snapshot
    /// field, not a per-turn guess: the work-duration line measures from it.
    started_at: Option<String>,
    /// The clock the work-duration line reads. The app leaves it unset, so the
    /// real clock is what runs; a test pins it so a duration is exact.
    now: Option<DateTime<Utc>>,
    /// What the transcript column shows: phase, turns, thinking rows, follow.
    model: ChatModel,
    last_body: Option<String>,
    /// The reader's message box: the only way to drive the conversation.
    composer: Entity<Composer>,
    /// The agent's menu, while it waits for an answer.
    prompt_card: Option<Entity<PromptCard>>,
    /// The subscriptions that keep the card's answers in step with this view.
    prompt_subscriptions: Vec<Subscription>,
    /// The subscription that carries the composer's model choice back here.
    /// Held so the picker's clicks keep reaching this view.
    _model_subscription: Subscription,
    /// The menu the reader answered, and when: the agent's screen may still
    /// show it for a moment, and the card must not come back.
    answered_prompt: Option<(String, Instant)>,
    /// The runtime's last reported terminals (`{"terminals": [...]}`), from
    /// which the cards under the conversation are filtered.
    terminals: Option<Value>,
    /// The body that was last read, so an unchanged list is not drawn again.
    last_terminals: Option<String>,
    /// The follow-up queue behind the running turn, and whether it is holding.
    queue: Option<QueueResponse>,
    /// The queue body that was last applied.
    last_queue: Option<String>,
    /// The encoded picker bodies last applied, so an unchanged poll cycle
    /// does not re-set (and re-notify) the composer's pickers.
    last_commands: Option<String>,
    last_mentions: Option<String>,
    last_model_body: Option<String>,
    last_access_body: Option<String>,
    /// What takes the focus on the next draw.
    focus_wanted: FocusWanted,
    /// Whether this lens is the one on screen. A hidden transcript is not
    /// re-read: the route reads the agent's whole transcript from disk, and a
    /// poll for a lens nobody is looking at is not worth the round-trip.
    visible: bool,
    /// A transcript-mode column reads turns and tool cards but offers no way
    /// to drive the agent: no composer, no stop control. The center chat leaves
    /// this false and keeps its full composer behavior.
    read_only: bool,
    /// How many fetches this view has started. The poll is what costs a socket
    /// round-trip, so the count is worth having.
    reads: u64,
    scroll_handle: ScrollHandle,
    focus_handle: gpui_kit::FocusHandle,
    /// Element ids are handed out during render; a `Cell` lets the borrowed
    /// turn iteration below stay immutable while ids advance.
    row_seq: Cell<usize>,
    /// Parsed prose, reused across frames until the source text changes.
    markdown_cache: RefCell<MarkdownCache>,
    /// Only the newest fetch may apply its answer; older in-flight reads are
    /// dropped so a slow socket cannot overwrite a fresher transcript.
    refresh_generation: u64,
    /// The same guard for the provider's model list, which is fetched
    /// alongside the transcript.
    model_refresh_generation: u64,
    /// The same guard again for the permission mode, which shares the poll.
    access_refresh_generation: u64,
}

/// An agent that is not there: the composer says so instead of pretending.
struct NoAgent;

impl PaneSeam for NoAgent {
    fn submit(&self, _message: &str) -> Result<(), String> {
        Err(crate::pane_seam::AGENT_GONE.to_string())
    }

    fn stop(&self) -> Result<(), String> {
        Err(crate::pane_seam::AGENT_GONE.to_string())
    }

    fn answer(&self, _prompt_id: &str, _option_index: usize) -> Result<(), String> {
        Err("prompt_changed".to_string())
    }

    fn answer_typed(&self, _prompt_id: &str, _text: &str) -> Result<(), String> {
        Err("prompt_changed".to_string())
    }

    fn prompt(&self) -> Option<orion_core::prompt::DetectedPrompt> {
        None
    }

    fn is_working(&self) -> bool {
        false
    }

    fn status(&self) -> orion_core::protocol::AgentStatus {
        orion_core::protocol::AgentStatus::Unknown
    }

    fn agent_label(&self) -> String {
        "Agent".to_string()
    }
}
