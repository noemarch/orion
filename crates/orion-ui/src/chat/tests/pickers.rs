use super::*;
use gpui_kit::AppContext;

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
