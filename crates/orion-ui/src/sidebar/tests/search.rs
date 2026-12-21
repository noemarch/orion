use super::*;

crate::orion_test!(
    fn search_filters_panes_by_title_cwd_and_shell(cx: &mut gpui_kit::TestAppContext) {
        let (_root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        type_query(cx, "BUILD");
        assert!(cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()));
        assert!(cx.update(|window, _| window.try_find("sidebar-pane-p2").is_none()));
        assert!(cx.update(|window, _| window.try_find("sidebar-pane-p3").is_none()));

        cx.update(|window, cx| window.click("sidebar-search-clear", cx));
        type_query(cx, "orion/docs");
        assert!(cx.update(|window, _| window.try_find("sidebar-pane-p2").is_some()));
        assert!(cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()));

        cx.update(|window, cx| window.click("sidebar-search-clear", cx));
        type_query(cx, "bash");
        assert!(cx.update(|window, _| window.try_find("sidebar-pane-p3").is_some()));
        assert!(cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()));
    }
);

crate::orion_test!(
    fn search_expands_matching_groups_only_in_the_filtered_view(cx: &mut gpui_kit::TestAppContext) {
        let (_root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| window.click("sidebar-workspace-ws-1", cx));
        assert!(cx.update(|window, _| window.try_find("sidebar-pane-p2").is_none()));

        type_query(cx, "review");
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p2").is_some()),
            "a matching group expands while filtering"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
            "non-matching panes stay hidden"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-workspace-ws-2").is_none()),
            "empty groups are hidden"
        );

        cx.update(|window, cx| window.click("sidebar-workspace-ws-1", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p2").is_some()),
            "a header click cannot change collapse state while filtering"
        );

        cx.update(|window, cx| window.click("sidebar-search-clear", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p2").is_none()),
            "the stored collapse choice returns unchanged"
        );
    }
);

crate::orion_test!(
    fn search_keeps_selection_and_offers_a_clearable_empty_state(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (_root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            cx.update(|window, _| window.find("sidebar-pane-p1").selected()),
            Some(true)
        );

        type_query(cx, "deploy");
        assert_eq!(
            cx.update(|window, _| window.find("sidebar-pane-p3").selected()),
            Some(false),
            "a result is not selected automatically"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
            "the selected pane can be filtered out"
        );

        cx.update(|window, cx| window.click("sidebar-search-clear", cx));
        type_query(cx, "nothing-matches");
        let _ = cx.update(|window, _| window.find_by_label("No panes match that search."));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-empty-clear").is_some()),
            "the empty state has a Clear control"
        );

        cx.update(|window, cx| window.click("sidebar-empty-clear", cx));
        assert_eq!(
            cx.update(|window, _| window.find("sidebar-pane-p1").selected()),
            Some(true),
            "clearing restores the original selection"
        );
    }
);

crate::orion_test!(
    fn escape_clears_search_and_returns_focus_to_the_tree(cx: &mut gpui_kit::TestAppContext) {
        let (_root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        type_query(cx, "bash");
        assert!(cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()));

        cx.update(|window, cx| window.press("escape", cx));
        assert!(cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()));
        assert_eq!(
            cx.update(|window, _| window.find("workspace-sidebar").focused()),
            Some(true),
            "Escape hands focus back to the tree"
        );
    }
);

crate::orion_test!(
    fn navigation_and_activation_respect_the_search_filter(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        type_query(cx, "bash");
        focus_tree(&root, cx);

        cx.update(|window, cx| window.press("down", cx));
        assert!(
            cx.update(|window, _| window
                .try_find("sidebar-workspace-ws-2-focus-ring")
                .is_some()),
            "the cursor walks the filtered header"
        );
        cx.update(|window, cx| window.press("down", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p3-focus-ring").is_some()),
            "the cursor walks the filtered pane"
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
            "Enter activates only the visible pane"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
            "a hidden pane is never activated"
        );
        assert_eq!(
            cx.update(|window, _| window.find("workspace-sidebar").focused()),
            Some(true),
            "focus stays in the tree while filtering"
        );
    }
);

crate::orion_test!(
    fn collapse_keys_do_not_change_hidden_state_while_filtering(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        type_query(cx, "orion");
        focus_tree(&root, cx);

        cx.update(|window, cx| window.press("down", cx));
        cx.update(|window, cx| window.press("left", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some())
                && cx.update(|window, _| window.try_find("sidebar-pane-p2").is_some()),
            "collapse keys have no visible effect while filtering"
        );
        assert!(
            cx.update(|window, _| window
                .try_find("sidebar-workspace-ws-1-focus-ring")
                .is_some()),
            "ineffective collapse keys leave the cursor on the header"
        );

        cx.update(|window, cx| window.click("sidebar-search-clear", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some())
                && cx.update(|window, _| window.try_find("sidebar-pane-p2").is_some()),
            "clearing the query restores the unchanged layout"
        );

        type_query(cx, "orion");
        focus_tree(&root, cx);
        cx.update(|window, cx| window.press("down", cx));
        cx.update(|window, cx| window.press("enter", cx));
        cx.update(|window, cx| window.click("sidebar-search-clear", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some())
                && cx.update(|window, _| window.try_find("sidebar-pane-p2").is_some()),
            "Enter on a filtered header leaves stored collapse state alone"
        );
    }
);

crate::orion_test!(
    fn escape_from_the_tree_clears_search_and_keeps_tree_focus(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        type_query(cx, "bash");
        focus_tree(&root, cx);

        cx.update(|window, cx| window.press("escape", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
            "Escape from the tree clears the query"
        );
        assert_eq!(
            cx.update(|window, _| window.find("workspace-sidebar").focused()),
            Some(true),
            "Escape keeps focus in the tree"
        );
    }
);
