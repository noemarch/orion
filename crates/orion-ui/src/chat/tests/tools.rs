use super::*;
use gpui_kit::AppContext;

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
    fn an_agent_turn_shows_the_time_it_worked_and_its_tool_rows(cx: &mut gpui_kit::TestAppContext) {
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
        let oversized = "fn main() {}".to_string() + &"x".repeat(crate::tool_card::MAX_TOOL_CHARS);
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
