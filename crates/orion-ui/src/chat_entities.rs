//! Typed wire structs for the chat lens (P2).
//!
//! The frozen wire contract is `shared/protocol.ts`: `ConversationResponse` with
//! `source`, `history_id?`, `turns: [{role, ts, end_ts?, parts}]`, and parts tagged
//! by `kind` (`text`/`thinking`/`tool`/`compact`/`notice`/`task_result`/`skill`/`image`).
//! These structs parse that wire shape with serde and are the only place the chat
//! view learns the JSON layout. Unknown future fields are ignored; unknown `kind`s
//! deserialize the raw `Value` into [`ChatPart::Unknown`] so a newer server never
//! blanks a turn.

use crate::terminal_tree::{terminal_rows, TerminalRow};
use orion_core::engine::composer::{Attachment, QueuedMessage, SentMessage};
use serde::Deserialize;
use serde_json::Value;

/// `GET /api/pane/conversation` wire shape (subset the chat lens draws).
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ConversationResponse {
    pub source: String,
    #[serde(default)]
    pub history_id: Option<String>,
    #[serde(default)]
    pub turns: Vec<ChatTurn>,
    /// The composer's ledger: what the shell sent, with the chips it carried.
    /// A transcript written by the agent itself does not carry chips, so the
    /// ledger, not the turn, is where a user turn's attachments come from.
    #[serde(default)]
    pub sent: Vec<SentMessage>,
}

impl ConversationResponse {
    /// Parse the route's JSON body (the `Value` returned by [`orion_core::Engine::http`]).
    pub fn parse(value: &Value) -> Result<Self, String> {
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())
    }

    /// Keep only the most recent `cap` turns, newest last. A scrollable column is
    /// used instead of GPUI virtualization (cap documented in `chat.rs`).
    pub fn recent(&self, cap: usize) -> Vec<&ChatTurn> {
        recent_turns(&self.turns, cap)
    }
}

/// `GET /api/pane/queue` wire shape, and the shape the queue routes answer
/// with: the follow-up queue and whether it is holding.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct QueueResponse {
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub queue: Vec<QueuedMessage>,
    /// The message a resume, send-now or edit answer delivered, when one did.
    #[serde(default)]
    pub message: Option<SentMessage>,
}

impl QueueResponse {
    /// Parse the route's JSON body.
    pub fn parse(value: &Value) -> Result<Self, String> {
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())
    }

    /// Whether there is nothing to show. A held queue with no rows has nothing
    /// to resume, so it is empty too: the banner follows the work waiting
    /// behind the turn, not the flag on its own.
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

/// The chips a user turn carried, when the ledger has a row for it.
///
/// The agent's transcript records the text that was typed into the pane, and
/// the ledger's `prompt` is that same string, so the prompt is the join key —
/// no extra field and no timestamp parsing. The newest matching row wins (the
/// reader may send the same words twice).
pub fn attachments_for_turn<'a>(sent: &'a [SentMessage], text: &str) -> Option<&'a [Attachment]> {
    let text = text.trim();
    sent.iter()
        .rev()
        .find(|message| message.prompt.trim() == text && !message.attachments.is_empty())
        .map(|message| message.attachments.as_slice())
}

/// Borrow only the most recent `cap` turns from a turn slice, newest last.
/// Zero-copy: the returned references point into `turns`. The chat view uses
/// this to select its visible slice before deciding how to own it.
pub fn recent_turns(turns: &[ChatTurn], cap: usize) -> Vec<&ChatTurn> {
    let start = turns.len().saturating_sub(cap);
    turns[start..].iter().collect()
}

/// Keep the most recent `cap` items, preserving order. Used to bound rendered
/// conversation turns without virtualization.
pub fn cap_turns<T>(mut turns: Vec<T>, cap: usize) -> Vec<T> {
    if turns.len() > cap {
        turns.drain(..turns.len() - cap);
    }
    turns
}

