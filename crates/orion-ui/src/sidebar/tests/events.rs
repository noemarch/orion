use super::*;
use crate::session_status;
use crate::sidebar::model::thread_matches;
use crate::theme::Theme;
use gpui_kit::rgb;
use orion_core::protocol::AgentStatus;

#[::core::prelude::v1::test]
fn truncate_middle_keeps_both_ends() {
    assert_eq!(truncate_middle("short", 12), "short");
    assert_eq!(truncate_middle("abcdef", 3), "a…f");
    assert_eq!(truncate_middle("abcdefgh", 5), "ab…gh");
    assert_eq!(
        truncate_middle("C:\\rust-projects\\orion", 10),
        "C:\\…\\orion"
    );
}

#[::core::prelude::v1::test]
fn pane_location_line_middle_truncates_worktree_and_keeps_branch() {
    let panes = serde_json::json!([{
        "pane_id": "p1",
        "cwd": "/work/orion",
        "worktree_path": "C:/work/orion-wt",
        "git_branch": "feature/checkout-flow-v2",
    }]);
    assert_eq!(
        pane_location_line(panes.as_array(), "p1", "Orion"),
        "C:/work/orion-wt · feature/checkout-flow-v2",
        "a 16-char worktree fits the 24-char location budget untruncated"
    );
}

crate::orion_test!(
    fn pane_second_line_names_branch_worktree_and_model_state(cx: &mut gpui_kit::TestAppContext) {
        let mut snapshot = tree_snapshot();
        snapshot["panes"][0]["worktree_path"] = json!("C:/work/orion-wt");
        snapshot["panes"][0]["git_branch"] = json!("feature/checkout-flow-v2");
        snapshot["panes"][0]["model"] = json!("claude-sonnet-4-5");
        let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(snapshot));
        let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
        cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
        cx.update(|window, cx| window.render_frame(cx));

        let row = cx.update(|window, _| window.find("sidebar-pane-p1"));
        assert_eq!(
            row.label(),
            Some("Build"),
            "the pane row names itself by its title, not its status line"
        );
        assert_eq!(
                row.description(),
                Some("working · C:/work/orion-wt · feature/checkout-flow-v2"),
                "the row's second line (worktree within the 24-char budget and exact branch) is its description"
            );
        assert!(
            cx.update(|window, _| window.try_find_by_label("claude-sonnet-4-5"))
                .is_some(),
            "the row renders the explicitly reported model"
        );
        assert_eq!(
            cx.update(|window, _| window.find_all_by_label("model unavailable").len()),
            2,
            "panes without a reported model show the plain-language unavailable state"
        );
    }
);

#[::core::prelude::v1::test]
fn location_lines_use_the_wider_path_budget() {
    let long_path = "C:\\rust-projects\\orion\\worktree-alpha";
    let panes = serde_json::json!([{
        "pane_id": "p1",
        "cwd": "/work/orion",
        "worktree_path": long_path,
        "git_branch": "feature/x",
    }]);
    assert_eq!(
        pane_location_line(panes.as_array(), "p1", "Orion"),
        "C:\\rust-…\\worktree-alpha · feature/x",
        "pane location truncates at 24 chars, keeping the final segment"
    );

    let thread = ThreadEntry::parse(&json!({
        "id": "th-1", "project_id": "pr-1", "label": "Build",
        "worktree_path": long_path, "branch": "thread/build", "pane": null
    }))
    .expect("a thread row");
    assert_eq!(
        thread.location_line(),
        "thread/build · C:\\rust-…\\worktree-alpha",
        "thread location uses the same 24-char budget"
    );
}

#[::core::prelude::v1::test]
fn status_parses_wire_names() {
    assert_eq!(parse_status(Some("working")), AgentStatus::Working);
    assert_eq!(parse_status(Some("blocked")), AgentStatus::Blocked);
    assert_eq!(parse_status(Some("done")), AgentStatus::Done);
    assert_eq!(parse_status(Some("error")), AgentStatus::Error);
    assert_eq!(parse_status(Some("idle")), AgentStatus::Idle);
    assert_eq!(parse_status(None), AgentStatus::Unknown);
}

