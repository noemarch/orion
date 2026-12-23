use super::*;

use crate::pane_seam::test_doubles::RecordingPane;
use crate::pane_seam::PaneSeam;
use crate::theme::TOUCH_TARGET_PX;
use gpui_kit::test::{TestQueryExt, TestWindowExt};

crate::orion_test!(
    fn a_lens_switch_keeps_the_readers_draft(cx: &mut gpui_kit::TestAppContext) {
        let fixture = Arc::new(ShellFixture::new());
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (handle, root) = open_shell(cx, Arc::clone(&runtime));
        cx.update_window(handle, |_, _, app| {
            root.update(app, |app, cx| {
                let chat = app.chat_view.clone();
                chat.update(cx, |view, cx| {
                    let seam: Arc<dyn PaneSeam> = Arc::new(RecordingPane::new());
                    view.attach(Some(Arc::clone(&runtime)), seam, "p1".to_string(), cx);
                });
            });
        })
        .expect("the window");
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        cx.simulate_input(handle, "keep this draft");
        assert_eq!(
            cx.update(|app| {
                root.read(app)
                    .chat_view
                    .read(app)
                    .composer()
                    .read(app)
                    .model()
                    .draft()
                    .to_string()
            }),
            "keep this draft",
            "the reader's words are in the draft"
        );

        cx.update_window(handle, |_, _, app| {
            root.update(app, |app, cx| {
                app.set_lens(Lens::Terminal, cx);
                app.set_lens(Lens::Chat, cx);
            });
        })
        .expect("the window");
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        assert_eq!(
            cx.update(|app| {
                root.read(app)
                    .chat_view
                    .read(app)
                    .composer()
                    .read(app)
                    .model()
                    .draft()
                    .to_string()
            }),
            "keep this draft",
            "a lens switch keeps the draft"
        );
    }
);

fn click_mode_button(
    cx: &mut gpui_kit::TestAppContext,
    handle: gpui_kit::AnyWindowHandle,
    mode: RightColumnMode,
) {
    let selector = match mode {
        RightColumnMode::Review => "right-column-mode-review",
        RightColumnMode::Transcript => "right-column-mode-transcript",
        RightColumnMode::SourceControl => "right-column-mode-source-control",
    };
    let _ = cx.update_window(handle, |_, window, cx| window.click(selector, cx));
    cx.run_until_parked();
    let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
}

crate::orion_test!(
    fn source_control_mode_third_mode_renders_panel_and_control(cx: &mut gpui_kit::TestAppContext) {
        let fixture = Arc::new(ShellFixture {
            git_status: git_status_payload(json!([
                git_entry("src/a.rs", "unstaged", "M"),
                git_entry("src/b.rs", "staged", "A"),
            ])),
            ..ShellFixture::new()
        });
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (handle, root) = open_shell(cx, runtime);
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        assert_eq!(
            cx.update(|app| root.read(app).right_column_mode),
            RightColumnMode::Transcript,
            "the default mode is Transcript"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find("review-column")
                .is_some())
                .expect("the window"),
            "the right column is mounted in the default Transcript mode"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("Transcript")
                .is_some())
                .expect("the window"),
            "Transcript mode names Transcript on the mode control"
        );

        click_mode_button(cx, handle, RightColumnMode::SourceControl);
        assert_eq!(
            cx.update(|app| root.read(app).right_column_mode),
            RightColumnMode::SourceControl,
            "the Source Control segment reaches Source Control"
        );

        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find("review-column")
                .is_some())
                .expect("the window"),
            "the right column stays mounted in Source Control mode"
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
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("Source Control")
                .is_some())
                .expect("the window"),
            "the control names the third mode"
        );
        let selector = "source-control-stage-all";
        assert!(
            cx.update_window(handle, |_, window, _| window.try_find(selector).is_some())
                .expect("the window"),
            "the panel renders {selector} at 1280x800"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("Create PR")
                .is_none())
                .expect("the window"),
            "no Create PR affordance shows while the branch is not ready for one"
        );
        assert_eq!(
            posts(&fixture),
            Vec::<String>::new(),
            "reaching and rendering the panel issues no POST"
        );
        click_mode_button(cx, handle, RightColumnMode::Review);
        assert_eq!(
            cx.update(|app| root.read(app).right_column_mode),
            RightColumnMode::Review,
            "the Review segment reaches Review directly"
        );
        println!(
                "QA source_control_mode: third mode reachable, control height={}, panel selectors present, POSTs={:?}",
                control_height,
                posts(&fixture)
            );
    }
);

