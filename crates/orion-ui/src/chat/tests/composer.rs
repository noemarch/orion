use super::*;
use gpui_kit::AppContext;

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
