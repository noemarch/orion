use crate::composer::{AccessOption, CommandOption, MentionOption, ModelOption};
use crate::session_status;
use chrono::{DateTime, Utc};
use orion_core::runtime::Runtime;
use serde_json::Value;
use std::sync::Arc;

/// The message a failed read shows: one sentence, and the Retry beside it
/// does the rest (DESIGN.md §1). Never a status code, never a raw body.
pub(super) fn conversation_error_message(status: u16) -> String {
    if status == 404 {
        // The pane is gone: no retry will bring its transcript back.
        return "This pane is no longer open.".to_string();
    }
    "Couldn't load the conversation.".to_string()
}

/// The message a transcript the shell cannot read shows.
pub(super) fn parse_error_message(_error: &str) -> String {
    "Couldn't read the conversation.".to_string()
}

/// The transcript's source in plain language: the wire names are internals.
pub(super) fn source_label(source: &str) -> &'static str {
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

/// The pane's own snapshot fields the chat draws from: the agent's name for
/// the role label, and when the pane started, for the work-duration line.
pub(super) fn fetch_pane_facts(
    engine: &Arc<dyn Runtime>,
    pane_id: &str,
) -> (Option<String>, Option<String>) {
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
pub(super) fn parse_model_answer(body: &Value) -> (Vec<ModelOption>, Option<String>, String) {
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
pub(super) fn parse_access_answer(body: &Value) -> (Vec<AccessOption>, String, String, String) {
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
pub(super) fn parse_mentions(body: &Value) -> Vec<MentionOption> {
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
pub(super) fn parse_commands(body: &Value) -> Vec<CommandOption> {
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
