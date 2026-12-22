use super::*;

crate::orion_test!(
    fn escape_closes_the_open_menu_without_clearing_search(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        type_query(cx, "build");

        cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
        cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
        assert!(
            cx.update(|window, _| row_menu_open(window)),
            "the row menu is open"
        );

        // The framework popup owns focus while open, so Escape is its
        // innermost dismissal target.
        cx.update(|window, cx| window.press("escape", cx));

        assert!(
            cx.update(|window, _| !row_menu_open(window)),
            "Escape closes the open menu"
        );
        assert_eq!(
            cx.update(|_, app| root.read(app).open_menu.clone()),
            None,
            "the open-menu mirror is cleared"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some())
                && cx.update(|window, _| window.try_find("sidebar-pane-p2").is_none()),
            "the search query survives: the filtered view is unchanged"
        );
        assert_eq!(
            cx.update(|window, _| window.find("workspace-sidebar").focused()),
            Some(true),
            "Escape keeps focus in the tree"
        );
    }
);

crate::orion_test!(
    fn escape_with_focus_on_a_menu_item_closes_only_the_menu(cx: &mut gpui_kit::TestAppContext) {
        let (_root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        type_query(cx, "build");

        cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
        cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
        assert!(
            cx.update(|window, _| window
                .within("popup-menu")
                .try_find_by_label("Rename")
                .is_some()),
            "the menu item is rendered"
        );

        // The framework menu owns focus when it opens, and its items are
        // reached with the arrow keys rather than Tab focus.
        assert_eq!(
            cx.update(|window, _| window.find("popup-menu").focused()),
            Some(true),
            "keyboard focus is inside the menu"
        );
        cx.update(|window, cx| window.press("down", cx));
        assert_eq!(
            cx.update(|window, _| window
                .within("popup-menu")
                .find_by_label("Rename")
                .selected()),
            Some(true),
            "the first menu item is keyboard-reachable"
        );
        assert!(
            cx.update(|window, _| row_menu_open(window)),
            "moving the selection does not close the menu"
        );

        cx.update(|window, cx| window.press("escape", cx));
        assert!(
            cx.update(|window, _| !row_menu_open(window)),
            "Escape from the menu closes the menu"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some())
                && cx.update(|window, _| window.try_find("sidebar-pane-p2").is_none()),
            "the search query survives an Escape routed through the menu"
        );
    }
);

