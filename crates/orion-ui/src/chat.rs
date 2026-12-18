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

use crate::chat_entities::{
    delegated_terminals, recent_turns, ChatPart, ChatPrompt, ChatRole, ChatTurn,
    ConversationResponse, QueueResponse,
};
use crate::chat_model::{at_bottom, format_timestamp, ChatModel};
use crate::composer::{
    AccessOption, CommandOption, Composer, ComposerEvent, MentionOption, ModelOption,
};
use crate::markdown::{
    block_style, list_item_parts, opens_in_browser, parse_markdown, spans, BlockKind, MarkdownLine,
    TextSpan,
};
use crate::pane_seam::PaneSeam;
use crate::prompt_card::{answer_hint, PromptCard, PromptCardEvent};
use crate::session_status;
use crate::terminal_tree::status_token;
use crate::theme::{Theme, CHAT_INLINE_CODE_RATIO, CHAT_LINE_HEIGHT};
use crate::tool_card::{
    clipped_output, lines_with_paths, part_card, tool_object, tool_verb, DiffLine, PartCard,
    ToolCard, ToolStatus, MAX_FILE_LINKS,
};
use chrono::{DateTime, Utc};
use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle};
use gpui_kit::component::link::Link;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable;
use gpui_kit::*;
use gpui_kit::{
    div, px, App, Context, Entity, FocusHandle, FontStyle, FontWeight, IntoElement, Render,
    ScrollEvent, ScrollHandle, StyledText, Subscription, TextStyle, Window,
};
use orion_core::engine::composer::Attachment;
use orion_core::protocol::AgentStatus;
use orion_core::runtime::Runtime;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Recent-turn cap: chat renders the newest `MAX_RECENT_TURNS` turns only.
pub const MAX_RECENT_TURNS: usize = 200;
/// How long a menu the reader just answered stays answered. The agent's
/// screen may still show the menu for a moment, and the card must not come
/// back and block the composer. After the grace, the same menu is a new
/// question.
pub const ANSWERED_PROMPT_GRACE: Duration = Duration::from_secs(3);

/// Spacing tokens from DESIGN.md §4 (4px base). GPUI has no CSS custom
/// properties, so the chat lens names them once here instead of repeating raw
/// px literals across its rows and panels.
const SPACE_1: f32 = 4.0;
const SPACE_2: f32 = 8.0;
const SPACE_3: f32 = 12.0;
/// `--touch-target` (DESIGN.md §4): the minimum hit height for a finger.
const TOUCH_TARGET: f32 = 44.0;
/// Tight gap between the runs of one row (caret, verb, object, status).
const ROW_GAP: f32 = 6.0;

/// How many distinct prose blocks keep their parsed form in memory. A long
/// session streams thousands of parts; the cap keeps the cache bounded.
const MARKDOWN_CACHE_CAP: usize = 256;

/// Parsed markdown, shared so a render can drop the cache borrow at once.
type ParsedBlocks = Arc<Vec<MarkdownLine>>;

/// Content-keyed parse cache with a bounded LRU. The key is a hash of the
/// source; the source is kept alongside so a hash collision cannot show the
/// wrong prose.
#[derive(Default)]
struct MarkdownCache {
    entries: HashMap<u64, (String, ParsedBlocks)>,
    lru: VecDeque<u64>,
}

impl MarkdownCache {
    fn get_or_parse(&mut self, text: &str) -> ParsedBlocks {
        let key = text_hash(text);
        let hit = match self.entries.get_mut(&key) {
            Some(entry) if entry.0 == text => Some(Arc::clone(&entry.1)),
            _ => None,
        };
        if let Some(blocks) = hit {
            self.touch(key);
            return blocks;
        }
        let blocks = Arc::new(parse_markdown(text));
        if self
            .entries
            .insert(key, (text.to_string(), Arc::clone(&blocks)))
            .is_none()
        {
            self.lru.push_back(key);
        }
        while self.lru.len() > MARKDOWN_CACHE_CAP {
            if let Some(old) = self.lru.pop_front() {
                self.entries.remove(&old);
            }
        }
        blocks
    }

    fn touch(&mut self, key: u64) {
        if let Some(position) = self.lru.iter().position(|&k| k == key) {
            if let Some(key) = self.lru.remove(position) {
                self.lru.push_back(key);
            }
        }
    }
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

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

/// The message a failed read shows: one sentence, and the Retry beside it
/// does the rest (DESIGN.md §1). Never a status code, never a raw body.
fn conversation_error_message(status: u16) -> String {
    if status == 404 {
        // The pane is gone: no retry will bring its transcript back.
        return "This pane is no longer open.".to_string();
    }
    "Couldn't load the conversation.".to_string()
}

/// The message a transcript the shell cannot read shows.
fn parse_error_message(_error: &str) -> String {
    "Couldn't read the conversation.".to_string()
}

/// The transcript's source in plain language: the wire names are internals.
fn source_label(source: &str) -> &'static str {
    match source {
        // The agent keeps no transcript: the chat reads its live output.
        "scrollback" => "Live output",
        _ => "Transcript",
    }
}

/// The one line the agent's turn shows for the time it worked: how long the
/// pane has been running, read from the pane's own `started_at` snapshot
/// field. A pane that never reported a readable start time says so in plain
/// language instead of guessing one.
pub fn worked_line(started_at: Option<&str>, now: DateTime<Utc>) -> String {
    match session_status::elapsed_label(started_at, now) {
        Some(elapsed) => format!("Worked for {elapsed}"),
        None => "Work time unavailable".to_string(),
    }
}

/// The three answers one poll gathers, carried back to the frame thread.
struct RefreshFetch {
    agent_name: Option<String>,
    started_at: Option<String>,
    terminals: Option<Value>,
    status: u16,
    body: Value,
    model_status: u16,
    model_body: Value,
    access_status: u16,
    access_body: Value,
    queue_status: u16,
    queue_body: Value,
    commands_body: Value,
    mentions_body: Value,
}

/// The pane's own snapshot fields the chat draws from: the agent's name for
/// the role label, and when the pane started, for the work-duration line.
fn fetch_pane_facts(engine: &Arc<dyn Runtime>, pane_id: &str) -> (Option<String>, Option<String>) {
    let (status, body) = engine.http("GET", "/api/session", &Value::Null);
    if status != 200 {
        return (None, None);
    }
    let pane = body
        .get("snapshot")
        .and_then(|snapshot| snapshot.get("panes"))
        .and_then(Value::as_array)
        .and_then(|panes| {
            panes
                .iter()
                .find(|pane| pane.get("pane_id").and_then(Value::as_str) == Some(pane_id))
                .cloned()
        });
    let pane = match pane {
        Some(pane) => pane,
        None => return (None, None),
    };
    let name = pane
        .get("display_agent")
        .and_then(Value::as_str)
        .map(str::to_string);
    let started_at = pane
        .get("started_at")
        .and_then(Value::as_str)
        .map(str::to_string);
    (name, started_at)
}

