use super::*;
use gpui_kit::AppContext;

#[::core::prelude::v1::test]
fn chat_prose_size_comes_from_the_theme_design_table() {
    let theme = Theme::dark();
    assert_eq!(chat_prose_px(theme), theme.chat_prose_size());
    assert_eq!(chat_prose_px(theme), 15.0, "comfortable prose is 15px");
}

#[::core::prelude::v1::test]
fn the_chat_status_line_drops_an_unreported_status() {
    use crate::chat::render::status_line;
    assert_eq!(
        status_line("claude-transcript", 2, ""),
        "claude-transcript · 2 turns",
        "an unreported status leaves no empty segment"
    );
    assert_eq!(
        status_line("claude-transcript", 2, "RUN"),
        "claude-transcript · 2 turns · RUN",
        "a reported status closes the line"
    );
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
                view.fail_conversation("Couldn't load the conversation. Try again.".to_string());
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
    fn a_user_turn_shares_the_author_line(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{point, size};
        let cx = cx.add_empty_window();
        let view = cx.update(|window, app| app.new(|cx| ChatView::new(window, cx)));

        cx.draw(point(px(0.), px(0.)), size(px(900.), px(700.)), |_, cx| {
            view.update(cx, |view, _cx| {
                view.apply_conversation(response(json!({
                    "source": "claude-transcript",
                    "turns": [
                        { "role": "user", "ts": "2026-01-01T00:00:00Z",
                          "parts": [{ "kind": "text", "text": "hello" }] },
                    ],
                })));
            });
            view.clone().into_any_element()
        });
        assert!(
            cx.debug_bounds("chat-author").is_some(),
            "a user turn keeps the same role and stamp line as an agent turn"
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
                view.fail_conversation("Couldn't load the conversation. Try again.".to_string());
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
    fn the_status_bar_shows_the_badge_word_not_the_wire_word(cx: &mut gpui_kit::TestAppContext) {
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

crate::orion_test!(
    fn an_empty_transcript_shows_the_empty_state_not_the_grid(cx: &mut gpui_kit::TestAppContext) {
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
                view.fail_conversation("Couldn't load the conversation. Try again.".to_string());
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
                view.fail_conversation("Couldn't load the conversation. Try again.".to_string());
                view.retry(cx);
            });
            assert_eq!(view.read(app).model().failure(), None);
            assert_eq!(view.read(app).model().phase(), &ChatPhase::Loading);
        });
    }
);

crate::orion_test!(
    fn a_narrow_transcript_reflows_instead_of_clipping(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{point, size};
        // The right column's share at the reference window is ~280 logical px.
        // Prose there must wrap to the column, not lay out at its unwrapped
        // width and run under the panel edge.
        const COLUMN: f32 = 300.0;
        let cx = cx.add_empty_window();
        let view = cx.update(|window, app| app.new(|cx| ChatView::new(window, cx)));
        cx.draw(
            point(px(0.), px(0.)),
            size(px(COLUMN), px(600.)),
            |_, cx| {
                view.update(cx, |view, _cx| {
                    view.apply_conversation(response(json!({
                        "source": "claude-transcript",
                        "turns": [
                            { "role": "user", "ts": "2026-11-27T00:00:00Z",
                              "parts": [{ "kind": "text",
                                "text": "Add a regression test for the session restore path." }] },
                        ],
                    })));
                });
                view.clone().into_any_element()
            },
        );
        let turn = cx.debug_bounds("chat-turn").expect("a turn is drawn");
        let run = cx.debug_bounds("chat-text-run").expect("its text is drawn");
        assert!(
            f32::from(run.size.width) <= f32::from(turn.size.width),
            "the prose run ({}) stays inside its turn ({}): a text run must wrap, not overflow",
            f32::from(run.size.width),
            f32::from(turn.size.width),
        );
        assert!(
            f32::from(run.size.width) <= COLUMN,
            "the prose run ({}) stays inside the {COLUMN}px column",
            f32::from(run.size.width),
        );
    }
);
