use super::*;

crate::orion_test!(
    fn sidebar_renders_empty_state_without_panic(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{point, size};
        let cx = cx.add_empty_window();
        cx.draw(
            point(px(0.), px(0.)),
            size(px(264.), px(800.)),
            |window, cx| {
                cx.new(|cx| WorkspaceSidebar::new(window, cx))
                    .into_any_element()
            },
        );
    }
);

crate::orion_test!(
    fn the_sidebar_renders_a_fixture_snapshot_with_stable_rows(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        use orion_core::runtime::PaneHandle;
        use orion_core::FrameSink;
        use std::cell::RefCell;
        use std::rc::Rc;

        struct FixtureRuntime {
            snapshot: Value,
        }

        impl Runtime for FixtureRuntime {
            fn identity(&self) -> Value {
                json!({ "version": "fixture", "protocol": 1 })
            }

            fn http(&self, method: &str, path: &str, _body: &Value) -> (u16, Value) {
                if method == "GET" && path == "/api/session" {
                    return (200, json!({ "snapshot": self.snapshot }));
                }
                (200, Value::Null)
            }

            fn pane_by_id(&self, _pane_id: &str) -> Option<Arc<dyn PaneHandle>> {
                None
            }

            fn connect(&self, _sink: FrameSink) -> String {
                "fixture".to_string()
            }

            fn send_to(&self, _connection: &str, _frame: Value) {}

            fn disconnect(&self, _connection: &str) {}

            fn dispatch_from(
                &self,
                _connection: Option<&str>,
                _request: &Value,
            ) -> std::result::Result<Option<Value>, String> {
                Ok(None)
            }

            fn snapshot_value(&self) -> Value {
                self.snapshot.clone()
            }

            fn restore(&self) {}
        }

        let snapshot = json!({
            "workspaces": [{
                "workspace_id": "ws-1", "label": "Orion", "active_tab_id": "tab-1",
                "focused": true, "agent_status": "idle"
            }],
            "tabs": [{
                "tab_id": "tab-1", "workspace_id": "ws-1", "label": "main",
                "pane_ids": ["p1"], "active_pane_id": "p1", "focused": true,
                "agent_status": "idle"
            }],
            "panes": [{
                "pane_id": "p1", "workspace_id": "ws-1", "tab_id": "tab-1",
                "label": "Build", "display_agent": "claude", "cwd": "/work/orion",
                "agent_status": "idle", "focused": true
            }],
            "focused_pane_id": "p1",
        });
        let runtime: Arc<dyn Runtime> = Arc::new(FixtureRuntime { snapshot });
        let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
        cx.update(|_, app| {
            root.update(app, |view, _cx| view.attach(Arc::clone(&runtime)));
        });

        cx.update(|window, cx| window.render_frame(cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-workspace-ws-1").is_some()),
            "the fixture workspace is on screen"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
            "the fixture pane is on screen"
        );

        cx.update(|window, cx| window.render_frame(cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-workspace-ws-1").is_some()),
            "the workspace keeps its identity across renders"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
            "the pane keeps its identity across renders"
        );

        let events = Rc::new(RefCell::new(Vec::new()));
        let collected = events.clone();
        // The subscription must outlive the click, or the event goes nowhere.
        let subscription = cx.update(|_window, app| {
            app.subscribe(&root, move |_entity, event: &SidebarEvent, _cx| {
                collected.borrow_mut().push(event.clone());
            })
        });
        cx.update(|window, cx| window.click("sidebar-pane-p1", cx));
        assert!(
            events
                .borrow()
                .contains(&SidebarEvent::PaneFocused("p1".to_string())),
            "clicking the row reports its pane: {:?}",
            events.borrow()
        );
        drop(subscription);
    }
);

crate::orion_test!(
    fn threads_group_under_their_project_and_own_their_workspace_row(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::test::TestWindowExt;
        use std::cell::RefCell;
        use std::rc::Rc;

        let snapshot = json!({
            "workspaces": [
                {
                    "workspace_id": "th-1", "label": "Build", "active_tab_id": "tab-th",
                    "focused": true, "agent_status": "working"
                },
                {
                    "workspace_id": "ws-2", "label": "Other", "active_tab_id": "tab-2",
                    "focused": false, "agent_status": "idle"
                }
            ],
            "tabs": [
                {
                    "tab_id": "tab-th", "workspace_id": "th-1", "label": "main",
                    "pane_ids": ["pane-th"], "active_pane_id": "pane-th",
                    "focused": true, "agent_status": "working"
                },
                {
                    "tab_id": "tab-2", "workspace_id": "ws-2", "label": "main",
                    "pane_ids": ["pane-2"], "active_pane_id": "pane-2",
                    "focused": false, "agent_status": "idle"
                }
            ],
            "panes": [
                {
                    "pane_id": "pane-th", "workspace_id": "th-1", "tab_id": "tab-th",
                    "label": "Build", "display_agent": "claude", "cwd": "/work/orion",
                    "agent_status": "working", "focused": true,
                    "worktree_path": "/work/orion/.orion/threads/build",
                    "git_branch": "thread/build"
                },
                {
                    "pane_id": "pane-2", "workspace_id": "ws-2", "tab_id": "tab-2",
                    "label": "Other", "display_agent": "codex", "cwd": "/work/other",
                    "agent_status": "idle", "focused": false
                }
            ],
            "focused_pane_id": "pane-th",
        });
        let fixture = Arc::new(TreeFixture::new(snapshot));
        fixture.answer_threads(json!({ "threads": [{
                "id": "th-1", "project_id": "pr-1", "project_label": "Orion",
                "label": "Build", "worktree_path": "/work/orion/.orion/threads/build",
                "branch": "thread/build",
                "pane": {
                    "pane_id": "pane-th", "status": "working", "model": "opus",
                    "agent": "claude", "agent_label": "Claude Code"
                }
            }] }));
        let runtime: Arc<dyn Runtime> = fixture;
        let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
        cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
        cx.update(|window, cx| window.render_frame(cx));

        assert!(
            cx.update(|window, _| window.try_find("sidebar-project-pr-1").is_some()),
            "the project header is in the tree"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-thread-th-1").is_some()),
            "the thread row is in the tree"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-workspace-th-1").is_none()),
            "a thread's workspace does not repeat as a workspace row"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-workspace-ws-2").is_some()),
            "a workspace without a thread is still listed"
        );

        // One column inset, one indent step: a child row sits exactly one
        // spacing step right of its group header, and rows at the same depth
        // share the same leading edge.
        let leading = |cx: &mut gpui_kit::VisualTestContext, id: &'static str| {
            cx.update(|window, _| f32::from(window.find(id).bounds().origin.x))
        };
        let header = leading(cx, "sidebar-workspace-ws-2-state");
        let pane = leading(cx, "sidebar-pane-pane-2-state");
        let thread = leading(cx, "sidebar-thread-th-1-state");
        assert_eq!(
            pane - header,
            crate::theme::Theme::dark().space_3(),
            "a child row indents by exactly one owned step from its header"
        );
        assert_eq!(
            thread, pane,
            "a project thread and a workspace pane sit at the same depth"
        );

        let events = Rc::new(RefCell::new(Vec::new()));
        let collected = events.clone();
        let subscription = cx.update(|_window, app| {
            app.subscribe(&root, move |_entity, event: &SidebarEvent, _cx| {
                collected.borrow_mut().push(event.clone());
            })
        });
        cx.update(|window, cx| window.click("sidebar-thread-th-1", cx));
        assert!(
            events
                .borrow()
                .contains(&SidebarEvent::PaneFocused("pane-th".to_string())),
            "clicking a thread reports its pane: {:?}",
            events.borrow()
        );
        drop(subscription);
    }
);

crate::orion_test!(
    fn every_status_uses_the_shared_accessible_name(cx: &mut gpui_kit::TestAppContext) {
        let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(status_snapshot()));
        let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
        cx.update(|_, app| root.update(app, |view, _cx| view.attach(Arc::clone(&runtime))));
        cx.update(|window, cx| window.render_frame(cx));

        for label in ["Idle", "Working", "Waiting", "Done", "Error", "Starting"] {
            let _ = cx.update(|window, _| window.find_by_label(label));
        }
    }
);