/// The provider's models, the pane's current choice, and how a choice reaches
/// the pane, from one `GET /api/pane/model` answer. A provider with no known
/// models answers with an empty list and `switch: "none"`.
fn parse_model_answer(body: &Value) -> (Vec<ModelOption>, Option<String>, String) {
    let options = body
        .get("models")
        .and_then(Value::as_array)
        .map(|models| {
            models
                .iter()
                .filter_map(|model| {
                    let id = model.get("id").and_then(Value::as_str)?;
                    let label = model.get("label").and_then(Value::as_str).unwrap_or(id);
                    Some(ModelOption {
                        id: id.to_string(),
                        label: label.to_string(),
                        default: model
                            .get("default")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let current = body
        .get("current")
        .and_then(Value::as_str)
        .map(str::to_string);
    let switch = body
        .get("switch")
        .and_then(Value::as_str)
        .unwrap_or("none")
        .to_string();
    (options, current, switch)
}

/// The modes the pane's provider can enforce, the mode it runs under, and when
/// a change applies, from one `GET /api/pane/access` answer. A provider with no
/// verified flag answers with one mode and `applies: "now"`.
fn parse_access_answer(body: &Value) -> (Vec<AccessOption>, String, String, String) {
    let options = body
        .get("modes")
        .and_then(Value::as_array)
        .map(|modes| {
            modes
                .iter()
                .filter_map(|mode| {
                    let id = mode.get("id").and_then(Value::as_str)?;
                    let label = mode.get("label").and_then(Value::as_str).unwrap_or(id);
                    Some(AccessOption {
                        id: id.to_string(),
                        label: label.to_string(),
                        detail: mode
                            .get("detail")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mode = body
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let label = body
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let applies = body
        .get("applies")
        .and_then(Value::as_str)
        .unwrap_or("now")
        .to_string();
    (options, mode, label, applies)
}

/// The `@` sources from one `GET /api/workspace/mentions` answer.
fn parse_mentions(body: &Value) -> Vec<MentionOption> {
    body.get("mentions")
        .and_then(Value::as_array)
        .map(|mentions| {
            mentions
                .iter()
                .filter_map(|mention| {
                    let kind = mention.get("kind").and_then(Value::as_str)?;
                    let label = mention.get("label").and_then(Value::as_str)?;
                    Some(MentionOption {
                        kind: kind.to_string(),
                        label: label.to_string(),
                        path: mention
                            .get("path")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        id: mention
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        detail: mention
                            .get("detail")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

/// The provider's slash commands from one `GET /api/pane/commands` answer.
fn parse_commands(body: &Value) -> Vec<CommandOption> {
    body.get("commands")
        .and_then(Value::as_array)
        .map(|commands| {
            commands
                .iter()
                .filter_map(|command| {
                    let name = command.get("name").and_then(Value::as_str)?;
                    Some(CommandOption {
                        name: name.to_string(),
                        description: command
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        action: command
                            .get("action")
                            .and_then(Value::as_str)
                            .unwrap_or("insert")
                            .to_string(),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

impl ChatView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroll_handle = ScrollHandle::new();
        let composer = cx.new(|cx| Composer::new(window, cx));
        let _model_subscription = cx.subscribe(&composer, |this, _, event, cx| match event {
            ComposerEvent::ModelSelected(model) => this.select_model(model.clone(), cx),
            ComposerEvent::AccessSelected(mode) => this.select_access_mode(mode.clone(), cx),
        });
        let view = Self {
            engine: None,
            seam: None,
            pane_id: "pane-1".to_string(),
            agent_name: None,
            started_at: None,
            now: None,
            model: ChatModel::new(),
            last_body: None,
            composer,
            prompt_card: None,
            prompt_subscriptions: Vec::new(),
            _model_subscription,
            answered_prompt: None,
            terminals: None,
            last_terminals: None,
            queue: None,
            last_queue: None,
            last_commands: None,
            last_mentions: None,
            last_model_body: None,
            last_access_body: None,
            focus_wanted: FocusWanted::None,
            visible: true,
            read_only: false,
            reads: 0,
            scroll_handle,
            focus_handle: cx.focus_handle(),
            row_seq: Cell::new(0),
            markdown_cache: RefCell::new(MarkdownCache::default()),
            refresh_generation: 0,
            model_refresh_generation: 0,
            access_refresh_generation: 0,
        };
        view.start_poll(cx);
        view
    }

    fn next_row_id(&self) -> usize {
        let id = self.row_seq.get();
        self.row_seq.set(id + 1);
        id
    }

    /// Wire the runtime + the agent once they exist (called from `app.rs` after spawn).
    ///
    /// The runtime is what reads the transcript; the seam is what talks to the
    /// agent. A pane without a runtime has no transcript to show.
    pub fn attach(
        &mut self,
        engine: Option<Arc<dyn Runtime>>,
        seam: Arc<dyn PaneSeam>,
        pane_id: String,
        cx: &mut Context<Self>,
    ) {
        self.engine = engine;
        self.seam = Some(seam);
        self.pane_id = pane_id;
        // The new pane is a new agent: its name belongs to the new transcript.
        self.agent_name = None;
        // The new pane's own start time belongs to the new transcript.
        self.started_at = None;
        // A new pane is a new transcript: neither the old answer nor the old
        // thinking rows may linger.
        self.last_body = None;
        self.model.reset();
        self.prompt_card = None;
        self.prompt_subscriptions.clear();
        self.answered_prompt = None;
        let working = self.agent_is_working();
        self.composer.update(cx, |composer, _cx| {
            composer.attach(self.seam());
            composer.set_blocked(false);
            composer.set_answer_hint(None);
            composer.set_running(working);
            // The draft belonged to the old agent.
            composer.reset();
        });
        // The reader's box is where the conversation starts.
        self.focus_wanted = FocusWanted::Composer;
        // The box sends through the message route when the shell has a wire:
        // the engine records the ledger row and the chips, and queues behind a
        // turn when asked. Without a wire it keeps writing the pane directly.
        if let Some(engine) = self.engine.clone() {
            let pane_id = self.pane_id.clone();
            self.composer
                .update(cx, |composer, _cx| composer.attach_wire(engine, pane_id));
        }
        self.refresh(cx);
    }

    /// The seam the composer and the prompt card talk to the agent through.
    fn seam(&self) -> Arc<dyn PaneSeam> {
        match &self.seam {
            Some(seam) => Arc::clone(seam),
            None => Arc::new(NoAgent),
        }
    }

    /// The transcript the pane's agent wrote, as the chat draws it.
    pub fn model(&self) -> &ChatModel {
        &self.model
    }

    /// The reader's message box.
    pub fn composer(&self) -> &Entity<Composer> {
        &self.composer
    }

    /// The reader's box takes the focus on the next draw: the chat is the
    /// lens the reader is looking at, and their next word goes there.
    pub fn take_focus(&mut self) {
        self.focus_wanted = FocusWanted::Composer;
    }

    /// Whether the agent's menu is on screen.
    pub fn has_prompt_card(&self) -> bool {
        self.prompt_card.is_some()
    }

    /// The handle the reader's box takes the focus with.
    pub fn composer_focus(&self, cx: &App) -> FocusHandle {
        self.composer.read(cx).focus_handle().clone()
    }

    /// The card's focus handle, when the agent's menu is on screen.
    pub fn prompt_card_focus(&self, cx: &App) -> Option<FocusHandle> {
        self.prompt_card
            .as_ref()
            .map(|card| card.read(cx).focus_handle().clone())
    }

    /// A read answered: the turns are on screen.
    pub fn apply_conversation(&mut self, response: ConversationResponse) {
        self.model.apply(response);
    }

    /// When the pane's process started, from its own snapshot. The shell feeds
    /// this from the focused pane; the chat also fills it from the session
    /// snapshot it reads for the agent's name.
    pub fn set_started_at(&mut self, started_at: Option<String>) {
        self.started_at = started_at;
    }

    /// Pin the clock the work-duration line reads. The app leaves it unset; a
    /// test pins it so a duration is exact.
    #[cfg(test)]
    pub fn set_now(&mut self, now: DateTime<Utc>) {
        self.now = Some(now);
    }

    /// The clock the work-duration line reads: the pinned test clock when one
    /// is set, the real wall clock otherwise.
    fn now(&self) -> DateTime<Utc> {
        self.now.unwrap_or_else(Utc::now)
    }

    /// A read failed: the message is plain language and a Retry is offered.
    pub fn fail_conversation(&mut self, message: String) {
        self.model.fail(message);
    }

    /// The reader asked for the transcript again.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        self.model.retry();
        self.last_body = None;
        self.refresh(cx);
    }

    /// Fetch the conversation through the wire seam (`Runtime::http`). Every
    /// blocking round-trip runs on a background worker; only the parsed answer
    /// is applied here, on the frame thread.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let pane_id = self.pane_id.clone();
        let need_pane_facts = self.agent_name.is_none() || self.started_at.is_none();
        self.reads += 1;
        self.refresh_generation += 1;
        self.model_refresh_generation += 1;
        self.access_refresh_generation += 1;
        let generation = self.refresh_generation;
        let model_generation = self.model_refresh_generation;
        let access_generation = self.access_refresh_generation;
        cx.spawn(async move |view, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move {
                    let (agent_name, started_at) = if need_pane_facts {
                        fetch_pane_facts(&engine, &pane_id)
                    } else {
                        (None, None)
                    };
                    // A delegation can appear while the conversation body
                    // stands still, so the terminals share this one fetch.
                    let terminals = engine
                        .dispatch_from(None, &json!({ "type": "terminal-list" }))
                        .ok()
                        .flatten();
                    let path = format!("/api/pane/conversation?pane_id={pane_id}");
                    let (status, body) = engine.http("GET", &path, &Value::Null);
                    // The picker's models come from the pane's provider, so
                    // they change with the pane, not with the transcript: one
                    // more question on the same round-trip.
                    let model_path = format!("/api/pane/model?pane_id={pane_id}");
                    let (model_status, model_body) = engine.http("GET", &model_path, &Value::Null);
                    // When the pane asks before it acts, and which answers its
                    // provider can actually keep, on the same round-trip.
                    let access_path = format!("/api/pane/access?pane_id={pane_id}");
                    let (access_status, access_body) =
                        engine.http("GET", &access_path, &Value::Null);
                    // The follow-up queue is part of the same poll: the box
                    // shows what waits behind the turn and whether it holds.
                    let queue_path = format!("/api/pane/queue?pane_id={pane_id}");
                    let (queue_status, queue_body) = engine.http("GET", &queue_path, &Value::Null);
                    // The two pickers' sources share the poll: the provider's
                    // slash commands, and the files, folders, threads, projects
                    // and models the reader can reference.
                    let commands_path = format!("/api/pane/commands?pane_id={pane_id}");
                    let (_, commands_body) = engine.http("GET", &commands_path, &Value::Null);
                    let mentions_path = format!("/api/workspace/mentions?pane_id={pane_id}");
                    let (_, mentions_body) = engine.http("GET", &mentions_path, &Value::Null);
                    RefreshFetch {
                        agent_name,
                        started_at,
                        terminals,
                        status,
                        body,
                        model_status,
                        model_body,
                        access_status,
                        access_body,
                        queue_status,
                        queue_body,
                        commands_body,
                        mentions_body,
                    }
                })
                .await;
            let _ = view.update(cx, |view, cx| {
                view.apply_refresh(fetched, generation, model_generation, access_generation, cx)
            });
        })
        .detach();
    }

    /// Apply one background fetch on the frame thread. A stale fetch is
    /// dropped so a slow socket cannot overwrite a fresher transcript.
    fn apply_refresh(
        &mut self,
        fetched: RefreshFetch,
        generation: u64,
        model_generation: u64,
        access_generation: u64,
        cx: &mut Context<Self>,
    ) {
        if generation != self.refresh_generation {
            return;
        }
        // The model list has its own guard: a slower provider query must not
        // overwrite a fresher one.
        self.apply_model_options(
            fetched.model_status,
            fetched.model_body,
            model_generation,
            cx,
        );
        self.apply_access_options(
            fetched.access_status,
            fetched.access_body,
            access_generation,
            cx,
        );
        if self.agent_name.is_none() {
            self.agent_name = fetched.agent_name;
        }
        if self.started_at.is_none() {
            self.started_at = fetched.started_at;
        }
        let encoded = fetched.terminals.as_ref().map(Value::to_string);
        if self.last_terminals != encoded {
            self.last_terminals = encoded;
            self.terminals = fetched.terminals;
        }
        let queue_encoded = fetched.queue_body.to_string();
        if self.last_queue.as_deref() != Some(queue_encoded.as_str()) {
            self.last_queue = Some(queue_encoded);
            self.queue = if fetched.queue_status == 200 {
                QueueResponse::parse(&fetched.queue_body).ok()
            } else {
                None
            };
            cx.notify();
        }
        // Endpoints stay in every fetch cycle (picker freshness mid-session),
        // but unchanged bodies are not re-applied to the composer.
        let commands_encoded = fetched.commands_body.to_string();
        let commands_changed = self.last_commands.as_deref() != Some(commands_encoded.as_str());
        if commands_changed {
            self.last_commands = Some(commands_encoded);
        }
        let mentions_encoded = fetched.mentions_body.to_string();
        let mentions_changed = self.last_mentions.as_deref() != Some(mentions_encoded.as_str());
        if mentions_changed {
            self.last_mentions = Some(mentions_encoded);
        }
        if commands_changed || mentions_changed {
            let commands = parse_commands(&fetched.commands_body);
            let mentions = parse_mentions(&fetched.mentions_body);
            self.composer.update(cx, |composer, _cx| {
                if commands_changed {
                    composer.set_command_options(commands);
                }
                if mentions_changed {
                    composer.set_mention_options(mentions);
                }
            });
        }
        if fetched.status != 200 {
            // Forget the last good answer: the next good answer must show again
            // even when it is the same body as before.
            self.last_body = None;
            self.fail_conversation(conversation_error_message(fetched.status));
            return;
        }
        let body = fetched.body;
        let encoded = body.to_string();
        if self.last_body.as_deref() == Some(encoded.as_str()) {
            return;
        }
        self.last_body = Some(encoded);
        match ConversationResponse::parse(&body) {
            Ok(response) => self.apply_conversation(response),
            Err(error) => self.fail_conversation(parse_error_message(&error)),
        }
        let working = self.agent_is_working();
        self.composer
            .update(cx, |composer, _cx| composer.set_running(working));
    }

    /// Apply one `GET /api/pane/model` answer on the frame thread. A stale
    /// answer is dropped, and a failed one leaves the picker as it was: a
    /// provider list is not worth a failure message over the transcript.
    fn apply_model_options(
        &mut self,
        status: u16,
        body: Value,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if generation != self.model_refresh_generation {
            return;
        }
        if status != 200 {
            return;
        }
        let encoded = body.to_string();
        if self.last_model_body.as_deref() == Some(encoded.as_str()) {
            return;
        }
        self.last_model_body = Some(encoded);
        let (options, current, switch) = parse_model_answer(&body);
        self.composer.update(cx, |composer, cx| {
            composer.set_model_options(options);
            composer.set_model_label(current.unwrap_or_default());
            composer.set_model_switch(switch);
            cx.notify();
        });
    }

    /// The reader picked a model: ask the pane to switch, and move the picker
    /// only once the pane accepted the choice. A refusal leaves the picker on
    /// the model it had.
    fn select_model(&mut self, model: String, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let pane_id = self.pane_id.clone();
        cx.spawn(async move |view, cx| {
            let body = json!({ "pane_id": pane_id, "model": model.clone() });
            let (status, _body) = cx
                .background_executor()
                .spawn(async move { engine.http("POST", "/api/pane/model", &body) })
                .await;
            let _ = view.update(cx, |view, cx| {
                if status == 200 {
                    view.composer.update(cx, |composer, cx| {
                        composer.set_model_label(model.clone());
                        cx.notify();
                    });
                } else {
                    // The pane refused with a status the reader cannot act on:
                    // say so where a developer will see it, and leave the
                    // picker alone.
                    eprintln!("orion: model switch refused with status {status}");
                }
            });
        })
        .detach();
    }

    /// Apply one `GET /api/pane/access` answer on the frame thread. A stale
    /// answer is dropped and a failed one leaves the picker as it was: the
    /// transcript is not worth a failure message over a permission list.
    fn apply_access_options(
        &mut self,
        status: u16,
        body: Value,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if generation != self.access_refresh_generation {
            return;
        }
        if status != 200 {
            return;
        }
        let encoded = body.to_string();
        if self.last_access_body.as_deref() == Some(encoded.as_str()) {
            return;
        }
        self.last_access_body = Some(encoded);
        let (options, mode, label, applies) = parse_access_answer(&body);
        self.composer.update(cx, |composer, cx| {
            composer.set_access_options(options);
            composer.set_access_mode(mode);
            // The label is the engine's own name for the mode; the picker
            // falls back to it when the list has not arrived.
            composer.set_access_mode_label(label);
            composer.set_access_applies(applies);
            cx.notify();
        });
    }

    /// The reader picked a mode: ask the pane to record it, and move the picker
    /// only once the pane accepted. A mode the provider cannot enforce comes
    /// back as the safe one, so the picker shows what will actually run.
    fn select_access_mode(&mut self, mode: String, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let pane_id = self.pane_id.clone();
        cx.spawn(async move |view, cx| {
            let body = json!({ "pane_id": pane_id, "mode": mode.clone() });
            let (status, answer) = cx
                .background_executor()
                .spawn(async move { engine.http("POST", "/api/pane/access", &body) })
                .await;
            let _ = view.update(cx, |view, cx| {
                if status == 200 {
                    let (_, mode, label, applies) = parse_access_answer(&answer);
                    view.composer.update(cx, |composer, cx| {
                        composer.set_access_mode(mode);
                        composer.set_access_mode_label(label);
                        composer.set_access_applies(applies);
                        cx.notify();
                    });
                } else {
                    eprintln!("orion: permission mode refused with status {status}");
                }
            });
        })
        .detach();
    }

    fn start_poll(&self, cx: &mut Context<Self>) {
        let _ = self;
        cx.spawn(async move |view, cx| loop {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = view.update(cx, |view, cx| {
                // Only a lens on screen is re-read: an off-screen transcript
                // is not worth a socket round-trip, even off the main thread.
                if view.visible {
                    view.refresh(cx);
                }
            });
            if view.upgrade().is_none() {
                break;
            }
        })
        .detach();
    }

    /// How many times this view has read the transcript from the engine.
    pub fn reads(&self) -> u64 {
        self.reads
    }

    /// Whether this lens is the one on screen. A lens that comes back reads
    /// its transcript at once, so it never shows a stale turn.
    pub fn set_visible(&mut self, cx: &mut Context<Self>, visible: bool) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.refresh(cx);
        }
    }

    /// Public API documentation: switch this lens into transcript mode, where
    /// it reads turns and tool cards but offers no composer or stop control.
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    /// Whether the agent owes the reader an answer: it says it is working, or
    /// the reader's message is the last word in the transcript.
    ///
    /// The stop control is live while this holds. The agent's own status is
    /// not enough on its own: a grid that says nothing about the turn leaves
    /// the status idle while the agent works.
    fn agent_is_working(&self) -> bool {
        if self.seam.as_ref().is_some_and(|seam| seam.is_working()) {
            return true;
        }
        self.model
            .turns()
            .last()
            .is_some_and(|turn| turn.role == ChatRole::User)
    }

    /// The agent whose transcript this is, for the role label.
    fn agent_label(&self) -> String {
        self.agent_name
            .clone()
            .or_else(|| self.seam.as_ref().map(|seam| seam.agent_label()))
            .unwrap_or_else(|| "Agent".to_string())
    }

    /// The agent's menu, if it is showing one.
    ///
    /// The card blocks the conversation while it waits: it takes the focus when
    /// it appears, and the composer takes the focus back when it goes.
    fn sync_prompt_card(&mut self, cx: &mut Context<Self>) -> Option<Entity<PromptCard>> {
        let Some(seam) = self.seam.clone() else {
            return self.prompt_card.clone();
        };
        let Some(detected) = seam.prompt() else {
            // The menu is gone: the card goes with it, and so does the record
            // of what was answered.
            if self.prompt_card.take().is_some() {
                self.prompt_subscriptions.clear();
                self.focus_wanted = FocusWanted::Composer;
            }
            self.set_composer_blocked(false, cx);
            return None;
        };
        let Some(prompt) = ChatPrompt::from_value(&detected.to_wire()) else {
            // The shell cannot read the menu: the reader is not blocked by
            // something it cannot see.
            self.set_composer_blocked(false, cx);
            return None;
        };
        // The menu the reader answered a moment ago is not a new question: the
        // agent's screen may still show it, but it is done with.
        if answered_menu_still_shows(self.answered_prompt.as_ref(), &prompt.id, Instant::now()) {
            self.prompt_card = None;
            self.prompt_subscriptions.clear();
            self.set_composer_blocked(false, cx);
            return None;
        }
        let same = self
            .prompt_card
            .as_ref()
            .is_some_and(|card| card.read(cx).prompt_id() == prompt.id);
        if same {
            self.set_composer_blocked(true, cx);
            return self.prompt_card.clone();
        }

        let hint = answer_hint(&prompt);
        let card = cx.new(|cx| PromptCard::new(seam, prompt, cx));
        let subscription = cx.subscribe(&card, |this, card, event, cx| {
            match event {
                PromptCardEvent::Answered => {
                    // The answer went out: the card is done, and the reader's
                    // box takes the focus back.
                    this.answered_prompt =
                        Some((card.read(cx).prompt_id().to_string(), Instant::now()));
                    this.set_composer_blocked(false, cx);
                    this.focus_wanted = FocusWanted::Composer;
                    cx.notify();
                }
            }
        });
        self.prompt_subscriptions.clear();
        self.prompt_subscriptions.push(subscription);
        self.prompt_card = Some(card.clone());
        self.set_composer_blocked(true, cx);
        self.composer.update(cx, |composer, _cx| {
            composer.set_answer_hint(Some(hint));
        });
        self.focus_wanted = FocusWanted::Prompt;
        Some(card)
    }

    /// The composer stops accepting messages while the agent waits for an
    /// answer.
    fn set_composer_blocked(&self, blocked: bool, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, _cx| composer.set_blocked(blocked));
    }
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

/// The bound on the output a tool card shows, and the marker that says where
/// the rest is.
pub use crate::tool_card::MAX_TOOL_CHARS;

/// The diff lines a card shows, and whether the rest is in the Terminal Lens.
fn bounded_lines(lines: &[DiffLine]) -> (Vec<DiffLine>, bool) {
    let mut used = 0usize;
    let mut kept = Vec::new();
    for line in lines {
        used += line.text().len() + 1;
        if used > MAX_TOOL_CHARS {
            return (kept, true);
        }
        kept.push(line.clone());
    }
    (kept, false)
}

/// The chat reading size from the design table: `Theme::chat_prose_size()`
/// (15px comfortable / 14px compact, DESIGN.md §Scale). Prose inherits the
/// UI sans; mono is pinned by inline-code/code/tool/diff elements themselves.
fn chat_prose_px(theme: Theme) -> f32 {
    theme.chat_prose_size()
}

/// The text style of one span: the Quiet Slate type scale, plus the span's own
/// character (inline code, a link, bold, italic).
fn span_style(base: &TextStyle, span: &TextSpan, theme: Theme, inline_code_size: f32) -> TextStyle {
    let mut style = base.clone();
    if span.code {
        style.font_family = "JetBrains Mono".into();
        // Inline code is `0.87em` of its line (DESIGN.md §Faces).
        style.font_size = px(inline_code_size).into();
        style.background_color = Some(theme.inline_code_bg.into());
        style.color = theme.code_accent().into();
    }
    if span.link && span.target.as_deref().is_some_and(opens_in_browser) {
        style.color = theme.link_blue.into();
        style.underline = Some(gpui_kit::UnderlineStyle {
            thickness: px(1.0),
            ..Default::default()
        });
    }
    if span.bold {
        style.font_weight = FontWeight::BOLD;
    }
    if span.italic {
        style.font_style = FontStyle::Italic;
    }
    style
}

/// One markdown line as a row of the Quiet Slate type scale.
fn render_markdown_line(
    line: &MarkdownLine,
    theme: Theme,
    row_seq: &mut usize,
    thinking: bool,
) -> impl IntoElement {
    let style = block_style(&line.style);
    let scale = theme.density_scale();
    // The reading scale (DESIGN.md §Scale): prose in the UI sans at
    // `Theme::chat_prose_size()` (15px comfortable / 14px compact), a code
    // block on `--fs-sm`, headings on `--fs-xl`/`--fs-lg` so they stay bold
    // and larger than prose. No font family is pinned here, so prose
    // inherits the UI sans; inline code, code blocks, tool rows and diffs
    // pin the mono face themselves.
    let size = match &line.style {
        BlockKind::Heading(level) => theme.chat_heading_size(*level),
        BlockKind::Code => theme.chat_code_size(),
        _ => chat_prose_px(theme),
    };
    let mut base = TextStyle {
        color: crate::theme::hsla(if thinking {
            theme.text_faint
        } else if style.quote {
            theme.text_dim
        } else if style.bold {
            theme.text_strong
        } else {
            theme.text
        }),
        font_size: px(size).into(),
        line_height: gpui_kit::relative(CHAT_LINE_HEIGHT),
        ..Default::default()
    };
    if thinking {
        base.font_style = FontStyle::Italic;
    }
    if style.bold {
        base.font_weight = FontWeight::BOLD;
    }

    // A list item draws its own bullet; the marker is not part of the prose.
    let (text, shift) = if line.style.list_depth().is_some() {
        let (body, shift) = list_item_parts(&line.text);
        (body.to_string(), shift)
    } else {
        (line.text.clone(), 0)
    };

    let selector = match line.style {
        BlockKind::Heading(_) => "chat-heading",
        BlockKind::ListItem(_) => "chat-list-item",
        _ => "",
    }
    .to_string();
    let mut row = div()
        .flex()
        .flex_row()
        .items_start()
        .debug_selector(move || selector.clone());
    if style.indent > 0.0 {
        row = row.pl(px(style.indent * scale));
    }
    if style.quote {
        row = row
            .border_l_2()
            .border_color(theme.border_strong)
            .pl(px(style.indent * scale + 8.0));
    }
    if line.style.list_depth().is_some() {
        row = row.child(
            div()
                .text_color(if thinking {
                    theme.text_faint
                } else {
                    theme.text_dim
                })
                .text_size(px(size))
                .child("• "),
        );
    }

    // The spans are the line's own runs: inline code, links, bold, italic.
    for span in spans(line) {
        let start = span.range.start.saturating_sub(shift);
        let end = span.range.end.saturating_sub(shift);
        let Some(slice) = text.get(start..end) else {
            continue;
        };
        if slice.is_empty() {
            continue;
        }
        let span_style = span_style(&base, &span, theme, size * CHAT_INLINE_CODE_RATIO);
        *row_seq += 1;
        let styled =
            StyledText::new(slice.to_string()).with_default_highlights(&span_style, Vec::new());
        let mut element = div().id(*row_seq);
        // A web link opens in the browser; anything else stays in the app.
        if let Some(target) = span
            .target
            .as_deref()
            .filter(|target| opens_in_browser(target))
        {
            let target = target.to_string();
            element = element.debug_selector(|| "chat-link".to_string()).child(
                Link::new(*row_seq)
                    .child(styled)
                    .on_click(move |_, _window, app| app.open_url(&target)),
            );
        } else {
            element = element.child(styled);
        }
        row = row.child(element);
    }
    row
}

/// A fenced code block: one quiet panel, mono lines, no syntax colours.
fn render_code_block(lines: &[MarkdownLine], theme: Theme) -> impl IntoElement {
    let text_style = TextStyle {
        color: crate::theme::hsla(theme.text),
        font_size: px(theme.chat_code_size()).into(),
        font_family: "JetBrains Mono".into(),
        line_height: gpui_kit::relative(CHAT_LINE_HEIGHT),
        ..Default::default()
    };
    let mut block = div()
        .flex()
        .flex_col()
        .rounded_md()
        .bg(theme.surface_raised)
        .px_2()
        .py_1()
        .debug_selector(|| "chat-code-block".to_string());
    for line in lines {
        block = block.child(
            StyledText::new(line.text.clone()).with_default_highlights(&text_style, Vec::new()),
        );
    }
    block
}

/// A horizontal rule: a quiet line, not three dashes.
fn render_rule(theme: Theme) -> impl IntoElement {
    div()
        .h(px(1.0))
        .w_full()
        .mt_1()
        .mb_1()
        .bg(theme.border_soft)
}

impl ChatView {
    /// Markdown prose, in the Quiet Slate type scale. `thinking` paints the
    /// body of a thinking row in faint italic mono instead of ordinary prose.
    /// The parse is content-keyed and reused until `text` changes.
    fn render_text_block(
        &self,
        text: &str,
        theme: Theme,
        row_seq: &mut usize,
        thinking: bool,
    ) -> Vec<gpui_kit::AnyElement> {
        let lines = self.markdown_cache.borrow_mut().get_or_parse(text);
        let mut blocks: Vec<gpui_kit::AnyElement> = Vec::new();
        let mut index = 0;
        while index < lines.len() {
            let line = &lines[index];
            if line.style.is_code() {
                // A fenced block is one panel, not one panel per line.
                let start = index;
                while index < lines.len() && lines[index].style.is_code() {
                    index += 1;
                }
                blocks.push(render_code_block(&lines[start..index], theme).into_any_element());
                continue;
            }
            if line.style.is_rule() {
                blocks.push(render_rule(theme).into_any_element());
            } else {
                blocks
                    .push(render_markdown_line(line, theme, row_seq, thinking).into_any_element());
            }
            index += 1;
        }
        blocks
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.row_seq.set(0);
        let theme = Theme::current();

        // Where the reader is: the follow rule follows the scroll position,
        // so a scrollbar drag pins the view just like the wheel does.
        let offset = f32::from(self.scroll_handle.offset().y);
        let max_offset = f32::from(self.scroll_handle.max_offset().y);
        self.model.sync_scroll(offset, max_offset);

        let chat = div()
            .id("chat-view")
            .debug_selector(|| "chat-view".to_string())
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.panel_bg())
            .rounded(px(theme.radius_panel()))
            .text_color(theme.text)
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                let delta = f32::from(ev.delta.pixel_delta(window.line_height()).y);
                let offset = f32::from(this.scroll_handle.offset().y);
                let max_offset = f32::from(this.scroll_handle.max_offset().y);
                // Scrolling up pins the view; the scroll position itself says
                // when the reader is back at the bottom.
                this.model.on_scroll(delta, at_bottom(offset, max_offset));
                cx.notify();
            }));

        let mut root = chat.child(self.render_status_bar());

        // A failed read says so in plain language and offers a Retry.
        if let Some(message) = self.model.failure().map(str::to_string) {
            root = root.child(self.render_failure(&message, cx));
        }

        let content: gpui_kit::AnyElement = if self.model.is_loading() {
            self.render_loading()
        } else if self.model.is_empty() {
            self.render_empty()
        } else {
            self.render_turns(cx)
        };

        // The terminals the agent started sit under the conversation: they are
        // not transcript turns, so they follow the last turn instead of
        // pretending to be one.
        let mut scroll_body = div().flex().flex_col().child(content);
        if let Some(cards) = self.render_terminal_cards(cx) {
            scroll_body = scroll_body.child(cards);
        }

        // One scroll owner: this panel shrinks inside the chat column
        // (`min_h(0)` beats the flex item's auto minimum) and is the only
        // element with `overflow_y_scroll` + `track_scroll`. `scroll_body`
        // and the turn column are plain flex columns, never scrollers, so
        // there is no nested same-direction scroll to fight the handle.
        let list = div()
            .id("chat-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&self.scroll_handle)
            .child(scroll_body);

        // New turns follow the bottom only while the reader is there.
        if self.model.follows_bottom() {
            self.scroll_handle.scroll_to_bottom();
        }

        // `list` keeps its id/track_scroll/overflow; the relative wrapper is
        // its flex slot and anchors the Jump-to-latest overlay.
        let mut scroll_area = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(list);
        if !self.model.follows_bottom() && !self.model.is_loading() && !self.model.is_empty() {
            scroll_area = scroll_area.child(
                div()
                    .id("chat-jump-to-latest")
                    .debug_selector(|| "chat-jump-to-latest".to_string())
                    .test_support()
                    .absolute()
                    .bottom(px(SPACE_3))
                    .right(px(SPACE_3))
                    .child(
                        Button::new("chat-jump-to-latest-button")
                            .label("Jump to latest")
                            .accessibility_label("Jump to latest")
                            .tooltip("Jump to latest")
                            .h(px(TOUCH_TARGET))
                            .min_h(px(TOUCH_TARGET))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let max_offset = f32::from(this.scroll_handle.max_offset().y);
                                this.model.sync_scroll(-max_offset, max_offset);
                                this.scroll_handle.scroll_to_bottom();
                                cx.notify();
                            })),
                    ),
            );
        }
        root = root.child(scroll_area);

        // The agent's menu blocks the conversation while it waits for an answer.
        let prompt_card = self.sync_prompt_card(cx);
        if let Some(card) = &prompt_card {
            root = root.child(
                div()
                    .id("chat-prompt-slot")
                    .debug_selector(|| "chat-prompt-slot".to_string())
                    .flex()
                    .flex_col()
                    .font_family("JetBrains Mono")
                    .px_3()
                    .pb_2()
                    .child(card.clone()),
            );
        }

        // A transcript column reads the conversation but cannot drive it: no
        // composer, and therefore no stop control. The center chat keeps both.
        // Its one footer line names the pane's real access mode — the label
        // the shared poll already applied to this view's composer — and says
        // nothing while no mode has been reported.
        if self.read_only {
            let access_label = self.composer.read(cx).model().access_button_label();
            if access_label != "Access mode unavailable" {
                root = root.child(
                    div()
                        .id("chat-transcript-access-footer")
                        .debug_selector(|| "chat-transcript-access-footer".to_string())
                        .test_support()
                        .px_3()
                        .py_1()
                        .text_size(px(theme.font_ui_secondary()))
                        .text_color(theme.token_text_dim())
                        .child(access_label),
                );
            }
        }
        if !self.read_only {
            if let Some(panel) = self.render_queue(cx) {
                root = root.child(panel);
            }
            root = root.child(
                div()
                    .id("chat-composer-slot")
                    .debug_selector(|| "chat-composer-slot".to_string())
                    .flex()
                    .justify_center()
                    .w_full()
                    .child(self.composer.clone()),
            );
        }

        // The focus follows the conversation: the card when the agent asks, the
        // composer's box when it is the reader's turn again. A read-only lens
        // has no composer on screen to take the focus.
        match self.focus_wanted {
            FocusWanted::Prompt => {
                if let Some(card) = &prompt_card {
                    let handle = card.read(cx).focus_handle().clone();
                    handle.focus(window, cx);
                }
            }
            FocusWanted::Composer if !self.read_only => {
                let handle = self.composer.read(cx).focus_handle().clone();
                handle.focus(window, cx);
            }
            FocusWanted::Composer | FocusWanted::None => {}
        }
        self.focus_wanted = FocusWanted::None;

        root
    }
}

impl ChatView {
    fn render_status_bar(&self) -> impl IntoElement {
        let theme = Theme::current();
        let source = if self.model.is_loading() {
            "loading…".to_string()
        } else {
            source_label(self.model.source()).to_string()
        };
        let count = self.model.turns().len();
        let status = self
            .seam
            .as_ref()
            .map(|seam| {
                session_status::badge_word(session_status::state_of(seam.status())).to_string()
            })
            .unwrap_or_default();
        let status_label = format!("{source} · {count} turns · {status}");
        div()
            .id("chat-status")
            .aria_label(status_label)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme.space_2()))
            .h(px(28.0))
            .px_3()
            .font_family("JetBrains Mono")
            .text_size(px(theme.font_ui_secondary()))
            .text_color(theme.token_text_dim())
            .child(source)
            .child(format!(" · {count} turns · {status}"))
            .test_support()
    }

    /// The loading state: a skeleton of the turns that are on their way.
    fn render_loading(&self) -> gpui_kit::AnyElement {
        let _theme = Theme::current();
        let mut column = div()
            .id("chat-loading")
            .debug_selector(|| "chat-loading".to_string())
            .flex()
            .flex_col()
            .gap(px(SPACE_3))
            .p_3();
        for width in [220.0, 320.0, 180.0] {
            column = column.child(Skeleton::new().h(px(SPACE_3)).w(px(width)));
        }
        column.into_any_element()
    }

    /// The empty state: the transcript is readable and holds no turns.
    fn render_empty(&self) -> gpui_kit::AnyElement {
        let _theme = Theme::current();
        div()
            .id("chat-empty")
            .debug_selector(|| "chat-empty".to_string())
            .child(
                Empty::new().header(
                    EmptyHeader::new()
                        .title(EmptyTitle::new().child("No conversation yet."))
                        .description(EmptyDescription::new().child(
                            "This agent has not written a transcript. The terminal lens shows its live output.",
                        )),
                ),
            )
            .into_any_element()
    }

    /// The failed state: a plain-language message and a Retry.
    fn render_failure(&self, message: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current();
        div()
            .id("chat-error")
            .debug_selector(|| "chat-error".to_string())
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(SPACE_3))
            .px_3()
            .py_2()
            .bg(theme.danger_tint)
            .child(Alert::error("chat-error-message", message.to_string()))
            .child(
                div()
                    .id("chat-retry")
                    .debug_selector(|| "chat-retry".to_string())
                    .flex()
                    .child(
                        Button::new("chat-retry")
                            .label("Try again")
                            .primary()
                            .h(px(TOUCH_TARGET))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.retry(cx);
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_turns(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        // `recent_turns` borrows only the visible slice. Rendering needs no
        // mutable access to `self` (row ids live in a `Cell`), so the borrowed
        // turns stay borrowed for the whole loop instead of cloning up to 200
        // whole turns every frame.
        let turns = recent_turns(self.model.turns(), MAX_RECENT_TURNS);
        let total = self.model.turns().len();
        // The work-duration line belongs to the agent's latest word. The
        // pane's start is one value for the whole session, so repeating it on
        // every older turn would read as several different durations for one
        // stretch of work: it goes on the newest agent turn only.
        let mut latest_agent_index: Option<usize> = None;
        for (offset, turn) in turns.iter().enumerate() {
            if turn.role == ChatRole::Assistant {
                latest_agent_index = Some(total - turns.len() + offset);
            }
        }
        let mut column = div()
            .id("chat-turns")
            .flex()
            .flex_col()
            .gap(px(SPACE_3))
            .p_3();
        if total > MAX_RECENT_TURNS {
            let theme = Theme::current();
            column = column.child(
                div()
                    .id("chat-turn-cap-note")
                    .debug_selector(|| "chat-turn-cap-note".to_string())
                    .test_support()
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.token_text_dim())
                    .aria_label(format!("Showing last {MAX_RECENT_TURNS} of {total} turns"))
                    .child(format!("Showing last {MAX_RECENT_TURNS} of {total} turns")),
            );
        }
        for (offset, turn) in turns.iter().enumerate() {
            let index = total - turns.len() + offset;
            let show_worked_for = Some(index) == latest_agent_index;
            column = column.child(self.render_turn(index, turn, show_worked_for, cx));
        }
        column.into_any_element()
    }

    /// The text of a user turn: the prompt the agent received. The ledger
    /// joins its row to the turn by this text.
    fn turn_text(turn: &ChatTurn) -> String {
        let mut text = String::new();
        for part in &turn.parts {
            if let ChatPart::Text {
                text: part_text, ..
            } = part
            {
                text.push_str(part_text);
            }
        }
        text
    }

    /// The follow-up queue above the box: what waits behind the running turn,
    /// with Send now and Remove, and the held banner with Resume.
    fn render_queue(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let queue = self.queue.as_ref()?;
        if queue.is_empty() {
            return None;
        }
        let theme = Theme::current();
        let mut panel = div()
            .id("chat-queue")
            .debug_selector(|| "chat-queue".to_string())
            .test_support()
            .flex()
            .flex_col()
            .gap(px(SPACE_1))
            .w_full()
            .max_w(px(820.0))
            .px(px(theme.space_3()))
            .pb(px(theme.space_1()));
        let header = if queue.paused {
            "Queue paused · Resume to keep sending".to_string()
        } else {
            format!("{} waiting behind the turn", queue.queue.len())
        };
        let mut header_row = div()
            .id(self.next_row_id())
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(SPACE_2))
            .text_size(px(11.0 * theme.density_scale()))
            .text_color(theme.token_text_dim())
            .child(header);
        if queue.paused {
            header_row = header_row.child(
                Button::new("chat-queue-resume")
                    .label("Resume")
                    .ghost()
                    .xsmall()
                    .h(px(28.0))
                    .accessibility_label("Resume the queue")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.queue_resume(cx);
                    })),
            );
        }
        panel = panel.child(header_row);
        for item in &queue.queue {
            let text = item.text.clone();
            let id = item.id.clone();
            let send_id = id.clone();
            let remove_id = id.clone();
            panel = panel.child(
                div()
                    .id(self.next_row_id())
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_2))
                    .min_h(px(32.0))
                    .text_size(px(12.0 * theme.density_scale()))
                    .text_color(theme.token_text_muted())
                    .child(div().min_w(px(0.0)).truncate().child(text))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(SPACE_1))
                            .child(
                                Button::new(format!("chat-queue-send-{id}"))
                                    .label("Send now")
                                    .ghost()
                                    .xsmall()
                                    .h(px(28.0))
                                    .accessibility_label("Send this follow-up now")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.queue_send(send_id.clone(), cx);
                                    })),
                            )
                            .child(
                                Button::new(format!("chat-queue-remove-{id}"))
                                    .label("Remove")
                                    .ghost()
                                    .xsmall()
                                    .h(px(28.0))
                                    .accessibility_label("Remove this follow-up")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.queue_remove(remove_id.clone(), cx);
                                    })),
                            ),
                    ),
            );
        }
        Some(panel.into_any_element())
    }

    /// Send one queued follow-up now: an explicit steer past the running turn.
    fn queue_send(&mut self, id: String, cx: &mut Context<Self>) {
        self.queue_post("/api/pane/queue/send", Some(id), cx);
    }

    /// Drop one queued follow-up.
    fn queue_remove(&mut self, id: String, cx: &mut Context<Self>) {
        self.queue_post("/api/pane/queue/remove", Some(id), cx);
    }

    /// Let a held queue move again.
    fn queue_resume(&mut self, cx: &mut Context<Self>) {
        self.queue_post("/api/pane/queue/resume", None, cx);
    }

    /// Ask the engine to change the queue, then re-read it. The answer carries
    /// the new queue, but one poll is simpler than trusting a partial shape.
    fn queue_post(&mut self, path: &'static str, id: Option<String>, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let pane_id = self.pane_id.clone();
        cx.spawn(async move |view, cx| {
            let mut body = json!({ "pane_id": pane_id });
            if let Some(id) = id {
                body["id"] = Value::String(id);
            }
            let (status, _body) = cx
                .background_executor()
                .spawn(async move { engine.http("POST", path, &body) })
                .await;
            if status == 200 {
                let _ = view.update(cx, |view, cx| {
                    view.last_queue = None;
                    view.refresh(cx);
                });
            }
        })
        .detach();
    }

    /// The chips a user turn carried, drawn as one quiet row under the role
    /// line. Files and folders are paths; thread, project and model chips are
    /// references. Nothing here is fetched or uploaded.
    fn render_chip_row(&self, chips: &[Attachment], theme: Theme) -> gpui_kit::AnyElement {
        let mut row = div()
            .id(self.next_row_id())
            .debug_selector(|| "chat-chips".to_string())
            .test_support()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_2));
        for chip in chips {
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
                    .id(self.next_row_id())
                    .flex()
                    .items_center()
                    .h(px(24.0))
                    .px(px(SPACE_2))
                    .rounded(px(theme.radius_card()))
                    .bg(theme.block_output_bg())
                    .border_1()
                    .border_color(theme.border_subtle())
                    .text_size(px(11.0 * theme.density_scale()))
                    .text_color(theme.token_text_muted())
                    .child(label),
            );
        }
        row.into_any_element()
    }

    fn render_turn(
        &self,
        index: usize,
        turn: &ChatTurn,
        show_worked_for: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = Theme::current();
        let is_user = turn.role == ChatRole::User;
        // The reader's prompts are tinted rounded blocks; the agent's prose
        // sits straight on the panel with no card of its own.
        let mut card = div()
            .id(self.next_row_id())
            .debug_selector(|| "chat-turn".to_string())
            .flex()
            .flex_col()
            .gap(px(ROW_GAP));
        if is_user {
            card = card
                .rounded(px(theme.radius_card()))
                .bg(theme.block_prompt_bg())
                .p(px(theme.space_4()));
        } else {
            card = card.py(px(theme.space_1()));
        }

        // The role and the time it happened: a turn without them is a rumour.
        // A user prompt pill carries the stamp in its accessible name only —
        // the words themselves sit calm on the card surface; an agent turn
        // keeps the visible stamp row.
        let stamp = format_timestamp(turn.ts.as_deref().or(turn.end_ts.as_deref()));
        let role_label = if is_user {
            "You".to_string()
        } else {
            self.agent_label()
        };
        if is_user {
            let aria = if stamp.is_empty() {
                role_label
            } else {
                format!("{role_label} · {stamp}")
            };
            card = card.aria_label(aria);
        } else {
            card = card.child(
                div()
                    .id(self.next_row_id())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SPACE_2))
                    .text_size(px(11.0 * theme.density_scale()))
                    .text_color(theme.token_text_dim())
                    .child(div().min_w(px(0.0)).truncate().child(role_label))
                    .child(stamp),
            );
        }

        // A user turn keeps the chips it carried: the ledger row is joined by
        // the prompt text, so an older turn still shows them after a restart.
        if is_user {
            let text = Self::turn_text(turn);
            if let Some(chips) = self.model.attachment_row(&text) {
                if !chips.is_empty() {
                    card = card.child(self.render_chip_row(&chips, theme));
                }
            }
        }

        // The time the pane has worked, from the pane's own start: the one
        // line that says how long the agent's work has run. It sits under the
        // agent's newest turn and names the duration, or says plainly that the
        // start time is unavailable.
        if show_worked_for && !is_user {
            let line = worked_line(self.started_at.as_deref(), self.now());
            card = card.child(
                div()
                    .id(self.next_row_id())
                    .debug_selector(|| "chat-worked".to_string())
                    .test_support()
                    .text_size(px(11.0 * theme.density_scale()))
                    .text_color(theme.token_text_dim())
                    .aria_label(line.clone())
                    .child(line),
            );
        }

        for (part_index, part) in turn.parts.iter().enumerate() {
            card = card.child(self.render_part(index, part_index, part, cx));
        }
        card
    }

    /// Prose: the markdown of one part, in the Quiet Slate scale.
    fn render_prose(&self, text: &str, theme: Theme) -> gpui_kit::AnyElement {
        let mut column = div().id(self.next_row_id()).flex().flex_col();
        let mut row_seq = self.row_seq.get();
        for line in self.render_text_block(text, theme, &mut row_seq, false) {
            column = column.child(line);
        }
        self.row_seq.set(row_seq);
        column.into_any_element()
    }

    fn render_part(
        &self,
        turn_index: usize,
        part_index: usize,
        part: &ChatPart,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let theme = Theme::current();
        match part_card(part) {
            PartCard::Text { text } => self.render_prose(&text, theme),
            PartCard::Thinking { text } => {
                let open = self.model.is_thinking_open(turn_index, part_index);
                let mut folded = div()
                    .id(self.next_row_id())
                    .flex()
                    .flex_col()
                    .gap(px(theme.space_1()));
                folded = folded.child(
                    Button::new(format!("chat-thinking-{turn_index}-{part_index}"))
                        .debug_selector(|| "chat-thinking".to_string())
                        .label(if open {
                            "Thinking (collapse)"
                        } else {
                            "Thinking (expand)"
                        })
                        .text()
                        .h(px(TOUCH_TARGET))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.model.toggle_thinking(turn_index, part_index);
                            cx.notify();
                        })),
                );
                if open {
                    let mut body = div()
                        .id(self.next_row_id())
                        .debug_selector(|| "chat-thinking-body".to_string())
                        .px_2()
                        .py_1();
                    let mut row_seq = self.row_seq.get();
                    for line in self.render_text_block(&text, theme, &mut row_seq, true) {
                        body = body.child(line);
                    }
                    self.row_seq.set(row_seq);
                    folded = folded.child(body);
                }
                folded.into_any_element()
            }
            PartCard::Tool(card) => {
                self.render_tool_row(turn_index, part_index, &card, &[], false, cx)
            }
            PartCard::Diff { card, lines } => {
                let (lines, clipped) = bounded_lines(&lines);
                self.render_tool_row(turn_index, part_index, &card, &lines, clipped, cx)
            }
            PartCard::Notice { text, source } => {
                let source = source.unwrap_or_default();
                div()
                    .id(self.next_row_id())
                    .text_size(px(12.0 * theme.density_scale()))
                    .text_color(theme.notice)
                    .child(if source.is_empty() {
                        text
                    } else {
                        format!("[{source}] {text}")
                    })
                    .into_any_element()
            }
            PartCard::Compact { text } => div()
                .id(self.next_row_id())
                .text_size(px(12.0 * theme.density_scale()))
                .text_color(theme.text_dim)
                .child(format!("Compacted: {text}"))
                .into_any_element(),
            PartCard::Other | PartCard::Unknown => self.render_other_part(part, theme),
        }
    }

    /// The parts this shell does not draw as a card of their own: background
    /// tasks, skills, images.
    fn render_other_part(&self, part: &ChatPart, theme: Theme) -> gpui_kit::AnyElement {
        match part {
            ChatPart::TaskResult { tasks } => {
                let mut column = div().id(self.next_row_id()).flex().flex_col().gap(px(2.0));
                for task in tasks {
                    column = column.child(
                        div()
                            .id(self.next_row_id())
                            .text_size(px(12.0 * theme.density_scale()))
                            .child(format!(
                                "Task {} [{}]: {}",
                                task.title, task.status, task.result
                            )),
                    );
                }
                column.into_any_element()
            }
            ChatPart::Skill { skill } => div()
                .id(self.next_row_id())
                .text_size(px(12.0 * theme.density_scale()))
                .text_color(theme.text_dim)
                .child(format!(
                    "Skill {} ({}/{})",
                    skill.name, skill.evidence, skill.status
                ))
                .into_any_element(),
            ChatPart::Image {
                media_type,
                image_ref,
            } => div()
                .id(self.next_row_id())
                .text_size(px(12.0 * theme.density_scale()))
                .child(format!("Image ({media_type}) \u{2014} {image_ref}"))
                .into_any_element(),
            _ => div()
                .id(self.next_row_id())
                .text_size(px(12.0 * theme.density_scale()))
                .text_color(theme.text_dim)
                .child("(unsupported part)")
                .into_any_element(),
        }
    }

    /// A tool call: a row that folds away, with its work inside.
    fn render_tool_row(
        &self,
        turn_index: usize,
        part_index: usize,
        card: &ToolCard,
        lines: &[DiffLine],
        diff_clipped: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let theme = Theme::current();
        let open = self.model.is_tool_open(turn_index, part_index);
        let failed = card.status == ToolStatus::Failed;

        let mut row = div()
            .id(self.next_row_id())
            .debug_selector(|| "chat-tool".to_string())
            .test_support()
            .aria_label(card.name.clone())
            .flex()
            .flex_col()
            .gap(px(SPACE_1))
            .rounded(px(theme.radius_card()))
            .bg(theme.block_output_bg())
            .p(px(theme.space_3()));

        // The header: caret, verb, object (DESIGN.md §5). A shell call shows
        // the command it ran, with the `$` a reader expects, instead of the
        // summary's paraphrase of it.
        let verb = tool_verb(&card.name);
        let object = tool_object(&card.summary, &card.name);
        let is_shell_call = matches!(card.name.as_str(), "Bash" | "BashOutput");
        let command = if is_shell_call {
            card.input
                .lines()
                .next()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('{') && !line.starts_with('['))
                .map(|line| format!("$ {line}"))
                .unwrap_or(object)
        } else {
            object
        };
        let tool_header_name = format!("Toggle tool {}", card.name);
        row = row.child(
            Button::new(self.next_row_id())
                .debug_selector(|| "chat-tool-header".to_string())
                .text()
                .w_full()
                .p_0()
                .h_auto()
                .min_h(px(TOUCH_TARGET))
                .accessibility_label(tool_header_name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.model.toggle_tool(turn_index, part_index);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(ROW_GAP))
                        .child(
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .text_color(theme.token_text_dim()),
                        )
                        .child(
                            div()
                                .text_size(px(13.0 * theme.density_scale()))
                                .text_color(if failed {
                                    theme.indicator_blocked
                                } else {
                                    theme.token_text_dim()
                                })
                                .child(match verb {
                                    Some(verb) => verb.to_string(),
                                    None => card.name.clone(),
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.0 * theme.density_scale()))
                                .font_family("JetBrains Mono")
                                .text_color(if failed {
                                    theme.indicator_blocked
                                } else {
                                    theme.text_primary()
                                })
                                .child(command),
                        )
                        .child(
                            // Dot plus word, never colour alone: green for
                            // done, ruby for failed (the P1 DONE/ERROR pair).
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(SPACE_1))
                                .child(div().size(px(8.0)).rounded_full().flex_none().bg(
                                    if failed {
                                        theme.indicator_blocked
                                    } else {
                                        theme.status_done
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(px(11.0 * theme.density_scale()))
                                        .text_color(if failed {
                                            theme.indicator_blocked
                                        } else {
                                            theme.token_text_dim()
                                        })
                                        .child(card.status.as_word()),
                                ),
                        ),
                ),
        );

        if open {
            // Under the verb, the tool's own id names the row (DESIGN.md §5).
            row = row.child(
                div()
                    .id(self.next_row_id())
                    .text_size(px(11.0 * theme.density_scale()))
                    .font_family("JetBrains Mono")
                    .text_color(theme.token_text_dim())
                    .truncate()
                    .child(card.name.clone()),
            );
            if !card.input.is_empty() {
                let (input, clipped) = clipped_output(&card.input);
                row = row.child(self.render_tool_text(&input, theme, cx));
                if clipped {
                    // The Terminal Lens holds the output, not the arguments.
                    row = row.child(
                        div()
                            .id(self.next_row_id())
                            .text_size(px(11.0 * theme.density_scale()))
                            .text_color(theme.token_text_dim())
                            .child("The arguments are longer than the chat shows."),
                    );
                }
            }
            if card.arguments_omitted {
                row = row.child(
                    div()
                        .id(self.next_row_id())
                        .text_size(px(11.0 * theme.density_scale()))
                        .text_color(theme.token_text_dim())
                        .child("Arguments omitted (too large for the transcript page)."),
                );
            }
            if !lines.is_empty() {
                row = row.child(self.render_diff(lines, theme));
                if diff_clipped {
                    row = row.child(self.render_terminal_path(cx));
                }
            } else {
                let (output, clipped) = clipped_output(&card.output);
                if !output.is_empty() {
                    row = row.child(self.render_tool_text(&output, theme, cx));
                }
                if clipped {
                    // The rest of the output is in the Terminal Lens.
                    row = row.child(self.render_terminal_path(cx));
                }
            }
            if failed && card.output.is_empty() {
                row = row.child(
                    div()
                        .id(self.next_row_id())
                        .text_size(px(11.0 * theme.density_scale()))
                        .text_color(theme.indicator_blocked)
                        .child("This tool call failed."),
                );
            }
        }
        row.into_any_element()
    }

    /// A tool's input or output: mono, line by line, with its file paths as
    /// controls inside the line they sit on.
    fn render_tool_text(
        &self,
        text: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let text_style = TextStyle {
            color: crate::theme::hsla(theme.text_primary()),
            font_size: px(theme.chat_code_size()).into(),
            font_family: "JetBrains Mono".into(),
            ..Default::default()
        };
        let mut block = div()
            .id(self.next_row_id())
            .debug_selector(|| "chat-tool-output".to_string())
            .flex()
            .flex_col()
            .rounded_md()
            .px_2()
            .py_1()
            // A long line stays inside the panel; the whole output is in the
            // Terminal Lens.
            .overflow_x_hidden();

        let mut links = 0usize;
        for line in lines_with_paths(text) {
            let mut row = div()
                .id(self.next_row_id())
                .flex()
                .flex_row()
                .w_full()
                // A long line stays inside the panel.
                .overflow_hidden();
            let mut cursor = 0;
            // The link budget is for the whole card, not for one line.
            let budget = MAX_FILE_LINKS.saturating_sub(links);
            for (range, path) in line.paths.iter().take(budget) {
                if range.start > cursor {
                    if let Some(before) = line.text.get(cursor..range.start) {
                        row = row.child(
                            StyledText::new(before.to_string())
                                .with_default_highlights(&text_style, Vec::new()),
                        );
                    }
                }
                // The path is a control: it opens the file.
                let target = path.clone();
                row = row.child(
                    Button::new(format!("chat-file-path-{}", self.next_row_id()))
                        .debug_selector(|| "chat-file-path".to_string())
                        .label(path.clone())
                        .text()
                        .text_color(theme.code_accent())
                        .underline()
                        .on_click(cx.listener(move |_this, _, _, cx| {
                            cx.emit(ChatEvent::OpenFile(target.clone()));
                            cx.notify();
                        })),
                );
                links += 1;
                cursor = range.end;
            }
            if let Some(rest) = line.text.get(cursor..) {
                if !rest.is_empty() {
                    row = row.child(
                        StyledText::new(rest.to_string())
                            .with_default_highlights(&text_style, Vec::new()),
                    );
                }
            }
            block = block.child(row);
        }
        block.into_any_element()
    }

    /// An edit diff: the added lines in `--syntax-inserted`, the deleted ones
    /// in `--syntax-deleted`, with the context between them.
    fn render_diff(&self, lines: &[DiffLine], theme: Theme) -> gpui_kit::AnyElement {
        let mut block = div()
            .id(self.next_row_id())
            .debug_selector(|| "chat-diff".to_string())
            .flex()
            .flex_col()
            .rounded_md()
            .bg(theme.surface_raised_2)
            .px_2()
            .py_1();
        for line in lines {
            let color = match line {
                DiffLine::Added(_) => theme.diff_add,
                DiffLine::Removed(_) => theme.diff_del,
                DiffLine::Context(_) => theme.text_muted,
            };
            let text_style = TextStyle {
                color: crate::theme::hsla(color),
                font_size: px(theme.chat_code_size()).into(),
                font_family: "JetBrains Mono".into(),
                ..Default::default()
            };
            block = block.child(
                div()
                    .id(self.next_row_id())
                    .flex()
                    .flex_row()
                    .gap(px(ROW_GAP))
                    .child(
                        StyledText::new(line.sign().to_string())
                            .with_default_highlights(&text_style, Vec::new()),
                    )
                    .child(
                        StyledText::new(line.text().to_string())
                            .with_default_highlights(&text_style, Vec::new()),
                    ),
            );
        }
        block.into_any_element()
    }

    /// The path to the whole output: the Terminal Lens has it.
    fn render_terminal_path(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let _theme = Theme::current();
        Button::new("chat-terminal-path")
            .debug_selector(|| "chat-terminal-path".to_string())
            .label("View full in Terminal")
            .text()
            .h(px(TOUCH_TARGET))
            .on_click(cx.listener(|_this, _, _, cx| {
                cx.emit(ChatEvent::ShowTerminal);
                cx.notify();
            }))
            .into_any_element()
    }

    /// The terminals this pane's agent started, as compact cards under the
    /// conversation.
    ///
    /// A delegation is not a transcript turn — the agent's own record does not
    /// carry it — so the cards sit after the last turn under a label that says
    /// whose they are. The status badge follows the sidebar's rule exactly: a
    /// terminal that has not reported shows no badge, and the shell does not
    /// guess one from the screen.
    fn render_terminal_cards(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let terminals = self.terminals.as_ref()?;
        let rows = delegated_terminals(terminals, &self.pane_id);
        if rows.is_empty() {
            return None;
        }
        let theme = Theme::current();
        let mut section = div()
            .id(self.next_row_id())
            .debug_selector(|| "chat-terminals".to_string())
            .flex()
            .flex_col()
            .font_family("JetBrains Mono")
            .gap(px(SPACE_1))
            .px_3()
            .pb_3()
            .child(
                div()
                    .text_size(px(11.0 * theme.density_scale()))
                    .text_color(theme.text_dim)
                    .child("Terminals this agent started"),
            );
        for row in rows {
            let id = row.id.clone();
            let selector_id = id.clone();
            let label = row
                .name
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| row.id.clone());
            let accessible_name = format!("Open terminal {}", label);
            let token = status_token(row.status.as_deref());
            // The card is a tool row in another guise: the same panel, the
            // same padding, the same 44px header row (DESIGN.md §5).
            let mut header = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(ROW_GAP))
                .min_h(px(TOUCH_TARGET))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(12.0 * theme.density_scale()))
                        .text_color(theme.text)
                        .child(label),
                );
            if let Some(token) = token {
                let color = terminal_status_color(token, &theme);
                header = header
                    .child(
                        div()
                            .debug_selector(|| "chat-terminal-badge".to_string())
                            .flex_none()
                            .text_size(px(11.0 * theme.density_scale()))
                            .text_color(color)
                            .child(token),
                    )
                    .child(
                        div()
                            .debug_selector(|| "chat-terminal-badge".to_string())
                            .flex_none()
                            .size(px(8.0))
                            .rounded_full()
                            .bg(color),
                    );
            }
            let button_id = format!("chat-terminal-card-button-{selector_id}");
            let card = div()
                .id(self.next_row_id())
                .debug_selector(move || format!("chat-terminal-card-{selector_id}"))
                .flex()
                .flex_col()
                .gap(px(SPACE_1))
                .rounded_md()
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_soft)
                .p_2()
                .child(
                    Button::new(button_id)
                        .ghost()
                        .w_full()
                        .p_0()
                        .h_auto()
                        .accessibility_label(accessible_name)
                        .child(header)
                        .on_click(cx.listener(move |_this, _, _, cx| {
                            cx.emit(ChatEvent::FocusTerminal { id: id.clone() });
                            cx.notify();
                        })),
                );
            section = section.child(card);
        }
        Some(section.into_any_element())
    }
}