crate::orion_test!(
    fn source_control_row_reveals_diff_in_the_review_column(cx: &mut gpui_kit::TestAppContext) {
        let fixture = Arc::new(ShellFixture {
            git_status: git_status_payload(json!([git_entry("src/a.rs", "unstaged", "M")])),
            ..ShellFixture::new()
        });
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (handle, root) = open_shell(cx, runtime);
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        click_mode_button(cx, handle, RightColumnMode::SourceControl);
        assert_eq!(
            cx.update(|app| root.read(app).right_column_mode),
            RightColumnMode::SourceControl,
            "the panel is the visible column before the click"
        );

        cx.update_window(handle, |_, window, cx| {
            window.click("source-control-row:src/a.rs", cx)
        })
        .expect("the window");
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        assert_eq!(
            cx.update(|app| root.read(app).right_column_mode),
            RightColumnMode::Review,
            "a row click reveals the diff by switching to Review"
        );
        assert_eq!(
            cx.update(|app| root
                .read(app)
                .changes_view
                .read(app)
                .selected_path()
                .map(str::to_string)),
            Some("src/a.rs".to_string()),
            "the revealed diff holds the clicked path"
        );
        assert_eq!(
            posts(&fixture),
            Vec::<String>::new(),
            "revealing a diff issues no git POST"
        );
        println!("QA row reveal (app): mode=Review, selected=src/a.rs, POSTs=0");
    }
);

crate::orion_test!(
    fn source_control_mode_round_trip_preserves_draft_and_selection(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let fixture = Arc::new(ShellFixture {
            git_status: git_status_payload(json!([
                git_entry("src/a.rs", "unstaged", "M"),
                git_entry("src/b.rs", "staged", "A"),
            ])),
            ..ShellFixture::new()
        });
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (handle, root) = open_shell(cx, runtime);
        cx.update_window(handle, |_, _, app| {
            root.update(app, |app, cx| {
                let list = crate::files_entities::RepoDiffFileList::parse(&json!({
                    "repository": {
                        "root": "/repo", "branch": "main", "head": "abc123",
                        "detached": false, "unborn": false,
                    },
                    "scope": "workspace",
                    "files": [
                        {"path": "src/a.rs", "old_path": null, "status": "modified",
                         "additions": 3, "deletions": 1, "binary": null},
                        {"path": "src/b.rs", "old_path": null, "status": "added",
                         "additions": 5, "deletions": 0, "binary": null},
                    ],
                    "total": 2, "truncated": false,
                }))
                .expect("parse file list");
                app.changes_view.update(cx, |view, cx| {
                    view.apply_list(list);
                    view.select_file_now(1, cx);
                });
            });
        })
        .expect("the window");
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        let (changes_id, review_id, panel_id) = cx.update(|app| {
            let app = root.read(app);
            (
                app.changes_view.entity_id(),
                app.review_pane.entity_id(),
                app.source_control.entity_id(),
            )
        });

        click_mode_button(cx, handle, RightColumnMode::SourceControl);
        cx.update_window(handle, |_, window, cx| {
            root.update(cx, |app, cx| {
                app.source_control.update(cx, |panel, cx| {
                    panel.focus_message(window, cx);
                });
            });
        })
        .expect("the window");
        cx.simulate_input(handle, "keep this draft");
        assert_eq!(
            cx.update(|app| root.read(app).source_control.read(app).message(app)),
            "keep this draft",
            "the reader's words are in the Source Control draft"
        );

        click_mode_button(cx, handle, RightColumnMode::Review);
        assert_eq!(
            cx.update(|app| root.read(app).right_column_mode),
            RightColumnMode::Review,
            "the Review segment returns to Review"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find("review-column")
                .is_some())
                .expect("the window"),
            "Review is functional after the round trip"
        );
        click_mode_button(cx, handle, RightColumnMode::Transcript);
        click_mode_button(cx, handle, RightColumnMode::SourceControl);
        assert_eq!(
            cx.update(|app| root.read(app).right_column_mode),
            RightColumnMode::SourceControl,
            "the third mode is reachable again"
        );

        assert_eq!(
            cx.update(|app| root.read(app).source_control.read(app).message(app)),
            "keep this draft",
            "the draft survives a mode round trip"
        );
        let (changes_after, review_after, panel_after) = cx.update(|app| {
            let app = root.read(app);
            (
                app.changes_view.entity_id(),
                app.review_pane.entity_id(),
                app.source_control.entity_id(),
            )
        });
        assert_eq!(
            changes_id, changes_after,
            "the shared Changes view is not rebuilt"
        );
        assert_eq!(review_id, review_after, "the Review pane is not rebuilt");
        assert_eq!(
            panel_id, panel_after,
            "the Source Control panel is not rebuilt"
        );
        assert_eq!(
            cx.update(|app| root
                .read(app)
                .changes_view
                .read(app)
                .file_list()
                .map_or(0, |list| list.files.len())),
            2,
            "the selected row's file list survives the round trip"
        );
        assert_eq!(
            posts(&fixture),
            Vec::<String>::new(),
            "mode switches and typing never dispatch a git POST"
        );
        println!(
                "QA source_control_mode: draft={:?}, changes_entity={:?}, panel_entity={:?}, files=2, POSTs={:?}",
                cx.update(|app| root.read(app).source_control.read(app).message(app)),
                changes_after,
                panel_after,
                posts(&fixture)
            );
    }
);

