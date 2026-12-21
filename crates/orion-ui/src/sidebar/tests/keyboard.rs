use super::*;

crate::orion_test!(
    fn clicking_a_pane_activates_it_and_moves_the_tree_selection(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (root, cx, fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            cx.update(|window, _| window.find("sidebar-pane-p1").selected()),
            Some(true),
            "the focused pane starts selected"
        );
        assert_eq!(
            cx.update(|window, _| window.find("sidebar-pane-p2").selected()),
            Some(false),
            "other panes start unselected"
        );

        cx.update(|window, cx| window.click("sidebar-pane-p3", cx));
        settle_focus(&root, cx);

        let focus_calls: Vec<_> = fixture
            .calls()
            .into_iter()
            .filter(|(method, path, _)| method == "POST" && path == "/api/pane/focus")
            .collect();
        assert_eq!(
            focus_calls,
            vec![(
                "POST".to_string(),
                "/api/pane/focus".to_string(),
                json!({ "pane_id": "p3" })
            )],
            "the click sends the existing focus route exactly once"
        );
        assert_eq!(
            cx.update(|window, _| window.find("sidebar-pane-p3").selected()),
            Some(true),
            "the activated pane becomes selected"
        );
        assert_eq!(
            cx.update(|window, _| window.find("sidebar-pane-p1").selected()),
            Some(false),
            "the previous pane is no longer selected"
        );
        assert_eq!(
            cx.update(|window, _| window.find("sidebar-workspace-ws-2").selected()),
            Some(true),
            "the activated pane's workspace is evident in the tree"
        );
    }
);

crate::orion_test!(
    fn tree_focus_puts_a_ring_inside_the_selected_row_only(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_none()),
            "an unfocused tree has no row ring"
        );

        let handle = cx.update(|_, app| root.read(app).focus_handle().clone());
        cx.update(|window, app| handle.focus(window, app));
        cx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            cx.update(|window, _| window.find("workspace-sidebar").focused()),
            Some(true),
            "the tree holds keyboard focus"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_some()),
            "the selected row shows the focus ring"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p2-focus-ring").is_none()),
            "unselected rows do not show a ring"
        );

        let (row, ring) = cx.update(|window, _| {
            (
                window.find("sidebar-pane-p1").bounds(),
                window.find("sidebar-pane-p1-focus-ring").bounds(),
            )
        });
        assert!(
            ring.top() >= row.top()
                && ring.bottom() <= row.bottom()
                && ring.left() >= row.left()
                && ring.right() <= row.right(),
            "the ring stays inside the row, not around the sidebar"
        );
    }
);

crate::orion_test!(
    fn arrow_keys_move_the_focus_cursor_over_headers_and_panes(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        focus_tree(&root, cx);

        cx.update(|window, cx| window.press("down", cx));
        assert!(
            cx.update(|window, _| window
                .try_find("sidebar-workspace-ws-1-focus-ring")
                .is_some()),
            "the first Down puts the cursor on the first header"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_none()),
            "the first Down does not skip the header"
        );

        cx.update(|window, cx| window.press("down", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_some()),
            "Down advances onto the first pane"
        );
        cx.update(|window, cx| window.press("down", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p2-focus-ring").is_some()),
            "Down walks the visible panes in display order"
        );

        cx.update(|window, cx| window.press("up", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_some()),
            "Up moves back one visible row"
        );
        assert!(
            cx.update(|window, _| window
                .try_find("sidebar-workspace-ws-1-focus-ring")
                .is_none()),
            "only the cursor row carries a ring"
        );
    }
);

crate::orion_test!(
    fn home_end_and_page_keys_move_the_tree_cursor(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        focus_tree(&root, cx);

        // Rows: ws-1 header, p1, p2, ws-2 header, p3.
        cx.update(|window, cx| window.press("pagedown", cx));
        assert!(
            tree_ring_present(cx, "sidebar-pane-p3-focus-ring"),
            "PageDown with no cursor starts on the last row"
        );
        assert!(
            !tree_ring_present(cx, "sidebar-pane-p1-focus-ring"),
            "the initially selected pane loses the ring once the cursor moves"
        );

        cx.update(|window, cx| window.press("pageup", cx));
        assert!(
            tree_ring_present(cx, "sidebar-workspace-ws-1-focus-ring"),
            "PageUp from the last row clamps to the first row"
        );

        cx.update(|window, cx| window.press("end", cx));
        assert!(
            tree_ring_present(cx, "sidebar-pane-p3-focus-ring"),
            "End moves the cursor to the last row"
        );

        cx.update(|window, cx| window.press("home", cx));
        assert!(
            tree_ring_present(cx, "sidebar-workspace-ws-1-focus-ring"),
            "Home moves the cursor to the first row"
        );

        cx.update(|window, cx| window.press("pagedown", cx));
        assert!(
            tree_ring_present(cx, "sidebar-pane-p3-focus-ring"),
            "PageDown past the end clamps to the last row"
        );
        assert!(
            !tree_ring_present(cx, "sidebar-workspace-ws-2-focus-ring"),
            "only the clamped cursor row carries a ring"
        );
    }
);

