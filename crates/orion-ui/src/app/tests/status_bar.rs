use super::*;

use crate::pane_seam::test_doubles::RecordingPane;
use crate::pane_seam::PaneSeam;
use crate::theme::TOUCH_TARGET_PX;
use gpui_kit::test::{TestQueryExt, TestWindowExt};

crate::orion_test!(
    fn right_column_switches_modes_and_status_counts_are_local(cx: &mut gpui_kit::TestAppContext) {
        let mut snapshot = shell_snapshot();
        snapshot["panes"][0]["model"] = json!("opus");
        let fixture = Arc::new(ShellFixture {
            snapshot,
            ..ShellFixture::new()
        });
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (handle, root) = open_shell(cx, Arc::clone(&runtime));
        // Only the transcript view carries this conversation; attaching it
        // by hand keeps the center chat out of the tool-row assertion.
        cx.update_window(handle, |_, _, app| {
            root.update(app, |app, cx| {
                let transcript = app.transcript_view.clone();
                transcript.update(cx, |view, cx| {
                    let seam: Arc<dyn PaneSeam> = Arc::new(RecordingPane::new());
                    view.attach(Some(Arc::clone(&runtime)), seam, "p1".to_string(), cx);
                });
            });
        })
        .expect("the window");
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find("review-column")
                .is_some())
                .expect("the window"),
            "the right column is mounted under its stable id"
        );
        assert_eq!(
            cx.update(|app| root.read(app).right_column_mode),
            RightColumnMode::Transcript,
            "the right column defaults to Transcript"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("claude · opus")
                .is_some())
                .expect("the window"),
            "the Transcript header names the focused pane's agent and model"
        );
        let control_height = cx
            .update_window(handle, |_, window, _| {
                f32::from(
                    window
                        .try_find("right-column-mode-control")
                        .unwrap_or_else(|| panic!("the mode control is rendered"))
                        .bounds()
                        .size
                        .height,
                )
            })
            .expect("the window");
        assert_eq!(control_height, TOUCH_TARGET_PX, "the mode control is 44px");
        let bar_width = cx
            .update_window(handle, |_, window, _| {
                f32::from(
                    window
                        .try_find("global-status-bar")
                        .unwrap_or_else(|| panic!("the status bar is rendered"))
                        .bounds()
                        .size
                        .width,
                )
            })
            .expect("the window");
        assert_eq!(
            bar_width, 1280.0,
            "the lifted status bar spans the full window width"
        );

        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("2 working · 1 host")
                .is_some())
                .expect("the window"),
            "the bar reads the locally derived working and host counts"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("3 panes")
                .is_some())
                .expect("the window"),
            "the bar reads the locally derived pane count"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("usage unavailable locally")
                .is_some())
                .expect("the window"),
            "cost is an explicit local-unavailable state"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("Read")
                .is_some())
                .expect("the window"),
            "the default Transcript mode renders the read-only chat's tool row"
        );

        let _ = cx.update_window(handle, |_, window, cx| {
            window.click("right-column-mode-source-control", cx)
        });
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        assert_eq!(
            cx.update(|app| root.read(app).right_column_mode),
            RightColumnMode::SourceControl,
            "the user-visible control switched to Source Control"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("Read")
                .is_none())
                .expect("the window"),
            "Source Control mode does not mount the transcript"
        );
    }
);

crate::orion_test!(
    fn status_bar_refresh_hit_area_is_44px_tall_without_growing_the_bar(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let fixture = Arc::new(ShellFixture::new());
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (handle, root) = open_shell(cx, runtime);
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        let bar_height = cx
            .update_window(handle, |_, window, _| {
                f32::from(
                    window
                        .try_find("global-status-bar")
                        .unwrap_or_else(|| panic!("the status bar is rendered"))
                        .bounds()
                        .size
                        .height,
                )
            })
            .expect("the window");
        assert_eq!(bar_height, 24.0, "the status bar stays 24px tall");

        let hit_size = cx
            .update_window(handle, |_, window, _| {
                window
                    .try_find("global-status-refresh-hit-area")
                    .unwrap_or_else(|| panic!("the refresh hit area is rendered"))
                    .bounds()
                    .size
            })
            .expect("the window");
        assert_eq!(
            f32::from(hit_size.height),
            TOUCH_TARGET_PX,
            "the refresh hit area is 44px tall"
        );
        assert_eq!(
            f32::from(hit_size.width),
            24.0,
            "the hit area grows vertically only, never sideways"
        );

        let button_height = cx
            .update_window(handle, |_, window, _| {
                f32::from(
                    window
                        .try_find("global-status-refresh")
                        .unwrap_or_else(|| panic!("the refresh button is rendered"))
                        .bounds()
                        .size
                        .height,
                )
            })
            .expect("the window");
        assert_eq!(
            button_height, 24.0,
            "the refresh glyph itself stays 24px tall"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("Refresh usage")
                .is_some())
                .expect("the window"),
            "the refresh button keeps its accessible name"
        );

        // A click in the strip above the bar, outside the 24px glyph,
        // still refreshes: seed a stale figure the handler must clear.
        cx.update(|app| {
            root.update(app, |app, _cx| {
                app.cached_usage = Some("stale figure".to_string());
            });
        });
        let _ = cx.update_window(handle, |_, window, cx| {
            window.click_at(
                "global-status-refresh-hit-area",
                point(px(12.0), px(5.0)),
                cx,
            )
        });
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        assert_ne!(
            cx.update(|app| root.read(app).cached_usage.clone()),
            Some("stale figure".to_string()),
            "a click above the bar reached the refresh action"
        );

        // And a click on the glyph itself still refreshes exactly as before.
        cx.update(|app| {
            root.update(app, |app, _cx| {
                app.cached_usage = Some("stale figure".to_string());
            });
        });
        let _ = cx.update_window(handle, |_, window, cx| {
            window.click("global-status-refresh", cx)
        });
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        assert_ne!(
            cx.update(|app| root.read(app).cached_usage.clone()),
            Some("stale figure".to_string()),
            "a click on the glyph itself still reached the refresh action"
        );
    }
);

crate::orion_test!(
    fn a_failed_machines_read_says_hosts_are_unavailable(cx: &mut gpui_kit::TestAppContext) {
        let fixture = Arc::new(ShellFixture {
            machines: json!({ "machines": [] }),
            machines_status: 500,
            ..ShellFixture::new()
        });
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (handle, _root) = open_shell(cx, runtime);
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("2 working · hosts unavailable")
                .is_some())
                .expect("the window"),
            "a failed machines read is an explicit plain-language unavailable state"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("0 hosts")
                .is_none())
                .expect("the window"),
            "a failed read never fabricates a zero host count"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("2 working · 1 host")
                .is_none())
                .expect("the window"),
            "a failed read never fabricates a host count"
        );
    }
);