crate::orion_test!(
    fn source_control_mode_no_repository_and_unborn_render_explicit_copy(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let no_repo = Arc::new(ShellFixture {
            git_status: json!({
                "repository": {"root": "", "branch": null, "head": null,
                               "detached": false, "unborn": false},
                "entries": [], "upstream": null, "ahead": null, "behind": null,
                "total": 0, "truncated": false, "unavailable": "No repository",
                "limits": {"max_files": 2000, "max_list_bytes": 1048576,
                           "max_patch_bytes": 262144},
            }),
            ..ShellFixture::new()
        });
        let runtime: Arc<dyn Runtime> = no_repo.clone();
        let (handle, root) = open_shell(cx, runtime);
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        click_mode_button(cx, handle, RightColumnMode::SourceControl);

        let (ready, blocked) = cx
            .update_window(handle, |_, window, _| {
                (
                    window.try_find("source-control-create-pr").is_some(),
                    window
                        .try_find("source-control-create-pr-blocked")
                        .is_some(),
                )
            })
            .expect("the window");
        assert!(
            !ready && !blocked,
            "a missing repository mounts no Create PR control (ready={ready}, blocked={blocked})"
        );
        assert_eq!(
            cx.update(|app| root
                .read(app)
                .source_control
                .read(app)
                .status()
                .and_then(|status| status.unavailable_copy())
                .map(str::to_string)),
            Some("No repository".to_string()),
            "the parsed state names the missing repository"
        );
        assert_eq!(
            posts(&no_repo),
            Vec::<String>::new(),
            "a missing repository sends no POST"
        );
        println!(
            "QA source_control_mode: no-repo copy=No repository, POSTs={:?}",
            posts(&no_repo)
        );

        let unborn = Arc::new(ShellFixture {
            git_status: json!({
                "repository": {"root": "/repo", "branch": null, "head": null,
                               "detached": true, "unborn": true},
                "entries": [], "upstream": null, "ahead": null, "behind": null,
                "total": 0, "truncated": false, "unavailable": null,
                "limits": {"max_files": 2000, "max_list_bytes": 1048576,
                           "max_patch_bytes": 262144},
            }),
            ..ShellFixture::new()
        });
        let runtime: Arc<dyn Runtime> = unborn.clone();
        let (handle, root) = open_shell(cx, runtime);
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        click_mode_button(cx, handle, RightColumnMode::SourceControl);

        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find("source-control-create-pr-blocked")
                .is_none())
                .expect("the window"),
            "an unborn HEAD mounts no Create PR control and does not crash"
        );
        assert_eq!(
            cx.update(|app| root
                .read(app)
                .source_control
                .read(app)
                .status()
                .and_then(|status| status.unavailable_copy())
                .map(str::to_string)),
            Some("No upstream configured".to_string()),
            "an unborn HEAD names the missing upstream instead of guessing an action"
        );
        assert_eq!(
            posts(&unborn),
            Vec::<String>::new(),
            "an unborn HEAD sends no POST"
        );
        println!(
            "QA source_control_mode: unborn copy=No upstream configured, POSTs={:?}",
            posts(&unborn)
        );
    }
);