crate::orion_test!(
    fn workspaces_group_their_panes_and_collapse_together(cx: &mut gpui_kit::TestAppContext) {
        let (_root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        for id in [
            "sidebar-workspace-ws-1",
            "sidebar-workspace-ws-2",
            "sidebar-pane-p1",
            "sidebar-pane-p2",
            "sidebar-pane-p3",
        ] {
            assert!(
                cx.update(|window, _| window.try_find(id).is_some()),
                "{id} is in the tree"
            );
        }
        let _ = cx.update(|window, _| window.find_by_label("2 working agents"));

        cx.update(|window, cx| window.click("sidebar-new-workspace", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
            "the create control does not collapse its group"
        );

        cx.update(|window, cx| window.click("sidebar-workspace-ws-1", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
            "collapsing a workspace hides its panes"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p2").is_none()),
            "every pane in the group is hidden"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p3").is_some()),
            "another workspace stays expanded"
        );
        let _ = cx.update(|window, _| window.find_by_label("2 working agents"));

        cx.update(|window, cx| window.click("sidebar-workspace-ws-1", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
            "the header expands its group again"
        );
    }
);

crate::orion_test!(
    fn pane_rows_name_status_and_show_a_monospace_subtitle(cx: &mut gpui_kit::TestAppContext) {
        let (_root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        for label in ["Working", "Waiting"] {
            assert!(
                cx.update(|window, _| window.try_find_by_label(label).is_some()),
                "the {label} status indicator is named"
            );
        }
        let shell_row = cx.update(|window, _| window.find("sidebar-pane-p3"));
        assert_eq!(
            shell_row.label(),
            Some("Deploy"),
            "the shell pane row names itself by its title"
        );
        assert_eq!(
            shell_row.description(),
            Some("/bin/bash"),
            "the shell path subtitle is the row's description"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p2-badge").is_some()),
            "the needs-input badge is present"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-status-section").is_none()),
            "the old Working and Settled sections are gone"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1-status").is_some()),
            "the left indicator owns the status"
        );
    }
);

crate::orion_test!(
    fn collapse_survives_sidebar_hide_and_show(cx: &mut gpui_kit::TestAppContext) {
        let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(tree_snapshot()));
        let (root, cx) = cx.add_window_view(|window, cx| MountHarness {
            sidebar: cx.new(|cx| WorkspaceSidebar::new(window, cx)),
            mounted: true,
        });
        let sidebar = cx.update(|_, app| root.read(app).sidebar.clone());
        cx.update(|_, app| {
            sidebar.update(app, |view, _cx| view.attach(Arc::clone(&runtime)));
        });
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| window.click("sidebar-workspace-ws-1", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
            "the header collapsed the group"
        );

        for mounted in [false, true] {
            cx.update(|_, app| {
                root.update(app, |harness, cx| {
                    harness.mounted = mounted;
                    cx.notify();
                });
            });
            cx.update(|window, cx| window.render_frame(cx));
        }
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_none()),
            "the collapse choice survives a hide/show cycle"
        );

        cx.update(|window, cx| window.click("sidebar-workspace-ws-1", cx));
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1").is_some()),
            "the header still expands the group"
        );
    }
);

crate::orion_test!(
    fn tree_rows_use_precomputed_header_and_pane_heights(cx: &mut gpui_kit::TestAppContext) {
        let (_root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        let header = cx.update(|window, _| {
            window
                .try_find("sidebar-workspace-ws-1")
                .expect("the header")
                .bounds()
        });
        let pane = cx.update(|window, _| {
            window
                .try_find("sidebar-pane-p1")
                .expect("the pane")
                .bounds()
        });
        assert_eq!(f32::from(header.size.height), 30.0);
        assert_eq!(f32::from(pane.size.height), 48.0);
    }
);

crate::orion_test!(
    fn project_first_rows_and_offline_warning(cx: &mut gpui_kit::TestAppContext) {
        let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(project_first_snapshot()));
        let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
        cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
        cx.update(|window, cx| window.render_frame(cx));

        let order = [
            "sidebar-workspace-ws-1",
            "sidebar-pane-p1",
            "sidebar-pane-p2",
            "sidebar-workspace-ws-2",
            "sidebar-pane-p3",
            "sidebar-pane-p4",
        ];
        let tops: Vec<f32> = order
            .iter()
            .map(|id| {
                f32::from(
                    cx.update(|window, _| {
                        window
                            .try_find(*id)
                            .unwrap_or_else(|| panic!("{id} is rendered"))
                    })
                    .bounds()
                    .origin
                    .y,
                )
            })
            .collect();
        assert!(
            tops.windows(2).all(|pair| pair[0] < pair[1]),
            "each project header precedes its panes: {tops:?}"
        );

        for id in [
            "sidebar-pane-p1",
            "sidebar-pane-p2",
            "sidebar-pane-p3",
            "sidebar-pane-p4",
        ] {
            let height = cx.update(|window, _| f32::from(window.find(id).bounds().size.height));
            assert_eq!(height, PANE_ROW_PX, "{id} keeps the 48px pane bound");
        }
        for id in ["sidebar-workspace-ws-1", "sidebar-workspace-ws-2"] {
            let height = cx.update(|window, _| f32::from(window.find(id).bounds().size.height));
            assert_eq!(height, HEADER_ROW_PX, "{id} keeps the 30px header bound");
        }
        cx.update(|window, cx| window.hover("sidebar-workspace-ws-1", cx));
        for id in [
            "sidebar-workspace-ws-1-menu",
            "sidebar-workspace-ws-1-close",
        ] {
            let height = cx.update(|window, _| f32::from(window.find(id).bounds().size.height));
            assert!(
                height <= HEADER_ROW_PX,
                "{id} fits inside the 30px header row, got {height}px"
            );
        }

        assert_eq!(
            cx.update(|window, _| window.find_all_by_role(gpui_kit::Role::TreeItem).len()),
            2,
            "exactly two project headers, no host group"
        );
        assert_eq!(
            cx.update(|window, _| window.find_all_by_role(gpui_kit::Role::Row).len()),
            4,
            "exactly four session rows, no host group"
        );
        let host_paths: Vec<String> = cx.update(|window, _| {
            window
                .elements()
                .iter()
                .map(|element| format!("{:?}", element.path()))
                .filter(|path| path.to_ascii_lowercase().contains("host"))
                .collect()
        });
        assert!(host_paths.is_empty(), "no host-group ids: {host_paths:?}");
        assert!(
            cx.update(|window, _| window.try_find("sidebar-titlebar").is_none()),
            "the sidebar carries no titlebar of its own; the app header owns the title row"
        );

        focus_tree(&root, cx);
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_some()),
            "the focused row owns the rose ring"
        );
        for id in [
            "sidebar-pane-p2-focus-ring",
            "sidebar-pane-p3-focus-ring",
            "sidebar-pane-p4-focus-ring",
            "sidebar-workspace-ws-1-focus-ring",
            "sidebar-workspace-ws-2-focus-ring",
        ] {
            assert!(
                cx.update(|window, _| window.try_find(id).is_none()),
                "{id} is absent"
            );
        }
        let ring_paths: Vec<String> = cx.update(|window, _| {
            window
                .elements()
                .iter()
                .map(|element| format!("{:?}", element.path()))
                .filter(|path| path.contains("focus-ring"))
                .collect()
        });
        assert_eq!(ring_paths.len(), 1, "one rose ring only: {ring_paths:?}");

        assert_eq!(
            cx.update(|window, _| {
                window
                    .elements()
                    .iter()
                    .filter(|element| {
                        element.role() == Some(gpui_kit::Role::Row)
                            && element.description() == Some("working")
                    })
                    .count()
            }),
            3,
            "three cached working rows carry 'working' as their description while online"
        );
        cx.update(|_, app| {
            root.update(app, |view, cx| {
                view.set_runtime_online(false, cx);
                view.refresh();
            });
        });
        cx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            cx.update(|window, _| {
                window
                    .elements()
                    .iter()
                    .filter(|element| {
                        element.role() == Some(gpui_kit::Role::Row)
                            && element.description() == Some("offline")
                    })
                    .count()
            }),
            4,
            "every pane row reads offline in its description when the runtime is unreachable"
        );
        assert_eq!(
            cx.update(|window, _| {
                window
                    .elements()
                    .iter()
                    .filter(|element| {
                        element.role() == Some(gpui_kit::Role::Row)
                            && element.description() == Some("working")
                    })
                    .count()
            }),
            0,
            "no cached working text survives the offline override"
        );
        assert_eq!(
            cx.update(|window, _| window.find_all("sidebar-offline-warning").len()),
            1,
            "exactly one offline warning id"
        );
        assert_eq!(
            cx.update(|window, _| window.find_all_by_role(gpui_kit::Role::Status).len()),
            1,
            "exactly one status live region announces the offline warning"
        );
        assert!(
            cx.update(|window, _| window.try_find_by_label("Runtime offline").is_some()),
            "the warning carries a plain-language accessible name"
        );
    }
);