crate::orion_test!(
    fn page_keys_move_by_ten_rows_and_clamp(cx: &mut gpui_kit::TestAppContext) {
        let pane_ids: Vec<String> = (0..15).map(|i| format!("bp{i}")).collect();
        let panes: Vec<Value> = pane_ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                json!({
                    "pane_id": id, "workspace_id": "ws-b", "tab_id": "tab-b",
                    "label": format!("Pane {i}"), "display_agent": "claude",
                    "cwd": "/work/orion", "agent_status": "idle", "focused": i == 0,
                })
            })
            .collect();
        let snapshot = json!({
            "workspaces": [{
                "workspace_id": "ws-b", "label": "Big", "active_tab_id": "tab-b",
                "focused": true, "agent_status": "idle",
            }],
            "tabs": [{
                "tab_id": "tab-b", "workspace_id": "ws-b", "label": "main",
                "pane_ids": pane_ids, "active_pane_id": "bp0", "focused": true,
            }],
            "panes": panes,
            "focused_pane_id": "bp0",
        });
        let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(snapshot));
        let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
        cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
        cx.update(|window, cx| window.render_frame(cx));
        focus_tree(&root, cx);

        // Rows: ws-b header (0), bp0..bp14 (1..=15).
        let press = |cx: &mut gpui_kit::VisualTestContext, key: &str| {
            let key = key.to_string();
            cx.update(|window, cx| window.press(key.as_str(), cx));
        };
        press(cx, "pagedown");
        assert_eq!(
            sidebar_cursor(&root, cx),
            Some(TreeCursor::Pane("bp14".to_string())),
            "PageDown with no cursor lands on the last row"
        );
        press(cx, "pageup");
        assert_eq!(
            sidebar_cursor(&root, cx),
            Some(TreeCursor::Pane("bp4".to_string())),
            "PageUp moves back exactly 10 rows"
        );
        press(cx, "pagedown");
        assert_eq!(
            sidebar_cursor(&root, cx),
            Some(TreeCursor::Pane("bp14".to_string())),
            "PageDown moves forward exactly 10 rows"
        );
        press(cx, "pageup");
        press(cx, "pageup");
        assert_eq!(
            sidebar_cursor(&root, cx),
            Some(TreeCursor::Header("ws-b".to_string())),
            "PageUp twice from the last row clamps to the first row"
        );
        press(cx, "pagedown");
        assert_eq!(
            sidebar_cursor(&root, cx),
            Some(TreeCursor::Pane("bp9".to_string())),
            "PageDown from the first row advances exactly 10 rows"
        );
        press(cx, "home");
        assert_eq!(
            sidebar_cursor(&root, cx),
            Some(TreeCursor::Header("ws-b".to_string())),
            "Home lands on the first row"
        );
        press(cx, "end");
        assert_eq!(
            sidebar_cursor(&root, cx),
            Some(TreeCursor::Pane("bp14".to_string())),
            "End lands on the last row"
        );
    }
);