crate::orion_test!(
    fn outside_click_closes_the_menu_and_menu_items_still_work(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        let (events, subscription) = collect_events(&root, cx);

        cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
        cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
        assert!(
            cx.update(|window, _| row_menu_open(window)),
            "the row menu is open"
        );

        // A click on another row is outside the menu: the menu closes
        // and the row still focuses its pane.
        cx.update(|window, cx| window.click("sidebar-pane-p2", cx));
        settle_focus(&root, cx);
        assert!(
            cx.update(|window, _| !row_menu_open(window)),
            "clicking another row closes the open menu"
        );
        assert!(
            events
                .borrow()
                .contains(&SidebarEvent::PaneFocused("p2".to_string())),
            "the other row's click still focuses its pane: {:?}",
            events.borrow()
        );

        // A click on the sidebar chrome (outside any row) also closes it.
        cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
        cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
        assert!(
            cx.update(|window, _| row_menu_open(window)),
            "the row menu reopened"
        );
        cx.update(|window, cx| window.click("workspace-sidebar", cx));
        assert!(
            cx.update(|window, _| !row_menu_open(window)),
            "clicking the sidebar root closes the open menu"
        );

        // Menu items still render and fire: Rename opens the inline
        // editor instead of being dismissed by the outside click.
        cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
        cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
        cx.update(|window, cx| click_menu_item(window, "Rename", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1-rename-input").is_some()),
            "the Rename menu item opens the inline editor"
        );
        cx.update(|window, cx| {
            window.click("sidebar-pane-p1-rename-input", cx);
            window.press("escape", cx);
        });
        assert!(
            route_calls(&fixture, "/api/pane/rename").is_empty(),
            "cancelling the rename sends no rename request"
        );

        // And the menu Close item still closes its (settled) pane.
        cx.update(|window, cx| window.hover("sidebar-pane-p3", cx));
        cx.update(|window, cx| window.click("sidebar-pane-p3-menu", cx));
        cx.update(|window, cx| click_menu_item(window, "Close", cx));
        assert_eq!(
            route_calls(&fixture, "/api/pane/close"),
            vec![(
                "POST".to_string(),
                "/api/pane/close".to_string(),
                json!({ "pane_id": "p3" })
            )],
            "the menu Close item still fires its close action"
        );
        drop(subscription);
    }
);

crate::orion_test!(
    fn open_menu_does_not_resurrect_after_its_group_collapses(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
        cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
        assert!(
            cx.update(|window, _| row_menu_open(window)),
            "the row menu is open"
        );
        assert_eq!(
            cx.update(|_, app| root.read(app).open_menu.clone()),
            Some(RowTarget::Pane("p1".to_string())),
            "the open-menu mirror tracks the open row"
        );

        // Collapse the group programmatically: no outside click
        // dismisses the popover, so p1 leaves the tree and its
        // popover unmounts silently (no `on_open_change`). The
        // mirror must be pruned, not left to resurrect.
        cx.update(|_, app| {
            root.update(app, |view, cx| view.toggle_workspace("ws-1", cx));
        });
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            cx.update(|_, app| root.read(app).open_menu.clone()),
            None,
            "the mirror clears when its row leaves the tree"
        );

        cx.update(|_, app| {
            root.update(app, |view, cx| view.toggle_workspace("ws-1", cx));
        });
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            cx.update(|_, app| root.read(app).open_menu.clone()),
            None,
            "re-expanding does not resurrect the open menu"
        );
        assert!(
            cx.update(|window, _| !row_menu_open(window)),
            "no row menu is showing"
        );
    }
);

crate::orion_test!(
    fn open_menu_does_not_resurrect_after_scrolling_offscreen(cx: &mut gpui_kit::TestAppContext) {
        let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(many_panes_snapshot()));
        let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
        cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
        cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
        assert!(
            cx.update(|window, _| row_menu_open(window)),
            "the row menu is open on the first pane"
        );
        assert_eq!(
            cx.update(|_, app| root.read(app).open_menu.clone()),
            Some(RowTarget::Pane("p1".to_string())),
            "the open-menu mirror tracks the open row"
        );

        // Scroll to the end: p1 leaves the virtualized range and
        // its popover unmounts silently (no `on_open_change`).
        // Both mirrors must clear.
        cx.update(|_, app| {
            root.update(app, |view, _cx| {
                view.scroll.scroll_to_item(29, ScrollStrategy::Top);
            });
        });
        cx.update(|window, cx| window.render_frame(cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
            "the open row scrolled out of the rendered range"
        );
        assert_eq!(
            cx.update(|_, app| root.read(app).open_menu.clone()),
            None,
            "the open-menu mirror clears when its row scrolls away"
        );
        assert_eq!(
            cx.update(|_, app| root.read(app).hovered_row.clone()),
            None,
            "the hover mirror clears when its row scrolls away"
        );

        // Scrolling back must not resurrect the menu.
        cx.update(|_, app| {
            root.update(app, |view, _cx| {
                view.scroll.scroll_to_item(0, ScrollStrategy::Top);
            });
        });
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            cx.update(|_, app| root.read(app).open_menu.clone()),
            None,
            "scrolling back does not resurrect the open menu"
        );
        assert!(
            cx.update(|window, _| !row_menu_open(window)),
            "no row menu is showing"
        );
    }
);