crate::orion_test!(
    fn pane_rows_are_single_line(cx: &mut gpui_kit::TestAppContext) {
        let (_root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1-subtitle").is_none()),
            "the second status line is gone"
        );
    }
);

crate::orion_test!(
    fn runtime_status_region_is_persistent_and_swaps_content(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            cx.update(|window, _| window.find_all_by_role(gpui_kit::Role::Status).len()),
            1,
            "the status live region stays mounted while the runtime is online"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-runtime-status").is_some()),
            "the persistent region keeps its stable id"
        );
        assert!(
            cx.update(|window, _| window.try_find_by_label("Runtime offline").is_none()),
            "an online region never claims the runtime is offline"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-offline-warning").is_none()),
            "the offline warning content is not mounted while online"
        );

        cx.update(|_, app| {
            root.update(app, |view, cx| {
                view.set_runtime_online(false, cx);
                view.refresh();
            });
        });
        cx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            cx.update(|window, _| window.find_all_by_role(gpui_kit::Role::Status).len()),
            1,
            "still exactly one status live region after going offline"
        );
        assert!(
            cx.update(|window, _| window.try_find_by_label("Runtime offline").is_some()),
            "the region gains the offline label"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-offline-warning").is_some()),
            "the region gains the offline warning content"
        );
    }
);

