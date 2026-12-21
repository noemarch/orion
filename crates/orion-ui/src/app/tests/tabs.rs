use super::*;

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use std::time::Duration;

crate::orion_test!(
    fn closing_a_tab_dispatches_off_the_ui_thread(cx: &mut gpui_kit::TestAppContext) {
        // An idle tab closes immediately, so this test still reaches the
        // dispatch it measures; a running one asks first (covered below).
        let fixture = Arc::new(ShellFixture {
            snapshot: idle_shell_snapshot(),
            ..ShellFixture::new()
        });
        let (close_threads, close_thread_rx) = flume::unbounded();
        let runtime: Arc<dyn Runtime> = Arc::new(CloseThreadFixture {
            inner: Arc::clone(&fixture),
            close_threads,
        });
        let (handle, _root) = open_shell(cx, runtime);
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        let ui_thread = std::thread::current().id();

        let _ = cx.update_window(handle, |_, window, cx| window.click("tab-close-tab-1", cx));
        let close_thread = close_thread_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the close route runs");
        // Let the completion write back and refresh the sidebar; a
        // re-entrant lease here would panic the way the old path did.
        cx.run_until_parked();
        assert_ne!(
            close_thread, ui_thread,
            "POST /api/tab/close must not run on the UI thread"
        );
        assert_eq!(
            posts(&fixture)
                .into_iter()
                .filter(|path| path == "/api/tab/close")
                .count(),
            1,
            "the close is still dispatched exactly once"
        );
    }
);

crate::orion_test!(
    fn closing_a_tab_with_a_running_agent_asks_first_and_cancel_keeps_it(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        // The default shell snapshot's tab-1 panes are working. The
        // shell is opened under a kit Root (as production's
        // `gpui_kit::open_window` puts it) because the confirmation
        // dialog is a Root-owned overlay the plain test window lacks.
        let fixture = Arc::new(ShellFixture::new());
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (_shell, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| OrionApp::with_runtime(window, cx, runtime, None));
            gpui_kit::base::Root::new(view, window, cx)
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| window.click("tab-close-tab-1", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        assert!(
            cx.update(|window, _| window.try_find_by_label("Close running agent?").is_some()),
            "a tab with a running agent asks for confirmation first"
        );
        assert_eq!(
            posts(&fixture)
                .into_iter()
                .filter(|path| path == "/api/tab/close")
                .count(),
            0,
            "nothing is closed before the reader confirms"
        );

        cx.update(|window, cx| window.click("cancel", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            posts(&fixture)
                .into_iter()
                .filter(|path| path == "/api/tab/close")
                .count(),
            0,
            "cancel leaves the running tab untouched"
        );
        assert!(
            cx.update(|window, _| window.try_find_by_label("Close running agent?").is_none()),
            "cancel dismisses the confirmation"
        );
    }
);

crate::orion_test!(
    fn closing_an_idle_tab_closes_immediately(cx: &mut gpui_kit::TestAppContext) {
        let fixture = Arc::new(ShellFixture {
            snapshot: idle_shell_snapshot(),
            ..ShellFixture::new()
        });
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (handle, _root) = open_shell(cx, runtime);
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        let _ = cx.update_window(handle, |_, window, cx| window.click("tab-close-tab-1", cx));
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("Close running agent?")
                .is_none())
                .expect("the window"),
            "an idle tab asks for no confirmation"
        );

        // The close runs on its own thread; wait for that dispatch the
        // way the off-thread test does, by observing the wire.
        let mut dispatched = false;
        for _ in 0..500 {
            if posts(&fixture)
                .into_iter()
                .filter(|path| path == "/api/tab/close")
                .count()
                == 1
            {
                dispatched = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(dispatched, "an idle tab closes immediately, exactly once");
    }
);

crate::orion_test!(
    fn clicking_a_lens_segment_switches_the_lens_and_marks_it_selected(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let fixture = Arc::new(ShellFixture::new());
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (handle, root) = open_shell(cx, runtime);
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        let selected = |cx: &mut gpui_kit::TestAppContext, id: &'static str| {
            cx.update_window(handle, |_, window, _| window.find(id).selected())
                .expect("the window")
        };
        assert_eq!(
            cx.update(|app| root.read(app).current_lens()),
            Lens::Chat,
            "the shell starts on the Chat lens"
        );
        assert_eq!(
            selected(cx, "lens-segment-chat"),
            Some(true),
            "the Chat segment starts selected"
        );
        assert_eq!(
            selected(cx, "lens-segment-terminal"),
            Some(false),
            "the Terminal segment starts unselected"
        );

        let _ = cx.update_window(handle, |_, window, cx| {
            window.click("lens-segment-terminal", cx)
        });
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        assert_eq!(
            cx.update(|app| root.read(app).current_lens()),
            Lens::Terminal,
            "clicking the Terminal segment switches to it"
        );
        assert_eq!(
            selected(cx, "lens-segment-terminal"),
            Some(true),
            "the Terminal segment now reads selected"
        );
        assert_eq!(
            selected(cx, "lens-segment-chat"),
            Some(false),
            "and Chat no longer does"
        );

        let _ = cx.update_window(handle, |_, window, cx| {
            window.click("lens-segment-changes", cx)
        });
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        assert_eq!(
            cx.update(|app| root.read(app).current_lens()),
            Lens::Changes,
            "clicking the Changes segment switches to it"
        );
        assert_eq!(
            selected(cx, "lens-segment-changes"),
            Some(true),
            "the Changes segment now reads selected"
        );
    }
);

crate::orion_test!(
    fn tab_rename_is_a_kit_input_that_commits_on_enter(cx: &mut gpui_kit::TestAppContext) {
        let fixture = Arc::new(ShellFixture::new());
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (handle, root) = open_shell(cx, runtime);
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        cx.update_window(handle, |_, window, cx| {
            root.update(cx, |app, cx| {
                app.rename_tab_by_id("tab-1".to_string(), "Build".to_string(), window, cx);
            });
        })
        .expect("the window");
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find("tab-rename-tab-1")
                .is_some())
                .expect("the window"),
            "the rename editor is the kit input, not a label with a caret glyph"
        );

        cx.update_window(handle, |_, window, cx| {
            window.click("tab-rename-tab-1", cx);
            for _ in 0..4 {
                window.press("backspace", cx);
            }
            window.input("Renamed", cx);
            window.press("enter", cx);
        })
        .expect("the window");
        cx.run_until_parked();

        let calls = fixture.calls.lock().expect("calls lock").clone();
        assert!(
            calls
                .iter()
                .any(|(method, path)| method == "POST" && path == "/api/tab/rename"),
            "Enter sends the rename route, calls: {calls:?}"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find("tab-rename-tab-1")
                .is_none())
                .expect("the window"),
            "Enter closes the inline editor"
        );
    }
);