/// The color a reported status paints: the sidebar's status tokens, never the
/// accent (DESIGN.md §1).
fn terminal_status_color(token: &str, theme: &Theme) -> gpui_kit::Rgba {
    match AgentStatus::from_wire(token) {
        Some(AgentStatus::Working) => theme.status_working,
        Some(AgentStatus::Done) => theme.status_done,
        Some(AgentStatus::Blocked) => theme.status_blocked,
        Some(AgentStatus::Error) => theme.indicator_blocked,
        _ => theme.indicator_unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_model::ChatPhase;
    use crate::pane_seam::test_doubles::{menu_prompt, RecordingPane, SeamCall};
    use gpui_kit::test::TestQueryExt;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::Window;
    use orion_core::engine::store::Store;
    use orion_core::runtime::PaneHandle;
    use orion_core::{Engine, FrameSink};
    use serde_json::json;

    /// The window's root view: the chat the test drives.
    struct ChatRoot {
        view: Entity<ChatView>,
    }

    impl Render for ChatRoot {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            self.view.clone()
        }
    }

    fn response(value: Value) -> ConversationResponse {
        ConversationResponse::parse(&value).expect("the wire shape parses")
    }

    #[::core::prelude::v1::test]
    fn chat_prose_size_comes_from_the_theme_design_table() {
        let theme = Theme::dark();
        assert_eq!(chat_prose_px(theme), theme.chat_prose_size());
        assert_eq!(chat_prose_px(theme), 15.0, "comfortable prose is 15px");
    }

    #[::core::prelude::v1::test]
    fn conversation_fetch_failure_is_plain_language_with_retry() {
        let message = conversation_error_message(500);
        assert_eq!(message, "Couldn't load the conversation.");
        assert!(
            !message.contains("500"),
            "a status code is not something the reader needs"
        );
        assert!(
            !message.contains("Try again"),
            "the Retry button says it; the sentence need not repeat it"
        );
    }

    #[::core::prelude::v1::test]
    fn a_pane_that_is_gone_says_so() {
        assert_eq!(
            conversation_error_message(404),
            "This pane is no longer open.",
            "a retry will not bring a closed pane back"
        );
    }

    crate::orion_test!(
        fn a_hidden_chat_does_not_reread_the_transcript(cx: &mut gpui_kit::TestAppContext) {
            use std::sync::Arc;
            use std::time::Duration;

            let engine: Arc<dyn Runtime> = Arc::new(Engine::with_store(Store::at(
                std::env::temp_dir().join(format!("orion-chat-poll-{}", std::process::id())),
            )));
            let view = cx.add_window_view(ChatView::new).0;
            let seam: Arc<dyn PaneSeam> = Arc::new(RecordingPane::new());

            cx.update(|app| {
                view.update(app, |view, cx| {
                    view.attach(Some(Arc::clone(&engine)), seam, "p1".to_string(), cx);
                });
            });
            let after_attach = cx.read(|app| view.read(app).reads());
            assert!(after_attach > 0, "attaching reads the transcript once");

            // The lens is not the one on screen. Its poll must leave the agent's
            // transcript alone: the route reads it from disk, and that read lands
            // on the UI thread.
            cx.update(|app| {
                view.update(app, |view, cx| view.set_visible(cx, false));
            });
            cx.executor().advance_clock(Duration::from_secs(3));
            cx.executor().run_until_parked();
            assert_eq!(
                cx.read(|app| view.read(app).reads()),
                after_attach,
                "a hidden lens does not read the transcript"
            );

            // A lens that comes back reads it at once: it never shows a stale turn.
            cx.update(|app| {
                view.update(app, |view, cx| view.set_visible(cx, true));
            });
            assert_eq!(
                cx.read(|app| view.read(app).reads()),
                after_attach + 1,
                "a lens that comes back reads the transcript"
            );
        }
    );

    crate::orion_test!(
        fn the_chat_shows_its_surface_turn_rows_and_error_state(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::{point, size};
            let cx = cx.add_empty_window();
            let view = cx.update(|window, app| app.new(|cx| ChatView::new(window, cx)));

            // A real transcript: a user turn and an agent turn.
            cx.draw(point(px(0.), px(0.)), size(px(900.), px(700.)), |_, cx| {
                view.update(cx, |view, _cx| {
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": [
                            { "role": "user", "ts": "2026-01-01T00:00:00Z",
                              "parts": [{ "kind": "text", "text": "hello" }] },
                            { "role": "assistant", "ts": "2026-01-01T00:00:05Z",
                              "parts": [{ "kind": "text", "text": "hi" }] },
                        ],
                    })));
                });
                view.clone().into_any_element()
            });
            assert!(
                cx.debug_bounds("chat-view").is_some(),
                "the chat surface is on screen"
            );
            assert!(
                cx.debug_bounds("chat-turn").is_some(),
                "the turns are on screen"
            );
            assert!(
                cx.debug_bounds("chat-error").is_none(),
                "a good read shows no failure"
            );

            // A failed read: a plain-language message and a Retry.
            cx.draw(point(px(0.), px(0.)), size(px(900.), px(700.)), |_, cx| {
                view.update(cx, |view, _cx| {
                    view.fail_conversation(
                        "Couldn't load the conversation. Try again.".to_string(),
                    );
                });
                view.clone().into_any_element()
            });
            assert!(
                cx.debug_bounds("chat-error").is_some(),
                "the failure is on screen"
            );
            assert!(
                cx.debug_bounds("chat-retry").is_some(),
                "a Retry is offered"
            );
        }
    );

    crate::orion_test!(
        fn the_chat_draws_markdown_in_the_quiet_slate_scale(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::{point, size};
            let cx = cx.add_empty_window();
            let view = cx.update(|window, app| app.new(|cx| ChatView::new(window, cx)));
            cx.draw(point(px(0.), px(0.)), size(px(900.), px(700.)), |_, cx| {
                view.update(cx, |view, _cx| {
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": [
                            { "role": "assistant", "ts": "2026-01-01T00:00:00Z",
                              "parts": [{ "kind": "text", "text":
                                "# Title

- one
- two

Inline `code` and [docs](https://example.com).

```
let x = 1;
```
"
                              }] },
                        ],
                    })));
                });
                view.clone().into_any_element()
            });
            assert!(
                cx.debug_bounds("chat-heading").is_some(),
                "a heading is drawn"
            );
            assert!(
                cx.debug_bounds("chat-list-item").is_some(),
                "a list item is drawn"
            );
            assert!(
                cx.debug_bounds("chat-code-block").is_some(),
                "a fenced code block is drawn"
            );
            assert!(cx.debug_bounds("chat-link").is_some(), "a link is drawn");
        }
    );

    crate::orion_test!(
        fn a_thinking_row_opens_and_closes_on_a_click(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": [
                            { "role": "assistant", "ts": "2026-01-01T00:00:00Z",
                              "parts": [{ "kind": "thinking", "text": "hmm" }] },
                        ],
                    })));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-thinking").is_some(),
                "the thinking row is drawn"
            );
            assert!(
                cx.debug_bounds("chat-thinking-body").is_none(),
                "a thinking row starts closed"
            );

            let bounds = cx.debug_bounds("chat-thinking").expect("the thinking row");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert!(
                    chat.read(app).model().is_thinking_open(0, 0),
                    "the click opened the thinking row"
                );
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-thinking-body").is_some(),
                "the thinking row shows its body"
            );

            let bounds = cx.debug_bounds("chat-thinking").expect("the thinking row");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert!(
                    !chat.read(app).model().is_thinking_open(0, 0),
                    "the second click closed the thinking row"
                );
            });
        }
    );

    crate::orion_test!(
        fn a_retry_recovers_the_conversation_without_a_restart(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.fail_conversation(
                        "Couldn't load the conversation. Try again.".to_string(),
                    );
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-error").is_some(),
                "the failure is on screen"
            );
            assert!(
                cx.debug_bounds("chat-retry").is_some(),
                "a Retry is offered"
            );

            let bounds = cx.debug_bounds("chat-retry").expect("the Retry");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert_eq!(
                    chat.read(app).model().failure(),
                    None,
                    "the Retry cleared the failure"
                );
                assert_eq!(chat.read(app).model().phase(), &ChatPhase::Loading);
            });

            // The next good answer fills the column again.
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": [
                            { "role": "user", "ts": "2026-01-01T00:00:00Z",
                              "parts": [{ "kind": "text", "text": "hello" }] },
                        ],
                    })));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-turn").is_some(),
                "the recovered transcript is on screen"
            );
        }
    );

    crate::orion_test!(
        fn scrolling_up_pins_the_view(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            // A long transcript, so the column really scrolls.
            let turns: Vec<Value> = (0..80)
                .map(|index| {
                    json!({
                        "role": "user",
                        "ts": "2026-01-01T00:00:00Z",
                        "parts": [{ "kind": "text", "text": format!("turn {index}") }],
                    })
                })
                .collect();
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": turns,
                    })));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert!(
                    chat.read(app).model().follows_bottom(),
                    "a fresh chat follows the bottom"
                );
            });

            cx.simulate_event(gpui_kit::ScrollEvent {
                position: gpui_kit::point(px(400.), px(300.)),
                // A positive wheel delta scrolls up.
                delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(120.))),
                modifiers: gpui_kit::Modifiers::none(),
                touch_phase: gpui_kit::TouchPhase::default(),
                source: gpui_kit::ScrollSource::Pointer,
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert!(
                    !chat.read(app).model().follows_bottom(),
                    "scrolling up pins the view: the transcript must not jump away"
                );
            });
        }
    );

    crate::orion_test!(
        fn jump_to_latest_appears_when_pinned_and_refollows_on_click(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            let turns: Vec<Value> = (0..80)
                .map(|index| {
                    json!({
                        "role": "user",
                        "ts": "2026-01-01T00:00:00Z",
                        "parts": [{ "kind": "text", "text": format!("turn {index}") }],
                    })
                })
                .collect();
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": turns,
                    })));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-jump-to-latest").is_none(),
                "no Jump to latest while following the bottom"
            );

            cx.simulate_event(gpui_kit::ScrollEvent {
                position: gpui_kit::point(px(400.), px(300.)),
                delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(120.))),
                modifiers: gpui_kit::Modifiers::none(),
                touch_phase: gpui_kit::TouchPhase::default(),
                source: gpui_kit::ScrollSource::Pointer,
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-jump-to-latest").is_some(),
                "scrolling up offers Jump to latest"
            );
            assert!(
                cx.update(|window, _| window.try_find_by_label("Jump to latest").is_some()),
                "the button is labelled Jump to latest"
            );

            cx.update(|window, cx| window.click("chat-jump-to-latest-button", cx));
            cx.update(|window, cx| window.render_frame(cx));
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert!(
                    chat.read(app).model().follows_bottom(),
                    "Jump to latest re-follows the bottom"
                );
            });
            assert!(
                cx.debug_bounds("chat-jump-to-latest").is_none(),
                "the button is gone once following again"
            );
        }
    );

    crate::orion_test!(
        fn the_turn_cap_note_names_how_many_turns_are_shown(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            let make_turns = |count: usize| -> Vec<Value> {
                (0..count)
                    .map(|index| {
                        json!({
                            "role": "user",
                            "ts": "2026-01-01T00:00:00Z",
                            "parts": [{ "kind": "text", "text": format!("turn {index}") }],
                        })
                    })
                    .collect()
            };
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": make_turns(MAX_RECENT_TURNS + 1),
                    })));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-turn-cap-note").is_some(),
                "above the cap a note says only the last turns are shown"
            );
            assert!(
                cx.update(|window, _| window
                    .try_find_by_label(&format!(
                        "Showing last {MAX_RECENT_TURNS} of {} turns",
                        MAX_RECENT_TURNS + 1
                    ))
                    .is_some()),
                "the note names the shown count and the total"
            );

            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": make_turns(1),
                    })));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-turn-cap-note").is_none(),
                "at or below the cap there is no cap note"
            );
        }
    );

    crate::orion_test!(
        fn the_status_bar_shows_the_badge_word_not_the_wire_word(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            let seam: Arc<dyn PaneSeam> = Arc::new(RecordingPane::new());
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, cx| {
                    view.attach(None, seam, "p1".to_string(), cx);
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": [
                            { "role": "user", "ts": "2026-01-01T00:00:00Z",
                              "parts": [{ "kind": "text", "text": "hello" }] },
                        ],
                    })));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window
                    .try_find_by_label("Transcript · 1 turns · Idle")
                    .is_some()),
                "the status bar shows the badge word for the seam status"
            );
            assert!(
                cx.update(|window, _| window
                    .try_find_by_label("Transcript · 1 turns · idle")
                    .is_none()),
                "the raw lowercase wire word is not what the status bar shows"
            );
        }
    );

    crate::orion_test!(
        fn a_chat_that_has_not_read_yet_shows_a_skeleton(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::{point, size};
            let cx = cx.add_empty_window();
            let view = cx.update(|window, app| app.new(|cx| ChatView::new(window, cx)));
            cx.draw(point(px(0.), px(0.)), size(px(900.), px(700.)), |_, _cx| {
                view.clone().into_any_element()
            });
            assert!(
                cx.debug_bounds("chat-loading").is_some(),
                "the first load shows a skeleton"
            );
            assert!(
                cx.debug_bounds("chat-empty").is_none(),
                "a chat that has not read yet is not empty"
            );
            assert!(
                cx.debug_bounds("chat-turn").is_none(),
                "a chat that has not read yet has no turns"
            );
        }
    );

    /// A transcript with one tool call, as the tool card reads it.
    fn tool_turn(input: &str, output: &str, error: bool) -> Value {
        json!({
            "source": "claude-transcript",
            "turns": [
                { "role": "assistant", "ts": "2026-01-01T00:00:00Z",
                  "parts": [
                    { "kind": "tool", "name": "Bash", "summary": "run a command",
                      "input": input, "output": output, "error": error },
                  ],
                },
            ],
        })
    }

    crate::orion_test!(
        fn a_tool_call_is_a_row_with_its_work_inside(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(tool_turn(
                        "{\"command\":\"ls\"}",
                        "src\nCargo.toml\n",
                        false,
                    )));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-tool").is_some(),
                "the tool row is drawn"
            );
            assert!(
                cx.debug_bounds("chat-tool-header").is_some(),
                "the row has a header"
            );
            assert!(
                cx.debug_bounds("chat-tool-output").is_some(),
                "a tool's work starts open"
            );
        }
    );

    crate::orion_test!(
        fn a_tool_row_names_its_tool_and_its_state(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(tool_turn(
                        "{\"command\":\"ls\"}",
                        "src\n",
                        false,
                    )));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-tool-header").is_some(),
                "the row has a header"
            );
            // The header says how the call ended, and the body names the tool.
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                let card = part_card(&ChatPart::Tool(crate::chat_entities::ToolPart {
                    name: "Bash".to_string(),
                    summary: "Bash: ls".to_string(),
                    input: "{}".to_string(),
                    output: "src\n".to_string(),
                    error: false,
                    arguments_omitted: false,
                    skill: None,
                    output_ref: None,
                    output_size: None,
                    images: Vec::new(),
                }));
                let PartCard::Tool(card) = card else {
                    panic!("a tool call is a tool card");
                };
                assert_eq!(card.status, ToolStatus::Done);
                assert_eq!(card.status.as_word(), "Done");
                assert_eq!(card.name, "Bash", "the body names the tool");
                let _ = chat;
            });
        }
    );

    crate::orion_test!(
        fn a_tool_row_folds_away_on_a_click(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(tool_turn(
                        "{\"command\":\"ls\"}",
                        "src\n",
                        false,
                    )));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            let before = cx.debug_bounds("chat-tool").expect("the tool row");
            let bounds = cx
                .debug_bounds("chat-tool-header")
                .expect("the tool row's header");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.update(|window, cx| window.render_frame(cx));
            let after = cx.debug_bounds("chat-tool").expect("the tool row");
            assert!(
                after.size.height < before.size.height,
                "the click folded the work away: {before:?} then {after:?}"
            );
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert!(
                    !chat.read(app).model().is_tool_open(0, 0),
                    "the row's state is the model's"
                );
            });
        }
    );

    crate::orion_test!(
        fn a_failed_tool_call_says_so_and_stays(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(tool_turn("{}", "boom", true)));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-tool").is_some(),
                "a failed tool call does not disappear"
            );
            assert!(
                cx.debug_bounds("chat-tool-output").is_some(),
                "and it keeps what it said"
            );
        }
    );

    crate::orion_test!(
        fn an_edit_shows_its_diff(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            let input = json!({
                "file_path": "C:/work/src/main.rs",
                "old_string": "one\ntwo\n",
                "new_string": "one\nthree\n",
            })
            .to_string();
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(tool_turn(&input, "updated", false)));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-diff").is_some(),
                "the edit shows its diff"
            );
        }
    );

    crate::orion_test!(
        fn a_file_path_in_a_tool_card_is_a_control(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let collected = events.clone();
            // The subscription must outlive the test, or the events go nowhere.
            let subscription = cx.update(|_window, app| {
                app.subscribe(
                    &root.read(app).view.clone(),
                    move |_entity, event: &ChatEvent, _cx| {
                        collected.borrow_mut().push(event.clone());
                    },
                )
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(tool_turn(
                        "{\"file_path\":\"C:/work/src/main.rs\"}",
                        "wrote C:/work/src/main.rs",
                        false,
                    )));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-file-path").is_some(),
                "the path is its own control"
            );

            let bounds = cx.debug_bounds("chat-file-path").expect("the path");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            assert!(
                events
                    .borrow()
                    .contains(&ChatEvent::OpenFile("C:/work/src/main.rs".to_string())),
                "the click asked for the file: {:?}",
                events.borrow()
            );
            drop(subscription);
        }
    );

    #[::core::prelude::v1::test]
    fn worked_line_measures_from_the_pane_start_and_says_so_plainly_when_there_is_none() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:04Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let started = (now - chrono::Duration::seconds(4)).to_rfc3339();
        assert_eq!(
            worked_line(Some(&started), now),
            "Worked for 4s",
            "the pane's start four seconds back reads four seconds of work"
        );
        assert_eq!(
            worked_line(None, now),
            "Work time unavailable",
            "a pane with no reported start never guesses a duration"
        );
        assert_eq!(
            worked_line(Some("not-a-time"), now),
            "Work time unavailable",
            "a malformed start never becomes a guessed duration"
        );
    }

    crate::orion_test!(
        fn an_agent_turn_shows_the_time_it_worked_and_its_tool_rows(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    // A pinned clock four seconds after the pane's start.
                    let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:04Z")
                        .unwrap()
                        .with_timezone(&chrono::Utc);
                    view.set_now(now);
                    view.set_started_at(Some("2026-01-01T00:00:00Z".to_string()));
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": [
                            { "role": "user", "ts": "2026-01-01T00:00:00Z",
                              "parts": [{ "kind": "text", "text": "read the file" }] },
                            { "role": "assistant", "ts": "2026-01-01T00:00:02Z",
                              "parts": [
                                { "kind": "tool", "name": "Read",
                                  "summary": "Read: C:/work/src/main.rs",
                                  "input": "{\"file_path\":\"C:/work/src/main.rs\"}",
                                  "output": "fn main() {}", "error": false },
                              ],
                            },
                        ],
                    })));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window.try_find_by_label("Worked for 4s"))
                    .is_some(),
                "the agent's newest turn names the time it has worked"
            );
            assert!(
                cx.update(|window, _| window.try_find_by_label("Read"))
                    .is_some(),
                "a tool row keeps its Read-style label"
            );
        }
    );

    crate::orion_test!(
        fn an_agent_turn_without_a_start_time_says_the_time_is_unavailable(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    // No reported start: the duration line says so plainly.
                    view.set_started_at(None);
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": [
                            { "role": "assistant", "ts": "2026-01-01T00:00:02Z",
                              "parts": [{ "kind": "text", "text": "done" }] },
                        ],
                    })));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.update(|window, _| window.try_find_by_label("Work time unavailable"))
                    .is_some(),
                "a pane without a start time shows the plain-language state, not a guess"
            );
            assert!(
                cx.update(|window, _| window.try_find_by_label("Worked for 0s"))
                    .is_none(),
                "no duration is guessed when the start time is absent"
            );
        }
    );

    crate::orion_test!(
        fn a_read_tool_output_beyond_the_bound_still_clips_through_clipped_output(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let oversized =
                "fn main() {}".to_string() + &"x".repeat(crate::tool_card::MAX_TOOL_CHARS);
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": [
                            { "role": "assistant", "ts": "2026-01-01T00:00:02Z",
                              "parts": [
                                { "kind": "tool", "name": "Read",
                                  "summary": "Read: C:/work/src/main.rs",
                                  "input": "{\"file_path\":\"C:/work/src/main.rs\"}",
                                  "output": oversized, "error": false },
                              ],
                            },
                        ],
                    })));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-tool").is_some(),
                "the tool row is drawn"
            );
            assert!(
                cx.debug_bounds("chat-terminal-path").is_some(),
                "the oversized output still points at the Terminal Lens through clipped_output"
            );
        }
    );

    crate::orion_test!(
        fn output_beyond_the_bound_points_at_the_terminal(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let collected = events.clone();
            // The subscription must outlive the test, or the events go nowhere.
            let subscription = cx.update(|_window, app| {
                app.subscribe(
                    &root.read(app).view.clone(),
                    move |_entity, event: &ChatEvent, _cx| {
                        collected.borrow_mut().push(event.clone());
                    },
                )
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.apply_conversation(response(tool_turn(
                        "{}",
                        &"x".repeat(crate::tool_card::MAX_TOOL_CHARS + 100),
                        false,
                    )));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
            assert!(
                cx.debug_bounds("chat-terminal-path").is_some(),
                "the cut output points at the Terminal Lens"
            );

            let bounds = cx.debug_bounds("chat-terminal-path").expect("the path");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            assert!(
                events.borrow().contains(&ChatEvent::ShowTerminal),
                "the click asked for the Terminal Lens: {:?}",
                events.borrow()
            );
            drop(subscription);
        }
    );

    crate::orion_test!(
        fn an_empty_transcript_shows_the_empty_state_not_the_grid(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            use gpui_kit::{point, size};
            let cx = cx.add_empty_window();
            let view = cx.update(|window, app| app.new(|cx| ChatView::new(window, cx)));
            cx.draw(point(px(0.), px(0.)), size(px(900.), px(700.)), |_, cx| {
                view.update(cx, |view, _cx| {
                    // The Engine answers "scrollback" with no turns when the agent
                    // keeps no transcript: the chat must not show the terminal's
                    // own text as a turn.
                    view.apply_conversation(response(json!({
                        "source": "scrollback",
                        "turns": [],
                    })));
                });
                view.clone().into_any_element()
            });
            assert!(
                cx.debug_bounds("chat-empty").is_some(),
                "an empty transcript shows the empty state"
            );
            assert!(
                cx.debug_bounds("chat-turn").is_none(),
                "an empty transcript shows no turns"
            );
        }
    );

    crate::orion_test!(
        fn a_failed_read_shows_the_failure_and_a_retry(cx: &mut gpui_kit::TestAppContext) {
            let cx = cx.add_empty_window();
            let view = cx.update(|window, app| app.new(|cx| ChatView::new(window, cx)));
            cx.update(|_window, app| {
                view.update(app, |view, _cx| {
                    view.fail_conversation(
                        "Couldn't load the conversation. Try again.".to_string(),
                    );
                });
                assert_eq!(
                    view.read(app).model().failure(),
                    Some("Couldn't load the conversation. Try again.")
                );
                assert!(view.read(app).model().phase().is_failed());
            });
        }
    );

    crate::orion_test!(
        fn a_retry_clears_the_failure(cx: &mut gpui_kit::TestAppContext) {
            let cx = cx.add_empty_window();
            let view = cx.update(|window, app| app.new(|cx| ChatView::new(window, cx)));
            cx.update(|_window, app| {
                view.update(app, |view, cx| {
                    view.fail_conversation(
                        "Couldn't load the conversation. Try again.".to_string(),
                    );
                    view.retry(cx);
                });
                assert_eq!(view.read(app).model().failure(), None);
                assert_eq!(view.read(app).model().phase(), &ChatPhase::Loading);
            });
        }
    );

    /// Give the chat an agent to talk to.
    fn attach_agent(
        cx: &mut gpui_kit::VisualTestContext,
        root: &Entity<ChatRoot>,
        seam: Arc<RecordingPane>,
    ) {
        cx.update(|_window, app| {
            let chat = root.read(app).view.clone();
            chat.update(app, |view, cx| {
                let seam: Arc<dyn PaneSeam> = seam;
                view.attach(None, seam, "p1".to_string(), cx);
            });
        });
    }

    crate::orion_test!(
        fn the_composer_sends_the_message_to_the_agent(cx: &mut gpui_kit::TestAppContext) {
            let seam = Arc::new(RecordingPane::new());
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            attach_agent(cx, &root, seam.clone());
            cx.update(|window, cx| window.render_frame(cx));

            // The box has the focus, so what the reader types lands in it.
            cx.simulate_input("hello");
            cx.simulate_keystrokes("enter");

            assert_eq!(
                seam.submitted(),
                vec!["hello".to_string()],
                "the agent has the message"
            );
        }
    );

    crate::orion_test!(
        fn an_empty_draft_cannot_be_sent(cx: &mut gpui_kit::TestAppContext) {
            let seam = Arc::new(RecordingPane::new());
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            attach_agent(cx, &root, seam.clone());
            cx.update(|window, cx| window.render_frame(cx));

            let bounds = cx.debug_bounds("composer-send").expect("the send control");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());

            assert!(
                seam.submitted().is_empty(),
                "an empty draft is not a message"
            );
        }
    );

    crate::orion_test!(
        fn a_send_on_its_way_is_visible(cx: &mut gpui_kit::TestAppContext) {
            let seam = Arc::new(RecordingPane::new());
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            attach_agent(cx, &root, seam.clone());
            cx.update(|window, cx| window.render_frame(cx));

            cx.simulate_input("hello");
            // The keystroke is dispatched without letting the background executor
            // run, so the message is caught on its way.
            cx.update(|window, app| {
                window.dispatch_keystroke(gpui_kit::Keystroke::parse("enter").unwrap(), app);
            });
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.debug_bounds("composer-pending").is_some(),
                "the box says the message is on its way"
            );
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert!(
                    chat.read(app)
                        .composer()
                        .read(app)
                        .model()
                        .state()
                        .is_pending(),
                    "the send is still on its way"
                );
            });

            // The executor runs the send through: the box settles.
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert!(
                    !chat
                        .read(app)
                        .composer()
                        .read(app)
                        .model()
                        .state()
                        .is_pending(),
                    "the agent has the message"
                );
            });
            assert_eq!(seam.submitted(), vec!["hello".to_string()]);
        }
    );

    crate::orion_test!(
        fn a_failed_send_offers_a_retry(cx: &mut gpui_kit::TestAppContext) {
            let seam = Arc::new(RecordingPane::new());
            seam.fail_with("pty closed");
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            attach_agent(cx, &root, seam.clone());
            cx.update(|window, cx| window.render_frame(cx));

            cx.simulate_input("hello");
            cx.simulate_keystrokes("enter");
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.debug_bounds("composer-failed").is_some(),
                "the failure is on screen"
            );
            assert_eq!(seam.submitted(), vec!["hello".to_string()]);

            let bounds = cx.debug_bounds("composer-retry").expect("the retry");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();

            assert_eq!(
                seam.submitted(),
                vec!["hello".to_string(), "hello".to_string()],
                "the retry sends the same words"
            );
        }
    );

    #[::core::prelude::v1::test]
    fn an_answered_menu_is_the_same_question_only_for_a_moment() {
        let now = Instant::now();
        let answered = ("p1".to_string(), now - Duration::from_secs(1));
        assert!(
            answered_menu_still_shows(Some(&answered), "p1", now),
            "the agent's screen may still show the menu for a moment"
        );
        assert!(
            !answered_menu_still_shows(Some(&answered), "p2", now),
            "another question is another question"
        );
        let old = ("p1".to_string(), now - Duration::from_secs(60));
        assert!(
            !answered_menu_still_shows(Some(&old), "p1", now),
            "after the grace the same menu is a new question"
        );
        assert!(!answered_menu_still_shows(None, "p1", now));
    }

    crate::orion_test!(
        fn a_click_in_the_box_gives_it_the_focus(cx: &mut gpui_kit::TestAppContext) {
            let seam = Arc::new(RecordingPane::new());
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            attach_agent(cx, &root, seam.clone());
            cx.update(|window, cx| window.render_frame(cx));

            let bounds = cx.debug_bounds("composer-input").expect("the box");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());

            cx.update(|window, app| {
                let chat = root.read(app).view.clone();
                let composer = chat.read(app).composer_focus(app);
                assert!(composer.is_focused(window), "the box took the focus");
            });
        }
    );

    crate::orion_test!(
        fn a_send_that_arrives_late_leaves_the_new_pane_alone(cx: &mut gpui_kit::TestAppContext) {
            let seam = Arc::new(RecordingPane::new());
            seam.fail_with("pty closed");
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            attach_agent(cx, &root, seam.clone());
            cx.update(|window, cx| window.render_frame(cx));

            cx.simulate_input("for the first agent");
            // The keystroke goes out without letting the background executor run:
            // the message is on its way.
            cx.update(|window, app| {
                window.dispatch_keystroke(gpui_kit::Keystroke::parse("enter").unwrap(), app);
            });

            // Another pane takes the box while the message is on its way.
            let other = Arc::new(RecordingPane::new());
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, cx| {
                    let seam: Arc<dyn PaneSeam> = other;
                    view.attach(None, seam, "p2".to_string(), cx);
                });
            });

            // The first agent answers: the second pane must not hear about it.
            cx.run_until_parked();
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                let composer = chat.read(app).composer();
                assert_eq!(
                    composer.read(app).model().failure(),
                    None,
                    "the old pane's failure is not shown in the new pane"
                );
            });
            assert_eq!(seam.submitted(), vec!["for the first agent".to_string()]);
        }
    );

    crate::orion_test!(
        fn the_reader_pastes_what_they_copied(cx: &mut gpui_kit::TestAppContext) {
            let seam = Arc::new(RecordingPane::new());
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            attach_agent(cx, &root, seam.clone());
            cx.update(|window, cx| window.render_frame(cx));

            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                "pasted words".to_string(),
            ));
            cx.simulate_keystrokes("ctrl-v");

            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert_eq!(
                    chat.read(app).composer().read(app).model().draft(),
                    "pasted words"
                );
            });
        }
    );

    crate::orion_test!(
        fn the_stop_control_interrupts_the_running_agent(cx: &mut gpui_kit::TestAppContext) {
            let seam = Arc::new(RecordingPane::new());
            seam.set_working(true);
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            attach_agent(cx, &root, seam.clone());
            cx.update(|window, cx| window.render_frame(cx));

            let bounds = cx.debug_bounds("composer-stop").expect("the stop control");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
            cx.run_until_parked();

            assert_eq!(
                seam.calls(),
                vec![SeamCall::Stop],
                "the agent's turn was interrupted"
            );
        }
    );

    crate::orion_test!(
        fn a_prompt_card_blocks_the_conversation_until_it_is_answered(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let seam = Arc::new(RecordingPane::new());
            seam.show_prompt(menu_prompt());
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            attach_agent(cx, &root, seam.clone());
            cx.update(|window, cx| window.render_frame(cx));

            // The card is on screen with the agent's question and its options.
            assert!(
                cx.debug_bounds("prompt-card").is_some(),
                "the card is on screen"
            );
            assert!(cx.debug_bounds("prompt-question").is_some());
            assert!(cx.debug_bounds("prompt-option-0").is_some());
            assert!(cx.debug_bounds("prompt-option-1").is_some());

            // The composer says why it is not taking messages.
            assert!(cx.debug_bounds("chat-composer").is_some());
            assert!(
                cx.debug_bounds("composer-blocked").is_some(),
                "the composer says the question comes first"
            );

            // The card took the focus: the agent is waiting for an answer.
            cx.update(|window, app| {
                let chat = root.read(app).view.clone();
                let card = chat
                    .read(app)
                    .prompt_card_focus(app)
                    .expect("the card has a focus handle");
                assert!(card.is_focused(window), "the card took the focus");
                assert!(
                    chat.read(app).composer().read(app).is_blocked(),
                    "the composer waits for the answer"
                );
            });

            // The card has the focus, so typing answers the menu rather than
            // starting a new message.
            cx.simulate_keystrokes("2");
            assert_eq!(
                seam.calls(),
                vec![SeamCall::Answer("p1".to_string(), 1)],
                "the keyboard picked the second option"
            );
            assert!(
                seam.submitted().is_empty(),
                "the card blocks the conversation"
            );

            // The answer went out: the card is gone, and the composer takes over.
            cx.update(|window, cx| window.render_frame(cx));
            cx.update(|window, app| {
                let chat = root.read(app).view.clone();
                assert!(!chat.read(app).has_prompt_card(), "the card is gone");
                assert!(
                    !chat.read(app).composer().read(app).is_blocked(),
                    "the composer is live again"
                );
                let composer = chat.read(app).composer_focus(app);
                assert!(
                    composer.is_focused(window),
                    "the composer took the focus back"
                );
            });

            // The reader's box is live again: the message goes to the agent.
            cx.simulate_input("thanks");
            cx.simulate_keystrokes("enter");
            assert_eq!(
                seam.submitted(),
                vec!["thanks".to_string()],
                "the composer sends once the card is answered"
            );
        }
    );

    crate::orion_test!(
        fn an_answered_card_does_not_come_back(cx: &mut gpui_kit::TestAppContext) {
            let seam = Arc::new(RecordingPane::new());
            seam.show_prompt(menu_prompt());
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            attach_agent(cx, &root, seam.clone());
            cx.update(|window, cx| window.render_frame(cx));

            cx.simulate_keystrokes("1");
            assert_eq!(
                seam.calls(),
                vec![SeamCall::Answer("p1".to_string(), 0)],
                "the keyboard picked the first option"
            );

            // The agent's screen still shows the menu for a moment: the card must
            // not come back and block the composer again.
            seam.show_prompt(menu_prompt());
            cx.update(|window, cx| window.render_frame(cx));
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert!(
                    !chat.read(app).has_prompt_card(),
                    "the answered card stays gone"
                );
                assert!(
                    !chat.read(app).composer().read(app).is_blocked(),
                    "the composer is not blocked by a menu that was answered"
                );
            });
        }
    );

    crate::orion_test!(
        fn a_draft_does_not_cross_panes(cx: &mut gpui_kit::TestAppContext) {
            let seam = Arc::new(RecordingPane::new());
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            attach_agent(cx, &root, seam.clone());
            cx.update(|window, cx| window.render_frame(cx));

            cx.simulate_input("for the first agent");
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert_eq!(
                    chat.read(app).composer().read(app).model().draft(),
                    "for the first agent"
                );
            });

            // Another pane: its own words, not the first agent's.
            let other = Arc::new(RecordingPane::new());
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, cx| {
                    let seam: Arc<dyn PaneSeam> = other;
                    view.attach(None, seam, "p2".to_string(), cx);
                });
            });

            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert_eq!(
                    chat.read(app).composer().read(app).model().draft(),
                    "",
                    "the draft belonged to the old agent"
                );
            });
        }
    );

    crate::orion_test!(
        fn a_prompt_card_is_answered_with_the_pointer(cx: &mut gpui_kit::TestAppContext) {
            let seam = Arc::new(RecordingPane::new());
            seam.show_prompt(menu_prompt());
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            attach_agent(cx, &root, seam.clone());
            cx.update(|window, cx| window.render_frame(cx));

            let bounds = cx
                .debug_bounds("prompt-option-1")
                .expect("the second option");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());

            assert_eq!(
                seam.calls(),
                vec![SeamCall::Answer("p1".to_string(), 1)],
                "the pointer chose the second option"
            );
        }
    );

    crate::orion_test!(
        fn a_read_only_chat_shows_tool_rows_but_no_composer(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, _cx| {
                    view.set_read_only(true);
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": [
                            { "role": "assistant", "ts": "2026-01-01T00:00:02Z",
                              "parts": [
                                { "kind": "tool", "name": "Read",
                                  "summary": "Read: C:/work/src/main.rs",
                                  "input": "{\"file_path\":\"C:/work/src/main.rs\"}",
                                  "output": "fn main() {}", "error": false },
                              ],
                            },
                        ],
                    })));
                });
            });
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.update(|window, _| window.try_find_by_label("Read"))
                    .is_some(),
                "a transcript column still renders tool rows"
            );
            assert!(
                cx.debug_bounds("chat-composer").is_none(),
                "a transcript column has no composer id"
            );
            assert!(
                cx.update(|window, _| window.try_find("composer-affordance-mention"))
                    .is_none(),
                "a transcript column has no composer controls"
            );
            assert!(
                cx.debug_bounds("composer-stop").is_none(),
                "a transcript column has no stop control"
            );
        }
    );

    crate::orion_test!(
        fn a_writable_chat_keeps_its_composer_and_stop_control(cx: &mut gpui_kit::TestAppContext) {
            let seam = Arc::new(RecordingPane::new());
            seam.set_working(true);
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            attach_agent(cx, &root, seam.clone());
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.debug_bounds("chat-composer").is_some(),
                "the center chat keeps its composer"
            );
            assert!(
                cx.update(|window, _| window.try_find("composer-affordance-mention"))
                    .is_some(),
                "the center chat keeps its composer controls"
            );
            assert!(
                cx.debug_bounds("composer-stop").is_some(),
                "the center chat keeps its stop control"
            );
        }
    );

    crate::orion_test!(
        fn a_read_only_chat_shows_the_plain_language_failure_on_a_500(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let runtime: Arc<dyn Runtime> = Arc::new(FakeRuntime {
                terminals: json!({ "terminals": [] }),
                conversation_status: 500,
                model: Value::Null,
            });
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, cx| {
                    view.set_read_only(true);
                    let seam: Arc<dyn PaneSeam> = Arc::new(RecordingPane::new());
                    view.attach(Some(Arc::clone(&runtime)), seam, "p1".to_string(), cx);
                });
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.debug_bounds("chat-error").is_some(),
                "a failed read shows its failure state"
            );
            assert!(
                cx.debug_bounds("chat-retry").is_some(),
                "a failed read still offers a Retry"
            );
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                assert_eq!(
                    chat.read(app).model().failure(),
                    Some("Couldn't load the conversation."),
                    "a 500 is a plain-language failure, not a status code"
                );
            });
            assert!(
                cx.debug_bounds("chat-composer").is_none(),
                "the failure does not bring back a composer in transcript mode"
            );
        }
    );

    /// A runtime that answers the conversation route and the terminal list.
    ///
    /// The chat asks the runtime it already holds, so a fake that answers
    /// those two questions is enough to bring the cards on screen.
    struct FakeRuntime {
        terminals: Value,
        conversation_status: u16,
        model: Value,
    }

    impl Runtime for FakeRuntime {
        fn identity(&self) -> Value {
            json!({ "version": "0.0.0", "protocol": 1 })
        }

        fn http(&self, _method: &str, path: &str, _body: &Value) -> (u16, Value) {
            if path.starts_with("/api/pane/conversation") {
                if self.conversation_status != 200 {
                    return (self.conversation_status, Value::Null);
                }
                return (200, json!({ "source": "claude-transcript", "turns": [] }));
            }
            if path.starts_with("/api/pane/model") {
                return (200, self.model.clone());
            }
            (200, Value::Null)
        }

        fn pane_by_id(&self, _pane_id: &str) -> Option<Arc<dyn PaneHandle>> {
            None
        }

        fn connect(&self, _sink: FrameSink) -> String {
            "conn-fake".to_string()
        }

        fn send_to(&self, _connection: &str, _frame: Value) {}

        fn disconnect(&self, _connection: &str) {}

        fn dispatch_from(
            &self,
            _connection: Option<&str>,
            request: &Value,
        ) -> Result<Option<Value>, String> {
            if request.get("type").and_then(Value::as_str) == Some("terminal-list") {
                return Ok(Some(self.terminals.clone()));
            }
            Ok(None)
        }

        fn snapshot_value(&self) -> Value {
            Value::Null
        }

        fn restore(&self) {}
    }

    crate::orion_test!(
        fn a_terminal_the_agent_started_is_a_card_the_reader_can_click(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            let runtime: Arc<dyn Runtime> = Arc::new(FakeRuntime {
                terminals: json!({
                    "terminals": [
                        { "id": "00000002", "name": "build", "parent_id": "p1",
                          "program": "omp", "status": "working" },
                        { "id": "00000003", "name": "someone else's", "parent_id": "p2",
                          "program": "omp", "status": "working" },
                    ],
                }),
                conversation_status: 200,
                model: Value::Null,
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, cx| {
                    let seam: Arc<dyn PaneSeam> = Arc::new(RecordingPane::new());
                    view.attach(Some(Arc::clone(&runtime)), seam, "p1".to_string(), cx);
                });
            });
            // `attach` fetches the terminal list on the background executor;
            // let that answer land before asking the frame for the card.
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));

            assert!(
                cx.debug_bounds("chat-terminal-card-00000002").is_some(),
                "the terminal this agent started is a card"
            );
            assert!(
                cx.debug_bounds("chat-terminal-card-00000003").is_none(),
                "a terminal another pane started is not this pane's card"
            );

            let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let collected = events.clone();
            // The subscription must outlive the test, or the events go nowhere.
            let subscription = cx.update(|_window, app| {
                app.subscribe(
                    &root.read(app).view.clone(),
                    move |_entity, event: &ChatEvent, _cx| {
                        collected.borrow_mut().push(event.clone());
                    },
                )
            });
            let bounds = cx
                .debug_bounds("chat-terminal-card-00000002")
                .expect("the card");
            cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());

            assert!(
                events.borrow().contains(&ChatEvent::FocusTerminal {
                    id: "00000002".to_string()
                }),
                "the click asked for that terminal: {:?}",
                events.borrow()
            );
            drop(subscription);
        }
    );

    crate::orion_test!(
        fn a_terminal_that_has_not_reported_shows_no_badge(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            let runtime: Arc<dyn Runtime> = Arc::new(FakeRuntime {
                terminals: json!({
                    "terminals": [
                        { "id": "00000002", "name": "build", "parent_id": "p1",
                          "program": "omp" },
                    ],
                }),
                conversation_status: 200,
                model: Value::Null,
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, cx| {
                    let seam: Arc<dyn PaneSeam> = Arc::new(RecordingPane::new());
                    view.attach(Some(Arc::clone(&runtime)), seam, "p1".to_string(), cx);
                });
            });
            // The terminal list arrives on the background executor after attach.
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));

            let _card = cx
                .debug_bounds("chat-terminal-card-00000002")
                .expect("the card is drawn");
            assert!(
                cx.debug_bounds("chat-terminal-badge").is_none(),
                "a terminal that has not reported wears no badge"
            );
        }
    );

    crate::orion_test!(
        fn the_composer_picker_learns_the_pane_models(cx: &mut gpui_kit::TestAppContext) {
            let (root, cx) = cx.add_window_view(|window, cx| ChatRoot {
                view: cx.new(|cx| ChatView::new(window, cx)),
            });
            let runtime: Arc<dyn Runtime> = Arc::new(FakeRuntime {
                terminals: json!({ "terminals": [] }),
                conversation_status: 200,
                model: json!({
                    "pane_id": "p1",
                    "provider": "claude",
                    "current": "sonnet",
                    "switch": "in_place",
                    "models": [
                        { "id": "sonnet", "label": "Sonnet", "default": true },
                        { "id": "opus", "label": "Opus", "default": false },
                    ],
                }),
            });
            cx.update(|_window, app| {
                let chat = root.read(app).view.clone();
                chat.update(app, |view, cx| {
                    let seam: Arc<dyn PaneSeam> = Arc::new(RecordingPane::new());
                    view.attach(Some(Arc::clone(&runtime)), seam, "p1".to_string(), cx);
                });
            });
            // The model list is fetched off the frame thread; let it land.
            cx.run_until_parked();

            cx.read(|app| {
                let composer = root.read(app).view.read(app).composer();
                let model = composer.read(app).model();
                assert_eq!(
                    model
                        .model_options()
                        .iter()
                        .map(|option| option.id.as_str())
                        .collect::<Vec<_>>(),
                    vec!["sonnet", "opus"],
                    "the picker lists the provider's models"
                );
                assert_eq!(
                    model.model_label(),
                    "sonnet",
                    "the pane's current choice is selected"
                );
                assert_eq!(
                    model.model_switch(),
                    "in_place",
                    "the switch mode comes with the list"
                );
            });
        }
    );

    crate::orion_test!(
        fn a_stale_model_answer_does_not_change_the_picker(cx: &mut gpui_kit::TestAppContext) {
            let view = cx.add_window_view(ChatView::new).0;
            cx.update(|app| {
                view.update(app, |view, cx| {
                    // A newer model query has already gone out; the answer to
                    // the older one must not overwrite it.
                    view.model_refresh_generation = 2;
                    view.apply_model_options(
                        200,
                        json!({
                            "current": "opus",
                            "switch": "in_place",
                            "models": [
                                { "id": "opus", "label": "Opus", "default": false },
                            ],
                        }),
                        1,
                        cx,
                    );
                });
            });

            let options = cx.read(|app| {
                view.read(app)
                    .composer()
                    .read(app)
                    .model()
                    .model_options()
                    .len()
            });
            assert_eq!(options, 0, "a stale answer never reaches the picker");
        }
    );

    #[::core::prelude::v1::test]
    fn the_mention_and_command_routes_become_picker_options() {
        let mentions = json!({
            "mentions": [
                {"kind": "file", "label": "main.rs", "path": "src/main.rs", "detail": "src"},
                {"kind": "thread", "label": "fix login", "id": "th-1", "detail": "orion"}
            ]
        });
        let parsed = parse_mentions(&mentions);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].kind, "file");
        assert_eq!(parsed[0].path.as_deref(), Some("src/main.rs"));
        assert_eq!(parsed[1].id.as_deref(), Some("th-1"));
        assert!(parse_mentions(&json!({})).is_empty());

        let commands = json!({
            "commands": [
                {"name": "clear", "description": "Start a new session", "action": "insert"},
                {"name": "model", "description": "Pick a model", "action": "pick_model"}
            ]
        });
        let parsed = parse_commands(&commands);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[1].action, "pick_model");
        assert!(parse_commands(&json!({})).is_empty());
    }

    #[::core::prelude::v1::test]
    fn the_access_route_becomes_a_picker_and_a_place_to_land() {
        let answer = json!({
            "mode": "auto-accept",
            "label": "Auto-accept edits",
            "applies": "next_launch",
            "modes": [
                {"id": "supervised", "label": "Supervised", "detail": "Asks first."},
                {"id": "auto-accept", "label": "Auto-accept edits", "detail": "Edits only."}
            ]
        });
        let (options, mode, label, applies) = parse_access_answer(&answer);
        assert_eq!(options.len(), 2);
        assert_eq!(options[1].id, "auto-accept");
        assert_eq!(options[1].detail, "Edits only.");
        assert_eq!(mode, "auto-accept");
        assert_eq!(label, "Auto-accept edits");
        assert_eq!(applies, "next_launch");

        // A pane with no answer yet offers nothing and promises nothing.
        let (options, mode, applies) = {
            let (options, mode, _, applies) = parse_access_answer(&Value::Null);
            (options, mode, applies)
        };
        assert!(options.is_empty());
        assert_eq!(mode, "");
        assert_eq!(applies, "now");
    }
}