crate::orion_test!(
    fn enter_activates_the_focused_pane_and_keeps_focus_in_the_tree(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use std::cell::RefCell;
        use std::rc::Rc;

        let (root, cx, fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        focus_tree(&root, cx);

        let events = Rc::new(RefCell::new(Vec::new()));
        let collected = events.clone();
        let subscription = cx.update(|_window, app| {
            app.subscribe(&root, move |_entity, event: &SidebarEvent, _cx| {
                collected.borrow_mut().push(event.clone());
            })
        });

        cx.update(|window, cx| window.press("up", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p3-focus-ring").is_some()),
            "Up from no cursor parks the cursor on the last visible pane"
        );
        cx.update(|window, cx| window.press("enter", cx));
        settle_focus(&root, cx);

        assert_eq!(
            focus_calls(&fixture),
            vec![(
                "POST".to_string(),
                "/api/pane/focus".to_string(),
                json!({ "pane_id": "p3" })
            )],
            "Enter activates the pane under the cursor"
        );
        assert!(
            events
                .borrow()
                .contains(&SidebarEvent::PaneFocused("p3".to_string())),
            "keyboard activation reports the same event as a click: {:?}",
            events.borrow()
        );
        assert_eq!(
            cx.update(|window, _| window.find("workspace-sidebar").focused()),
            Some(true),
            "keyboard activation leaves focus in the tree"
        );
        assert_eq!(
            cx.update(|window, _| window.find("sidebar-pane-p3").selected()),
            Some(true),
            "the activated pane and its workspace become selected"
        );
        assert_eq!(
            cx.update(|window, _| window.find("sidebar-workspace-ws-2").selected()),
            Some(true),
            "the activated pane's workspace is evident in the tree"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p3-focus-ring").is_some()),
            "the cursor ring stays on the activated pane"
        );
        drop(subscription);
    }
);

crate::orion_test!(
    fn enter_on_a_header_toggles_the_group(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        focus_tree(&root, cx);

        cx.update(|window, cx| window.press("down", cx));
        cx.update(|window, cx| window.press("enter", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
            "Enter collapses the group under the cursor"
        );
        assert!(
            cx.update(|window, _| window
                .try_find("sidebar-workspace-ws-1-focus-ring")
                .is_some()),
            "the cursor stays on the header"
        );

        cx.update(|window, cx| window.press("enter", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
            "Enter expands the group again"
        );
    }
);

crate::orion_test!(
    fn left_and_right_collapse_and_expand_the_group_under_the_cursor(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        focus_tree(&root, cx);

        cx.update(|window, cx| window.press("down", cx));
        cx.update(|window, cx| window.press("right", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
            "Right on an expanded group changes nothing"
        );
        assert!(
            cx.update(|window, _| window
                .try_find("sidebar-workspace-ws-1-focus-ring")
                .is_some()),
            "an ineffective collapse key leaves the cursor where it was"
        );

        cx.update(|window, cx| window.press("left", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
            "Left collapses the group under the cursor"
        );
        assert!(
            cx.update(|window, _| window
                .try_find("sidebar-workspace-ws-1-focus-ring")
                .is_some()),
            "the cursor stays on the header after collapsing"
        );

        cx.update(|window, cx| window.press("left", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
            "Left on an already collapsed group changes nothing"
        );
        assert!(
            cx.update(|window, _| window
                .try_find("sidebar-workspace-ws-1-focus-ring")
                .is_some()),
            "an ineffective Left keeps the cursor on the header"
        );

        cx.update(|window, cx| window.press("right", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
            "Right expands the group again"
        );

        cx.update(|window, cx| window.press("down", cx));
        cx.update(|window, cx| window.press("left", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
            "Left on a pane collapses its Workspace"
        );
        assert!(
            cx.update(|window, _| window
                .try_find("sidebar-workspace-ws-1-focus-ring")
                .is_some()),
            "the cursor moves to the group it just collapsed"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p3").is_some()),
            "another workspace stays expanded"
        );
    }
);

crate::orion_test!(
    fn the_cursor_scrolls_into_view_when_it_reaches_an_unrendered_row(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(many_panes_snapshot()));
        let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
        cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
        cx.update(|window, cx| window.render_frame(cx));
        focus_tree(&root, cx);

        cx.update(|window, cx| window.press("up", cx));
        cx.update(|window, cx| window.render_frame(cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p30-focus-ring").is_some()),
            "the cursor row is rendered after navigating to it"
        );
    }
);

crate::orion_test!(
    fn slash_and_ctrl_k_focus_search_from_another_view(cx: &mut gpui_kit::TestAppContext) {
        cx.update(crate::app::register_search_shortcuts);
        let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(tree_snapshot()));
        let (root, cx) = cx.add_window_view(|window, cx| ShortcutHarness {
            sidebar: cx.new(|cx| WorkspaceSidebar::new(window, cx)),
            other: cx.focus_handle(),
        });
        let sidebar = cx.update(|_, app| root.read(app).sidebar.clone());
        cx.update(|_, app| sidebar.update(app, |view, _cx| view.attach(runtime)));
        cx.update(|window, cx| window.render_frame(cx));

        let other = cx.update(|_, app| root.read(app).other.clone());
        for key in ["/", "secondary-k"] {
            cx.update(|window, app| other.focus(window, app));
            cx.update(|window, cx| window.press(key, cx));
            cx.update(|window, app| {
                let handle = root
                    .read(app)
                    .sidebar
                    .read(app)
                    .search_input
                    .read(app)
                    .focus_handle(app);
                assert!(
                    handle.is_focused(window),
                    "{key} focuses the sidebar search input"
                );
            });
        }
    }
);