crate::orion_test!(
    fn row_menus_offer_only_rename_and_close(cx: &mut gpui_kit::TestAppContext) {
        let (_root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        for (row, menu, offers_terminal) in [
            ("sidebar-pane-p1", "sidebar-pane-p1-menu", false),
            (
                "sidebar-workspace-ws-1",
                "sidebar-workspace-ws-1-menu",
                true,
            ),
        ] {
            assert!(cx.update(|window, _| window.try_find(row).is_some()));
            cx.update(|window, cx| window.hover(row, cx));
            cx.update(|window, cx| window.click(menu, cx));
            assert!(
                cx.update(|window, _| window
                    .within("popup-menu")
                    .try_find_by_label("Rename")
                    .is_some()),
                "the {row} menu offers Rename"
            );
            assert!(
                cx.update(|window, _| window
                    .within("popup-menu")
                    .try_find_by_label("Close")
                    .is_some()),
                "the {row} menu offers Close"
            );
            assert_eq!(
                cx.update(|window, _| window
                    .within("popup-menu")
                    .try_find_by_label("New terminal here")
                    .is_some()),
                offers_terminal,
                "only a workspace row offers New terminal here ({row})"
            );
            assert!(
                cx.update(|window, _| window
                    .within("popup-menu")
                    .try_find_by_label("Duplicate")
                    .is_none()),
                "the {row} menu has no Duplicate item"
            );
            assert!(
                cx.update(|window, _| window
                    .within("popup-menu")
                    .try_find_by_label("Copy path")
                    .is_none()),
                "the {row} menu has no Copy path item"
            );
            assert!(
                cx.update(|window, _| window.try_find(format!("{row}-drag-handle")).is_none()),
                "the {row} row has no drag handle"
            );
            // Moving the pointer into the overlay menu leaves the row,
            // yet the open menu keeps its controls revealed.
            cx.update(|window, cx| window.hover("popup-menu", cx));
            assert!(
                cx.update(|window, _| window.find(menu).visible()),
                "the {row} controls stay revealed while its menu is open"
            );
            cx.update(|window, cx| window.click(menu, cx));
            assert!(
                cx.update(|window, _| !row_menu_open(window)),
                "the {row} menu closes from its trigger"
            );
        }
    }
);

crate::orion_test!(
    fn workspace_menu_new_terminal_creates_a_pane_in_its_workspace(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (root, cx, fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        let (events, subscription) = collect_events(&root, cx);

        cx.update(|window, cx| window.hover("sidebar-workspace-ws-1", cx));
        cx.update(|window, cx| window.click("sidebar-workspace-ws-1-menu", cx));
        cx.update(|window, cx| click_menu_item(window, "New terminal here", cx));

        let calls = route_calls(&fixture, "/api/tab/create");
        assert_eq!(calls.len(), 1, "one tab-create request: {calls:?}");
        assert_eq!(
            calls[0].2.get("workspace_id").and_then(Value::as_str),
            Some("ws-1"),
            "the new terminal lands in the row's workspace"
        );
        assert!(
            events
                .borrow()
                .contains(&SidebarEvent::PaneCreated("ws-1".to_string())),
            "the created pane is reported to the app: {:?}",
            events.borrow()
        );
        drop(subscription);
    }
);

crate::orion_test!(
    fn inline_rename_commits_through_the_existing_route(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        let (events, subscription) = collect_events(&root, cx);

        cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
        cx.update(|window, cx| window.click("sidebar-pane-p1-menu", cx));
        cx.update(|window, cx| click_menu_item(window, "Rename", cx));
        cx.update(|window, cx| {
            window.click("sidebar-pane-p1-rename-input", cx);
            for _ in 0..5 {
                window.press("backspace", cx);
            }
            window.input("Renamed Build", cx);
            window.press("enter", cx);
        });

        assert_eq!(
            route_calls(&fixture, "/api/pane/rename"),
            vec![(
                "POST".to_string(),
                "/api/pane/rename".to_string(),
                json!({ "pane_id": "p1", "label": "Renamed Build" })
            )],
            "Enter sends the pane rename through the existing route"
        );
        assert!(
            events
                .borrow()
                .contains(&SidebarEvent::PaneRenamed("p1".to_string())),
            "the rename is reported to the app"
        );
        drop(subscription);
    }
);

crate::orion_test!(
    fn escape_cancels_inline_rename_without_a_request(cx: &mut gpui_kit::TestAppContext) {
        let (_root, cx, fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| window.hover("sidebar-workspace-ws-1", cx));
        cx.update(|window, cx| window.click("sidebar-workspace-ws-1-menu", cx));
        cx.update(|window, cx| click_menu_item(window, "Rename", cx));
        cx.update(|window, cx| {
            window.click("sidebar-workspace-ws-1-rename-input", cx);
            window.input("Discarded", cx);
            window.press("escape", cx);
        });

        assert!(
            route_calls(&fixture, "/api/workspace/rename").is_empty(),
            "Escape sends no rename request"
        );
        assert_eq!(
            cx.update(|window, _| window
                .find("sidebar-workspace-ws-1")
                .label()
                .map(str::to_string)),
            Some("Orion".to_string()),
            "the workspace header row still names itself after the cancelled rename"
        );
    }
);

crate::orion_test!(
    fn closing_a_settled_pane_needs_no_confirmation(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        let (events, subscription) = collect_events(&root, cx);

        cx.update(|window, cx| window.hover("sidebar-pane-p3", cx));
        cx.update(|window, cx| window.click("sidebar-pane-p3-menu", cx));
        cx.update(|window, cx| click_menu_item(window, "Close", cx));

        assert_eq!(
            route_calls(&fixture, "/api/pane/close"),
            vec![(
                "POST".to_string(),
                "/api/pane/close".to_string(),
                json!({ "pane_id": "p3" })
            )],
            "a settled pane closes without a dialog"
        );
        assert!(
            events
                .borrow()
                .contains(&SidebarEvent::PaneClosed("p3".to_string())),
            "the close is reported to the app"
        );
        drop(subscription);
    }
);

crate::orion_test!(
    fn closing_a_running_pane_asks_for_confirmation_first(cx: &mut gpui_kit::TestAppContext) {
        let fixture = Arc::new(TreeFixture::new(tree_snapshot()));
        let runtime: Arc<dyn Runtime> = fixture.clone();
        // The confirmation is a Root-owned overlay, so the sidebar is
        // opened under a kit Root, as production's `gpui_kit::open_window`
        // puts it, instead of as a bare test-window root.
        let window = cx.open_window(size(px(1000.0), px(800.0)), |window, cx| {
            let sidebar = cx.new(|cx| WorkspaceSidebar::new(window, cx));
            sidebar.update(cx, |sidebar, _cx| sidebar.attach(runtime.clone()));
            gpui_kit::base::Root::new(sidebar, window, cx)
        });
        let handle: AnyWindowHandle = window.into();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        let _ = cx.update_window(handle, |_, window, cx| {
            window.hover("sidebar-pane-p1", cx);
            window.click("sidebar-pane-p1-menu", cx)
        });
        let _ = cx.update_window(handle, |_, window, cx| click_menu_item(window, "Close", cx));
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("Close running agent?")
                .is_some())
                .expect("the sidebar window"),
            "a running pane asks for confirmation"
        );
        assert!(
            route_calls(&fixture, "/api/pane/close").is_empty(),
            "a running pane waits for the confirmation instead of closing"
        );
    }
);

crate::orion_test!(
    fn closing_a_running_workspace_uses_the_session_confirmation(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let mut snapshot = tree_snapshot();
        snapshot["workspaces"][0]["agent_status"] = json!("working");
        let fixture = Arc::new(TreeFixture::new(snapshot));
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let window = cx.open_window(size(px(1000.0), px(800.0)), |window, cx| {
            let sidebar = cx.new(|cx| WorkspaceSidebar::new(window, cx));
            sidebar.update(cx, |sidebar, _cx| sidebar.attach(runtime.clone()));
            gpui_kit::base::Root::new(sidebar, window, cx)
        });
        let handle: AnyWindowHandle = window.into();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        let _ = cx.update_window(handle, |_, window, cx| {
            window.hover("sidebar-workspace-ws-1", cx);
            window.click("sidebar-workspace-ws-1-menu", cx)
        });
        let _ = cx.update_window(handle, |_, window, cx| click_menu_item(window, "Close", cx));
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("Close running session?")
                .is_some())
                .expect("the sidebar window"),
            "a running workspace asks for confirmation"
        );
        assert!(
            route_calls(&fixture, "/api/workspace/close").is_empty(),
            "a running workspace waits for the confirmation instead of closing"
        );
    }
);