crate::orion_test!(
    fn header_toggle_opens_a_collapsed_sidebar(cx: &mut gpui_kit::TestAppContext) {
        let fixture = Arc::new(ShellFixture::new());
        let runtime: Arc<dyn Runtime> = fixture.clone();
        let (handle, _root) = open_shell(cx, runtime);
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find("workspace-sidebar")
                .is_some())
                .expect("the window"),
            "the sidebar is mounted at startup"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("Hide sidebar")
                .is_some())
                .expect("the window"),
            "the header names the action that collapses the sidebar"
        );

        let _ = cx.update_window(handle, |_, window, cx| {
            window.click("header-sidebar-toggle", cx)
        });
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find("workspace-sidebar")
                .is_none())
                .expect("the window"),
            "a collapsed sidebar is not mounted"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("Show sidebar")
                .is_some())
                .expect("the window"),
            "the header keeps a visible way to restore the sidebar"
        );

        let _ = cx.update_window(handle, |_, window, cx| {
            window.click("header-sidebar-toggle", cx)
        });
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find("workspace-sidebar")
                .is_some())
                .expect("the window"),
            "the header toggle restores the sidebar"
        );
        assert!(
            cx.update_window(handle, |_, window, _| window
                .try_find_by_label("Hide sidebar")
                .is_some())
                .expect("the window"),
            "the restored sidebar can be collapsed again"
        );
    }
);

crate::orion_test!(
    fn right_column_segments_select_each_mode(cx: &mut gpui_kit::TestAppContext) {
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
            cx.update(|app| root.read(app).right_column_mode),
            RightColumnMode::Transcript,
            "the right column defaults to Transcript"
        );
        assert_eq!(
            selected(cx, "right-column-mode-transcript"),
            Some(true),
            "the Transcript segment starts selected"
        );

        for (selector, mode) in [
            ("right-column-mode-review", RightColumnMode::Review),
            (
                "right-column-mode-source-control",
                RightColumnMode::SourceControl,
            ),
            ("right-column-mode-transcript", RightColumnMode::Transcript),
        ] {
            let _ = cx.update_window(handle, |_, window, cx| window.click(selector, cx));
            cx.run_until_parked();
            let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
            assert_eq!(
                cx.update(|app| root.read(app).right_column_mode),
                mode,
                "clicking {selector} selects {mode:?}"
            );
            assert_eq!(
                selected(cx, selector),
                Some(true),
                "the {mode:?} segment reads selected"
            );
        }
    }
);

crate::orion_test!(
    fn the_changes_lens_suppresses_the_files_reader_empty_state_while_the_diff_shows_a_file(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::files_entities::{RepoDiffFileList, RepoDiffFilePatch};

        let path = "crates/orion-ui/src/review_pane.rs";
        let file = json!({
            "path": path, "old_path": null, "status": "modified",
            "additions": 2, "deletions": 1, "binary": null,
        });
        let repository = json!({
            "root": "C:/work/orion", "branch": "main",
            "head": "4c1f0d2e9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d",
            "detached": false, "unborn": false,
        });
        let list = RepoDiffFileList::parse(&json!({
            "repository": repository,
            "scope": "workspace", "base": null, "head": null,
            "files": [file], "total": 1, "truncated": false,
        }))
        .expect("list");
        let patch = RepoDiffFilePatch::parse(&json!({
            "repository": repository,
            "scope": "workspace", "base": null, "head": null,
            "file": file,
            "patch": "@@ -1,2 +1,2 @@\n-old\n+new\n same\n",
            "unavailable": null, "truncated": false,
        }))
        .expect("patch");

        let fixture = Arc::new(ShellFixture::new().with_attached_pane("p1"));
        let runtime: Arc<dyn Runtime> = fixture;
        // 1100 wide: below the review-column breakpoint, so the classic layout
        // paints the Files surface beside the Changes surface.
        let window = cx.open_window(size(px(1100.0), px(800.0)), |window, cx| {
            OrionApp::with_runtime(window, cx, runtime, None)
        });
        let root = window.root(cx).expect("the shell window");
        let handle: gpui_kit::AnyWindowHandle = window.into();
        cx.update_window(handle, |_, _, app| {
            root.update(app, |app, cx| {
                app.set_lens_for_test(Lens::Changes, cx);
                let changes = app.changes_view_for_test().clone();
                changes.update(cx, |view, _cx| {
                    view.apply_list(list);
                    view.apply_patch(patch);
                });
            });
        })
        .expect("the window");
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        // The pane attach is a one-shot task spawned from the first render;
        // park so the file tree learns its root, then render again so the
        // diff's selection can open in the reader.
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        cx.update(|app| {
            let root = root.read(app);
            assert_eq!(
                root.changes_view_for_test().read(app).selected_path(),
                Some(path),
                "the diff column auto-selected the changed file"
            );
            let reader = root.file_tree_for_test().read(app);
            let reader = reader.file_reader().read(app);
            assert_eq!(
                reader.path(),
                None,
                "the Files reader still holds nothing open"
            );
            assert!(
                reader.placeholder_suppressed(),
                "the reader does not claim nothing is open while the diff shows a file"
            );
        });
    }
);