/// The runtime terminals the pane's own agent started.
///
/// A terminal whose parent is this pane is one this agent delegated to; a
/// terminal with no parent belongs to nobody and is not shown here. The pane's
/// id is the id the runtime knows it by, so the parent match is exact — and a
/// terminal that has not reported keeps no status, which the card must not
/// invent.
pub fn delegated_terminals(terminals: &Value, pane_terminal_id: &str) -> Vec<TerminalRow> {
    terminal_rows(terminals)
        .into_iter()
        .filter(|row| row.parent_id.as_deref() == Some(pane_terminal_id))
        .collect()
}

/// One conversation turn: a user message or one assistant response step.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ChatTurn {
    pub role: ChatRole,
    #[serde(default)]
    pub ts: Option<String>,
    #[serde(default)]
    pub end_ts: Option<String>,
    #[serde(default)]
    pub parts: Vec<ChatPart>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    User,
    Assistant,
}

impl ChatRole {
    pub fn as_str(self) -> &'static str {
        match self {
            ChatRole::User => "user",
            ChatRole::Assistant => "assistant",
        }
    }
}

/// One part of a turn, tagged by the wire `kind`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "kind")]
pub enum ChatPart {
    #[serde(rename = "text")]
    Text {
        text: String,
        #[serde(default)]
        phase: Option<String>,
    },
    #[serde(rename = "thinking")]
    Thinking { text: String },
    #[serde(rename = "tool")]
    Tool(ToolPart),
    #[serde(rename = "compact")]
    Compact { text: String },
    #[serde(rename = "notice")]
    Notice {
        text: String,
        #[serde(default)]
        source: Option<String>,
    },
    #[serde(rename = "task_result")]
    TaskResult {
        #[serde(default)]
        tasks: Vec<OmoTaskResult>,
    },
    #[serde(rename = "skill")]
    Skill { skill: SkillActivity },
    #[serde(rename = "image")]
    Image {
        media_type: String,
        #[serde(rename = "ref")]
        image_ref: String,
    },
    #[serde(other)]
    Unknown,
}

/// A tool call inside an assistant turn.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ToolPart {
    pub name: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub input: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub error: bool,
    #[serde(default)]
    pub arguments_omitted: bool,
    #[serde(default)]
    pub skill: Option<SkillActivity>,
    #[serde(default)]
    pub output_ref: Option<String>,
    #[serde(default)]
    pub output_size: Option<u64>,
    #[serde(default)]
    pub images: Vec<ToolImage>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ToolImage {
    pub media_type: String,
    #[serde(rename = "ref")]
    pub image_ref: String,
}

/// Evidence of skill activity (not a claim the skill's workflow completed).
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct SkillActivity {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub evidence: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub path: Option<String>,
}

/// One background task that ended, as reported back to the agent.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct OmoTaskResult {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub duration_ms: Option<i64>,
    #[serde(default)]
    pub turns: Option<i64>,
    #[serde(default)]
    pub tool_calls: Option<i64>,
    #[serde(default)]
    pub tokens: Option<i64>,
    #[serde(default)]
    pub result: String,
    #[serde(default)]
    pub result_cut: bool,
}

/// `InteractivePrompt` wire shape (`DetectedPrompt::to_wire()`): the card the chat
/// lens draws when the agent's menu is on screen.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ChatPrompt {
    pub id: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub options: Vec<ChatPromptOption>,
    #[serde(default)]
    pub custom_option_index: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ChatPromptOption {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
}