crate::orion_test!(
    fn offline_overrides_cached_agent_state(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|_, app| {
            root.update(app, |view, cx| {
                view.set_runtime_online(false, cx);
                view.refresh();
            });
        });
        cx.update(|window, cx| window.render_frame(cx));

        assert!(
            cx.update(|window, _| window.try_find("sidebar-offline-warning").is_some()),
            "an unreachable runtime shows a plain-language warning in the sidebar header"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1-status").is_none()),
            "a cached working state is not painted while offline"
        );
        assert!(
            cx.update(|window, _| window
                .try_find("sidebar-workspace-ws-1-state-status")
                .is_none()),
            "the project aggregate is not painted as idle while offline"
        );
    }
);

crate::orion_test!(
    fn a_failed_session_request_reports_offline_over_cached_working(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let fixture = Arc::new(TreeFixture::new(project_first_snapshot()));
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (root, cx) = cx.add_window_view(WorkspaceSidebar::new);
        cx.update(|_, app| root.update(app, |view, _cx| view.attach(runtime)));
        cx.update(|window, cx| window.render_frame(cx));

        let described = |cx: &mut gpui_kit::VisualTestContext, text: &str| {
            let text = text.to_string();
            cx.update(|window, _| {
                window
                    .elements()
                    .iter()
                    .filter(|element| {
                        element.role() == Some(gpui_kit::Role::Row)
                            && element.description() == Some(text.as_str())
                    })
                    .count()
            })
        };
        assert_eq!(
            described(cx, "working"),
            3,
            "the cached snapshot has working rows before the failure"
        );
        assert!(
            described(cx, "idle") > 0,
            "the cached snapshot has an idle row before the failure"
        );

        fixture.fail_session();
        cx.update(|_, app| {
            root.update(app, |view, _cx| {
                assert!(
                    view.refresh(),
                    "a failed snapshot request is reported as a real change"
                );
            });
        });
        cx.update(|window, cx| window.render_frame(cx));

        assert!(
            cx.update(|window, _| window.try_find("sidebar-offline-warning").is_some()),
            "a failed /api/session request marks the runtime offline"
        );
        assert_eq!(
            described(cx, "offline"),
            4,
            "every row reads offline when the snapshot request fails"
        );
        assert_eq!(
            described(cx, "working"),
            0,
            "no cached working state survives the failed request"
        );
        assert_eq!(
            described(cx, "idle"),
            0,
            "no idle word is shown while the runtime is unreachable"
        );
    }
);

