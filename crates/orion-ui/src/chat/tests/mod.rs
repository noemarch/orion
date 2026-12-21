use super::*;
use crate::chat_entities::{ChatPart, ConversationResponse};
use crate::chat_model::ChatPhase;
use crate::pane_seam::test_doubles::{menu_prompt, RecordingPane, SeamCall};
use crate::pane_seam::PaneSeam;
use crate::theme::Theme;
use crate::tool_card::{part_card, PartCard, ToolStatus};
use gpui_kit::test::TestQueryExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{px, Context, Entity, IntoElement, Render, Window};
use orion_core::engine::store::Store;
use orion_core::runtime::{PaneHandle, Runtime};
use orion_core::{Engine, FrameSink};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::markdown::chat_prose_px;
use super::parsers::{
    conversation_error_message, parse_access_answer, parse_commands, parse_mentions,
};

mod composer;
mod pickers;
mod render;
mod tools;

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