crate::orion_test!(
    fn escape_cancels_the_tab_rename_without_a_request(cx: &mut gpui_kit::TestAppContext) {
        let fixture = Arc::new(ShellFixture::new());
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (handle, root) = open_shell(cx, runtime);
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        cx.update_window(handle, |_, window, cx| {
            root.update(cx, |app, cx| {
                app.rename_tab_by_id("tab-1".to_string(), "Build".to_string(), window, cx);
            });
        })
        .expect("the window");
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        cx.update_window(handle, |_, window, cx| {
            window.click("tab-rename-tab-1", cx);
            window.input("Discarded", cx);
            window.press("escape", cx);
        })
        .expect("the window");
        cx.run_until_parked();

        assert_eq!(
            posts(&fixture)
                .into_iter()
                .filter(|path| path == "/api/tab/rename")
                .count(),
            0,
            "Escape sends no rename request"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find("tab-rename-tab-1")
                .is_none())
                .expect("the window"),
            "Escape closes the inline editor"
        );
    }
);

crate::orion_test!(
    fn shell_shortcuts_cycle_the_lens_and_toggle_the_columns(cx: &mut gpui_kit::TestAppContext) {
        cx.update(register_shell_shortcuts);
        let fixture = Arc::new(ShellFixture::new());
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (handle, root) = open_shell(cx, runtime);
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        // Dispatch from the app root, the surface the actions hang on.
        cx.update_window(handle, |_, window, app| {
            let focus = root.read(app).focus_handle.clone();
            focus.focus(window, app);
        })
        .expect("the window");

        let press = |cx: &mut gpui_kit::TestAppContext, key: &str| {
            // Each press starts from the app root: switching to the
            // Terminal lens leaves focus in the terminal, which rightly
            // keeps its own Tab chords (backtab goes to the agent).
            let _ = cx.update_window(handle, |_, window, app| {
                let focus = root.read(app).focus_handle.clone();
                focus.focus(window, app);
                window.press(key, app)
            });
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        };

        press(cx, "ctrl-tab");
        assert_eq!(
            cx.update(|app| root.read(app).current_lens()),
            Lens::Terminal,
            "ctrl-tab cycles Chat forward to Terminal"
        );
        press(cx, "ctrl-tab");
        assert_eq!(
            cx.update(|app| root.read(app).current_lens()),
            Lens::Changes,
            "ctrl-tab again reaches Changes"
        );
        press(cx, "ctrl-shift-tab");
        assert_eq!(
            cx.update(|app| root.read(app).current_lens()),
            Lens::Terminal,
            "ctrl-shift-tab cycles back"
        );

        assert!(
            cx.update(|app| root.read(app).review_open),
            "the review column starts open"
        );
        press(cx, "ctrl-alt-b");
        assert!(
            !cx.update(|app| root.read(app).review_open),
            "ctrl-alt-b toggles the review column closed"
        );
        press(cx, "ctrl-alt-b");
        assert!(
            cx.update(|app| root.read(app).review_open),
            "and open again"
        );

        assert!(
            cx.update(|app| root.read(app).sidebar_open),
            "the sidebar starts open"
        );
        press(cx, "ctrl-b");
        assert!(
            !cx.update(|app| root.read(app).sidebar_open),
            "ctrl-b toggles the sidebar closed"
        );
        press(cx, "ctrl-b");
        assert!(
            cx.update(|app| root.read(app).sidebar_open),
            "and open again"
        );
    }
);