crate::orion_test!(
    fn the_close_control_is_hidden_until_the_row_is_hovered(cx: &mut gpui_kit::TestAppContext) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        assert!(
            !cx.update(|window, _| window.find("sidebar-pane-p1-close").visible()),
            "the close control is hidden at rest"
        );
        cx.update(|window, cx| window.hover("sidebar-pane-p1", cx));
        assert!(
            cx.update(|window, _| window.find("sidebar-pane-p1-close").visible()),
            "hovering the row reveals the close control"
        );

        cx.update(|window, cx| window.hover("sidebar-workspace-ws-1", cx));
        focus_tree(&root, cx);
        cx.update(|window, cx| {
            window.press("down", cx);
            window.press("down", cx);
        });
        assert!(
            cx.update(|window, _| window.find("sidebar-pane-p1-menu").visible()),
            "a real keyboard cursor reveals the row menu without hover"
        );
    }
);

crate::orion_test!(
    fn elapsed_status_line_names_session_age(cx: &mut gpui_kit::TestAppContext) {
        let mut snapshot = tree_snapshot();
        let started = chrono::Utc::now() - chrono::Duration::minutes(2);
        snapshot["panes"][0]["started_at"] = json!(started.to_rfc3339());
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
            Some("working · session 2m"),
            "the elapsed status is the row's description"
        );
    }
);