#[::core::prelude::v1::test]
fn status_dot_uses_theme_tokens_not_rose() {
    // Agent states never resolve to the chrome accent or the primary
    // fill; Working is the pulsing neutral-white dot.
    let theme = Theme::dark();
    for status in [
        AgentStatus::Idle,
        AgentStatus::Working,
        AgentStatus::Blocked,
        AgentStatus::Done,
        AgentStatus::Error,
    ] {
        let color = session_status::badge_color(session_status::state_of(status), &theme, 8);
        assert_ne!(color, theme.accent, "{:?} must not be the accent", status);
        assert_ne!(color, theme.primary, "{:?} must not be the primary", status);
    }
    assert_eq!(
        session_status::badge_color(session_status::state_of(AgentStatus::Working), &theme, 8),
        theme.status_working
    );
    assert_eq!(
        session_status::badge_color(session_status::state_of(AgentStatus::Working), &theme, 8),
        rgb(0xececec)
    );
}

#[::core::prelude::v1::test]
fn thread_rows_parse_the_list_route_and_describe_their_location() {
    let row = json!({
        "id": "th-1", "project_id": "pr-1", "project_label": "Orion",
        "label": "Build", "worktree_path": "/work/orion/.orion/threads/build",
        "branch": "thread/build",
        "pane": {
            "pane_id": "pane-th", "status": "working", "model": "opus",
            "agent": "claude", "agent_label": "Claude Code"
        }
    });
    let thread = ThreadEntry::parse(&row).expect("a thread row");
    assert_eq!(thread.id, "th-1");
    assert_eq!(thread.project_id, "pr-1");
    assert_eq!(thread.project_label, "Orion");
    assert_eq!(thread.label, "Build");
    assert_eq!(thread.pane_id.as_deref(), Some("pane-th"));
    assert_eq!(thread.status, AgentStatus::Working);
    assert_eq!(thread.model.as_deref(), Some("opus"));
    assert_eq!(thread.agent.as_deref(), Some("Claude Code"));
    assert!(thread.location_line().contains("thread/build"));
    assert!(thread_matches(&thread, "orion"));
    assert!(thread_matches(&thread, "build"));
    assert!(!thread_matches(&thread, "unrelated"));

    let plain = ThreadEntry::parse(&json!({
        "id": "th-2", "project_id": "pr-2", "label": "Scratch", "pane": null
    }))
    .expect("a thread row without a pane");
    assert_eq!(plain.project_label, "Project");
    assert!(plain.pane_id.is_none());
    assert_eq!(plain.status, AgentStatus::Idle);
    assert!(plain.location_line().is_empty());
    assert!(ThreadEntry::parse(&json!({ "project_id": "pr-1" })).is_none());
}

crate::orion_test!(
    fn branch_count_counts_distinct_nonempty_thread_branches(cx: &mut gpui_kit::TestAppContext) {
        // No threads answered yet: the count is zero, so the status bar
        // omits the segment entirely.
        let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
        assert_eq!(
            cx.update(|_, app| root.read(app).branch_count()),
            0,
            "no threads, no branches"
        );

        let fixture = Arc::new(TreeFixture::new(json!({
            "workspaces": [], "tabs": [], "panes": [], "focused_pane_id": null,
        })));
        fixture.answer_threads(json!({ "threads": [
                { "id": "th-1", "project_id": "pr-1", "label": "One",
                  "branch": "thread/build", "pane": null },
                { "id": "th-2", "project_id": "pr-1", "label": "Two",
                  "branch": "thread/build", "pane": null },
                { "id": "th-3", "project_id": "pr-1", "label": "Three",
                  "branch": "feature/checkout", "pane": null },
                { "id": "th-4", "project_id": "pr-1", "label": "Four",
                  "branch": "", "pane": null },
                { "id": "th-5", "project_id": "pr-1", "label": "Five", "pane": null },
            ] }));
        let runtime: Arc<dyn Runtime> = fixture;
        let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
        cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
        cx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            cx.update(|_, app| root.read(app).branch_count()),
            2,
            "duplicates, an empty name and a missing branch never count"
        );
    }
);

