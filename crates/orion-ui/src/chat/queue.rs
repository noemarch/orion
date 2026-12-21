use super::ChatView;

use crate::theme::Theme;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::Sizable;
use gpui_kit::*;
use gpui_kit::{div, px, Context, IntoElement};
use serde_json::{json, Value};

impl ChatView {
    /// The follow-up queue above the box: what waits behind the running turn,
    /// with Send now and Remove, and the held banner with Resume.
    pub(super) fn render_queue(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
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
            .gap(px(theme.space_1()))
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
            .gap(px(theme.space_2()))
            .text_size(px(theme.font_ui_caption()))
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
                    .gap(px(theme.space_2()))
                    .min_h(px(32.0))
                    .text_size(px(theme.font_ui_secondary()))
                    .text_color(theme.token_text_muted())
                    .child(div().min_w(px(0.0)).truncate().child(text))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(theme.space_1()))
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
}