crate::orion_test!(
    fn sidebar_rows_name_themselves_by_title_and_cursor_stays_on_the_container(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (root, cx, _fixture) = open_tree_fixture(cx);
        cx.update(|window, cx| window.render_frame(cx));

        let (pane_label, pane_description, header_label) = cx.update(|window, _| {
            let pane = window.find("sidebar-pane-p1");
            let header = window.find("sidebar-workspace-ws-1");
            (
                pane.label().map(str::to_string),
                pane.description().map(str::to_string),
                header.label().map(str::to_string),
            )
        });
        assert_eq!(
            pane_label.as_deref(),
            Some("Build"),
            "the pane row's accessible name starts with its title"
        );
        assert!(
            pane_description.as_deref().is_some_and(|d| !d.is_empty()),
            "the pane row keeps its status line as its description: {pane_description:?}"
        );
        assert_eq!(
            header_label.as_deref(),
            Some("Orion"),
            "the workspace header row itself carries the workspace label"
        );

        // Keyboard focus stays on the container while the cursor (and its
        // aria-active-descendant claim) moves between rows.
        focus_tree(&root, cx);
        cx.update(|window, cx| {
            window.press("down", cx);
            window.press("down", cx);
        });
        assert_eq!(
            cx.update(|window, _| window.find("workspace-sidebar").focused()),
            Some(true),
            "the container still holds keyboard focus"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_some()),
            "the first cursor move lands on the selected pane row"
        );

        cx.update(|window, cx| window.press("down", cx));
        assert_eq!(
            cx.update(|window, _| window.find("workspace-sidebar").focused()),
            Some(true),
            "the container still holds keyboard focus after the cursor moves"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p2-focus-ring").is_some()),
            "the cursor row's ring follows the cursor to the next pane"
        );
        assert!(
            cx.update(|window, _| window.try_find("sidebar-pane-p1-focus-ring").is_none()),
            "the previous row no longer carries the cursor ring"
        );
    }
);
crate::orion_test!(
    fn the_narrow_rail_shows_one_identity_glyph_and_no_overflow_menu(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::size;
        use gpui_kit::test::TestWindowExt;

        let runtime: Arc<dyn Runtime> = Arc::new(TreeFixture::new(tree_snapshot()));
        // A real 64px-wide window: the rail is chosen from the window's own
        // bounds, so a drawn element in a wider window would stay wide.
        let window = cx.open_window(size(px(64.0), px(800.0)), |window, cx| {
            let sidebar = cx.new(|cx| WorkspaceSidebar::new(window, cx));
            sidebar.update(cx, |sidebar, _cx| sidebar.attach(runtime));
            gpui_kit::base::Root::new(sidebar, window, cx)
        });
        let handle: AnyWindowHandle = window.into();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("sidebar-workspace-ws-1-rail").is_some(),
                "the workspace keeps one identity glyph in the rail"
            );
            assert!(
                window.try_find("sidebar-workspace-ws-1-menu").is_none(),
                "the rail does not draw the overflow menu it cannot fit"
            );
            assert!(
                window.try_find("sidebar-pane-p1-rail").is_some(),
                "the pane keeps one identity glyph in the rail"
            );
            assert!(
                window.try_find("sidebar-pane-p1-menu").is_none(),
                "the pane's overflow menu is hidden in the rail, not clipped"
            );
        })
        .expect("the sidebar window");
    }
);