crate::orion_test!(
    fn thread_row_trailing_joins_the_snapshot_panes_age(cx: &mut gpui_kit::TestAppContext) {
        let started = chrono::Utc::now() - chrono::Duration::minutes(2);
        let snapshot = json!({
            "workspaces": [{
                "workspace_id": "th-1", "label": "Build", "active_tab_id": "tab-th",
                "focused": true, "agent_status": "working"
            }],
            "tabs": [{
                "tab_id": "tab-th", "workspace_id": "th-1", "label": "main",
                "pane_ids": ["pane-th"], "active_pane_id": "pane-th",
                "focused": true, "agent_status": "working"
            }],
            "panes": [{
                "pane_id": "pane-th", "workspace_id": "th-1", "tab_id": "tab-th",
                "label": "Build", "display_agent": "claude", "cwd": "/work/orion",
                "agent_status": "working", "focused": true,
                "started_at": started.to_rfc3339()
            }],
            "focused_pane_id": "pane-th",
        });
        let fixture = Arc::new(TreeFixture::new(snapshot));
        fixture.answer_threads(json!({ "threads": [{
                "id": "th-1", "project_id": "pr-1", "project_label": "Orion",
                "label": "Build",
                "pane": {
                    "pane_id": "pane-th", "status": "working", "model": "opus",
                    "agent": "claude", "agent_label": "Claude Code"
                }
            }] }));
        let runtime: Arc<dyn Runtime> = fixture;
        let (_root, cx) = cx.add_window_view(WorkspaceSidebar::new);
        cx.update(|_, app| _root.update(app, |view, _cx| view.attach(runtime)));
        cx.update(|window, cx| window.render_frame(cx));

        assert!(
            cx.update(|window, _| window.try_find_by_label("opus · 2m").is_some()),
            "the thread trailing joins model and the snapshot pane's age"
        );
        let row = cx.update(|window, _| window.find("sidebar-thread-th-1"));
        assert_eq!(
            row.label(),
            Some("Build"),
            "the thread row names itself by its label, not its status line"
        );
    }
);

crate::orion_test!(
    fn sidebar_settings_icon_reports_open_settings(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        let (events, subscription) = collect_events(&root, cx);

        cx.update(|window, cx| window.click("sidebar-settings", cx));
        assert!(
            events
                .borrow()
                .iter()
                .any(|event| matches!(event, SidebarEvent::OpenSettings(_))),
            "the settings icon asks the app to open Settings"
        );
        assert!(
            events
                .borrow()
                .iter()
                .any(|event| matches!(event, SidebarEvent::OpenSettings(Some(_)))),
            "the settings icon passes its focus so Settings can restore it"
        );
        drop(subscription);
    }
);

crate::orion_test!(
    fn lens_controls_left_the_sidebar_chrome(cx: &mut gpui_kit::TestAppContext) {
        let (_root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        for id in [
            "sidebar-terminal-toolbar",
            "sidebar-terminal-footer",
            "sidebar-chat-footer",
        ] {
            assert!(
                cx.update(|window, _| window.try_find(id).is_none()),
                "{id} is no longer in the sidebar chrome"
            );
        }
        assert!(
            cx.update(|window, _| window.try_find("sidebar-new-workspace").is_some()),
            "the Projects section owns the single new-workspace control"
        );
    }
);

crate::orion_test!(
    fn footer_settings_reports_open_settings(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        let (events, subscription) = collect_events(&root, cx);

        cx.update(|window, cx| window.click("sidebar-settings", cx));
        assert!(
            events
                .borrow()
                .iter()
                .any(|event| matches!(event, SidebarEvent::OpenSettings(_))),
            "the footer settings control asks the app to open settings"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-help").is_none()),
            "the footer help control is gone"
        );
        drop(subscription);
    }
);

crate::orion_test!(
    fn projects_plus_emits_new_workspace_without_creating_a_tab(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        let (events, subscription) = collect_events(&root, cx);

        cx.update(|window, cx| window.click("sidebar-new-workspace", cx));

        assert_eq!(
            events
                .borrow()
                .iter()
                .filter(|event| matches!(event, SidebarEvent::NewWorkspace))
                .count(),
            1,
            "the plus control asks the app for a new workspace"
        );
        assert!(
            route_calls(&fixture, "/api/tab/create").is_empty(),
            "the plus control creates no tab"
        );
        drop(subscription);
    }
);