crate::orion_test!(
    fn the_changes_lens_at_1100_gives_the_diff_the_room_the_files_reader_leaves(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::files_entities::{RepoDiffFileList, RepoDiffFilePatch};
        use crate::shell_model::{
            CHANGES_LIST_WIDTH_DEFAULT, READER_WIDTH_MIN, SPLITTER_WIDTH_PX, TREE_WIDTH_DEFAULT,
        };

        let path = "crates/orion-ui/src/review_pane.rs";
        let file = json!({
            "path": path, "old_path": null, "status": "modified",
            "additions": 2, "deletions": 1, "binary": null,
        });
        let repository = json!({
            "root": "C:/work/orion", "branch": "main",
            "head": "4c1f0d2e9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d",
            "detached": false, "unborn": false,
        });
        let list = RepoDiffFileList::parse(&json!({
            "repository": repository,
            "scope": "workspace", "base": null, "head": null,
            "files": [file], "total": 1, "truncated": false,
        }))
        .expect("list");
        let patch = RepoDiffFilePatch::parse(&json!({
            "repository": repository,
            "scope": "workspace", "base": null, "head": null,
            "file": file,
            "patch": "@@ -1,2 +1,2 @@\n-old\n+new\n same\n",
            "unavailable": null, "truncated": false,
        }))
        .expect("patch");

        let fixture = Arc::new(ShellFixture::new().with_attached_pane("p1"));
        let runtime: Arc<dyn Runtime> = fixture;
        // 1100 wide: below the review-column breakpoint, so the classic layout
        // paints the Files surface beside the Changes surface.
        let window = cx.open_window(size(px(1100.0), px(800.0)), |window, cx| {
            OrionApp::with_runtime(window, cx, runtime, None)
        });
        let root = window.root(cx).expect("the shell window");
        let handle: gpui_kit::AnyWindowHandle = window.into();
        cx.update_window(handle, |_, _, app| {
            root.update(app, |app, cx| {
                app.set_lens_for_test(Lens::Changes, cx);
                let changes = app.changes_view_for_test().clone();
                changes.update(cx, |view, _cx| {
                    view.apply_list(list);
                    view.apply_patch(patch);
                });
            });
        })
        .expect("the window");
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));

        let bounds = |cx: &mut gpui_kit::TestAppContext, selector: &'static str| {
            cx.update_window(handle, |_, window, _| {
                window.try_find(selector).map(|snap| snap.bounds())
            })
            .expect("the window")
        };

        // The Files reader has nothing open, so it is folded away: the tree is
        // the whole Files surface instead of a column of blank reader beside it.
        let tree = bounds(cx, "files-left").expect("the Files tree column");
        assert_eq!(
            tree.size.width,
            px(TREE_WIDTH_DEFAULT),
            "the tree is the whole Files surface"
        );
        assert!(
            bounds(cx, "files-right").is_none(),
            "the empty reader takes no column"
        );

        // The Changes surface splits its room between the list and the diff,
        // and the diff keeps a readable body.
        let changes = bounds(cx, "changes-view").expect("the Changes surface");
        let list = bounds(cx, "changes-file-list").expect("the file list");
        let diff = bounds(cx, "changes-diff").expect("the diff");
        assert_eq!(
            list.size.width,
            px(CHANGES_LIST_WIDTH_DEFAULT),
            "the file list gets its own width"
        );
        assert!(
            diff.size.width >= px(READER_WIDTH_MIN),
            "the diff keeps its readable minimum at 1100 (got {})",
            diff.size.width
        );
        assert_eq!(
            f32::from(list.size.width) + f32::from(diff.size.width) + SPLITTER_WIDTH_PX,
            f32::from(changes.size.width),
            "the list, the splitter and the diff are the whole Changes surface"
        );
    }
);