impl ChatPrompt {
    /// Parse one prompt wire object (the `prompt` field of `/api/pane/prompt`).
    pub fn from_value(value: &Value) -> Option<Self> {
        serde_json::from_value(value.clone()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn parses_all_wire_part_kinds() {
        let value = json!({
            "source": "claude-transcript",
            "history_id": "h1",
            "turns": [
                {"role": "user", "ts": "2026-01-01T00:00:00Z", "parts": [
                    {"kind": "text", "text": "hi"},
                    {"kind": "image", "media_type": "image/png", "ref": "r1"},
                ]},
                {"role": "assistant", "ts": null, "end_ts": "2026-01-01T00:01:00Z", "parts": [
                    {"kind": "thinking", "text": "reasoning"},
                    {"kind": "tool", "name": "Bash", "summary": "run", "input": "ls", "output": "a", "error": true},
                    {"kind": "compact", "text": "summarized"},
                    {"kind": "notice", "text": "job done", "source": "async-result"},
                    {"kind": "task_result", "tasks": []},
                    {"kind": "skill", "skill": {"name": "demo", "evidence": "invocation", "status": "loaded"}},
                    {"kind": "future-kind", "text": "kept"},
                ]},
            ],
        });
        let response = ConversationResponse::parse(&value).expect("parse");
        assert_eq!(response.source, "claude-transcript");
        assert_eq!(response.history_id.as_deref(), Some("h1"));
        assert_eq!(response.turns.len(), 2);
        assert_eq!(response.turns[0].role, ChatRole::User);
        assert!(matches!(response.turns[0].parts[1], ChatPart::Image { .. }));
        assert_eq!(response.turns[1].parts.len(), 7);
        assert!(matches!(&response.turns[1].parts[1], ChatPart::Tool(tool) if tool.error));
        assert!(matches!(response.turns[1].parts[6], ChatPart::Unknown));
    }

    #[::core::prelude::v1::test]
    fn large_transcript_caps_rendered_turns() {
        let turns = (0..500)
            .map(|i| ChatTurn {
                role: ChatRole::User,
                ts: Some(i.to_string()),
                end_ts: None,
                parts: vec![],
            })
            .collect::<Vec<_>>();
        let rendered = cap_turns(turns, 200);
        assert_eq!(rendered.len(), 200);
        assert_eq!(rendered[0].ts.as_deref(), Some("300"));
    }

    #[::core::prelude::v1::test]
    fn recent_cap_keeps_newest() {
        let response = ConversationResponse {
            source: "scrollback".to_string(),
            history_id: None,
            turns: (0..5)
                .map(|i| ChatTurn {
                    role: ChatRole::User,
                    ts: Some(i.to_string()),
                    end_ts: None,
                    parts: vec![],
                })
                .collect(),
            sent: Vec::new(),
        };
        let recent = response.recent(3);
        assert_eq!(recent.len(), 3);
        assert_eq!(recent[0].ts.as_deref(), Some("2"));
    }

    #[::core::prelude::v1::test]
    fn parses_prompt_wire() {
        let value = json!({
            "id": "p1", "agent": "claude", "kind": "question", "title": "Approve?",
            "question": "Run it?", "body": null,
            "options": [{"label": "Yes", "description": null}],
            "custom_option_index": null,
        });
        let prompt = ChatPrompt::from_value(&value).expect("prompt");
        assert_eq!(prompt.options[0].label, "Yes");
        assert!(ChatPrompt::from_value(&json!(null)).is_none());
    }

    #[::core::prelude::v1::test]
    fn a_terminal_the_pane_started_is_a_delegation() {
        let terminals = json!([
            { "id": "pane-1", "program": "claude" },
            { "id": "t1", "name": "build", "parent_id": "pane-1",
              "program": "omp", "status": "working" },
        ]);
        let rows = delegated_terminals(&terminals, "pane-1");

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "t1");
        assert_eq!(rows[0].name.as_deref(), Some("build"));
        assert_eq!(rows[0].status.as_deref(), Some("working"));
    }

    #[::core::prelude::v1::test]
    fn a_terminal_the_pane_did_not_start_is_not_a_delegation() {
        let terminals = json!([
            { "id": "t1", "parent_id": "other-pane", "program": "omp" },
            { "id": "t2", "program": "claude" },
        ]);

        assert!(delegated_terminals(&terminals, "pane-1").is_empty());
    }

    #[::core::prelude::v1::test]
    fn a_terminal_that_has_not_reported_has_no_badge() {
        let terminals = json!([
            { "id": "t1", "parent_id": "pane-1", "program": "omp" },
        ]);
        let rows = delegated_terminals(&terminals, "pane-1");

        assert_eq!(rows[0].status, None);
        assert_eq!(
            crate::terminal_tree::status_token(rows[0].status.as_deref()),
            None,
            "the projection does not invent a status"
        );
    }

    #[::core::prelude::v1::test]
    fn the_conversation_carries_the_sent_ledger() {
        let value = json!({
            "source": "claude-transcript",
            "turns": [
                {"role": "user", "ts": "2026-01-01T00:00:00Z", "parts": [
                    {"kind": "text", "text": "look at main.rs"},
                ]},
            ],
            "sent": [
                {
                    "id": "s1",
                    "text": "look at main.rs",
                    "prompt": "look at main.rs\\n\\nAttached paths:\\n- C:\\\\repo\\\\src\\\\main.rs",
                    "attachments": [
                        {"kind": "file", "path": "C:\\\\repo\\\\src\\\\main.rs", "id": null,
                         "label": "main.rs"},
                    ],
                    "ts": 1000,
                    "delivery": "steer",
                },
            ],
        });
        let response = ConversationResponse::parse(&value).expect("parse");
        assert_eq!(response.sent.len(), 1);
        assert_eq!(
            response.sent[0].delivery,
            orion_core::engine::composer::Delivery::Steer
        );
        assert_eq!(response.sent[0].attachments[0].label, "main.rs");
    }

    #[::core::prelude::v1::test]
    fn a_user_turn_finds_its_chips_by_prompt() {
        let sent = vec![SentMessage {
            id: "s1".into(),
            text: "look at main.rs".into(),
            prompt: "look at main.rs\n\nAttached paths:\n- C:\\repo\\src\\main.rs".into(),
            attachments: vec![Attachment {
                kind: orion_core::engine::composer::AttachmentKind::File,
                path: Some("C:\\repo\\src\\main.rs".into()),
                id: None,
                label: "main.rs".into(),
            }],
            ts: 1,
            delivery: orion_core::engine::composer::Delivery::Steer,
        }];
        let prompt = "look at main.rs\n\nAttached paths:\n- C:\\repo\\src\\main.rs";
        assert_eq!(
            attachments_for_turn(&sent, prompt).map(|chips| chips.len()),
            Some(1),
            "the ledger row whose prompt is the turn's text names the chips"
        );
        assert_eq!(attachments_for_turn(&sent, "something else"), None);
    }

    #[::core::prelude::v1::test]
    fn a_chip_less_message_is_not_a_chip_row() {
        let sent = vec![SentMessage {
            id: "s1".into(),
            text: "hello".into(),
            prompt: "hello".into(),
            attachments: Vec::new(),
            ts: 1,
            delivery: orion_core::engine::composer::Delivery::Queue,
        }];
        assert_eq!(
            attachments_for_turn(&sent, "hello"),
            None,
            "a message without chips draws no chip row"
        );
    }

    #[::core::prelude::v1::test]
    fn the_queue_wire_parses_rows_and_the_held_banner() {
        let value = json!({
            "paused": true,
            "queue": [
                {"id": "q1", "text": "then run the tests", "attachments": [], "ts": 5},
            ],
        });
        let queue = QueueResponse::parse(&value).expect("parse");
        assert!(queue.paused);
        assert_eq!(queue.queue.len(), 1);
        assert_eq!(queue.queue[0].text, "then run the tests");
        assert!(!queue.is_empty());

        assert!(
            QueueResponse::parse(&json!({ "paused": false, "queue": [] }))
                .expect("parse")
                .is_empty()
        );
        assert!(
            QueueResponse::parse(&json!({ "paused": true, "queue": [] }))
                .expect("parse")
                .is_empty(),
            "a held queue with nothing in it has nothing to resume"
        );
    }
}
