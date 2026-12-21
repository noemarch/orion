use super::markdown::MarkdownCache;
use super::parsers::{
    conversation_error_message, fetch_pane_facts, parse_access_answer, parse_commands,
    parse_error_message, parse_mentions, parse_model_answer,
};
use super::{answered_menu_still_shows, ChatView, FocusWanted, NoAgent};

use crate::chat_entities::{ChatPrompt, ChatRole, ConversationResponse, QueueResponse};
use crate::chat_model::ChatModel;
use crate::composer::{Composer, ComposerEvent};
use crate::pane_seam::PaneSeam;
use crate::prompt_card::{answer_hint, PromptCard, PromptCardEvent};
use chrono::{DateTime, Utc};
use gpui_kit::*;
use gpui_kit::{App, Context, Entity, FocusHandle, ScrollHandle, Window};
use orion_core::runtime::Runtime;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::{Duration, Instant};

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

    pub(super) fn next_row_id(&self) -> usize {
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
    pub(super) fn now(&self) -> DateTime<Utc> {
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
    pub(super) fn apply_model_options(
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
                        // The choice landed: the refusal line has nothing
                        // left to say.
                        composer.set_picker_error(None);
                        cx.notify();
                    });
                } else {
                    // The pane refused: one sentence beside the picker, and
                    // the picker stays on the model that actually runs.
                    view.composer.update(cx, |composer, cx| {
                        composer.set_picker_error(Some(
                            "Couldn’t switch the model. Try again.".to_string(),
                        ));
                        cx.notify();
                    });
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
                        // The choice landed: the refusal line has nothing
                        // left to say.
                        composer.set_picker_error(None);
                        cx.notify();
                    });
                } else {
                    // The pane refused: one sentence beside the picker, and
                    // the picker stays on the mode that actually runs.
                    view.composer.update(cx, |composer, cx| {
                        composer.set_picker_error(Some(
                            "Couldn’t change permissions. Try again.".to_string(),
                        ));
                        cx.notify();
                    });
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
    pub(super) fn agent_label(&self) -> String {
        self.agent_name
            .clone()
            .or_else(|| self.seam.as_ref().map(|seam| seam.agent_label()))
            .unwrap_or_else(|| "Agent".to_string())
    }

    /// The agent's menu, if it is showing one.
    ///
    /// The card blocks the conversation while it waits: it takes the focus when
    /// it appears, and the composer takes the focus back when it goes.
    pub(super) fn sync_prompt_card(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Entity<PromptCard>> {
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
