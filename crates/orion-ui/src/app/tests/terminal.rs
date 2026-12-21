use super::*;

use super::super::pty::{
    attach_split_terminal, detach_split_terminal, FRAME_BUDGET, PTY_CHANNEL_CAPACITY,
    SPLIT_CONNECTION,
};
use orion_core::agents::LaunchSpec;
use orion_core::engine::pane::{Pane, PaneConfig, PaneEvent};
use orion_core::protocol::{AgentKind, TerminalSize};
use orion_core::runtime::{FrameConnection, PaneHandle, RuntimeClient, PROTOCOL_VERSION};
use orion_core::{FrameSink, Role};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

crate::orion_test!(
    fn the_pump_feeds_chunks_and_notifies_only_on_revision_change(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let view = cx.update(|app| app.new(TerminalPane::new));
        let (tx, rx) = flume::bounded::<String>(PTY_CHANNEL_CAPACITY);
        let generation = Arc::new(AtomicU64::new(0));
        let notifies = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&notifies);
        let _subscription = cx.update(|app| {
            app.observe(&view, move |_view, _app| {
                counter.fetch_add(1, Ordering::SeqCst);
            })
        });
        cx.update(|app| {
            spawn_pty_pump(view.clone(), rx, Arc::clone(&generation), app);
        });
        for i in 0..100 {
            tx.send(format!("chunk {i}\r\n"))
                .expect("the pump is listening");
        }
        drop(tx);
        cx.run_until_parked();

        let revision = cx.read(|app| view.read(app).revision());
        assert!(
            revision >= 100,
            "every chunk advanced the revision: {revision}"
        );
        let notifies = notifies.load(Ordering::SeqCst);
        assert!(notifies >= 1, "the pump notified at least once");
        assert!(
            notifies <= 100,
            "the pump notified at most once per chunk: {notifies}"
        );
    }
);

crate::orion_test!(
    fn a_flood_of_output_asks_for_one_frame_per_frame(cx: &mut gpui_kit::TestAppContext) {
        // The pump waits out the frame budget, so it has a task outstanding:
        // parking is allowed rather than a panic.
        cx.background_executor.allow_parking();
        let view = cx.update(|app| app.new(TerminalPane::new));
        let (tx, rx) = flume::bounded::<String>(PTY_CHANNEL_CAPACITY);
        let generation = Arc::new(AtomicU64::new(0));
        let notifies = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&notifies);
        let _subscription = cx.update(|app| {
            app.observe(&view, move |_view, _app| {
                counter.fetch_add(1, Ordering::SeqCst);
            })
        });
        cx.update(|app| {
            spawn_pty_pump(view.clone(), rx, Arc::clone(&generation), app);
        });

        // A flood: chunks arrive over time, so the pump sees them one after
        // another rather than as one batch.
        let started = Instant::now();
        for i in 0..40 {
            tx.send(format!("chunk {i}\r\n"))
                .expect("the pump is listening");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        drop(tx);
        // The pump's last tick lands within a frame of the channel closing.
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while Instant::now() < deadline {
            cx.run_until_parked();
            let revision = cx.read(|app| view.read(app).revision());
            if revision >= 40 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let elapsed = started.elapsed();
        let notifies = notifies.load(Ordering::SeqCst);

        assert!(
            cx.read(|app| view.read(app).revision()) >= 40,
            "every chunk reached the grid"
        );
        // One repaint per frame: the renderer is never asked for more frames
        // than the frame rate allows.
        let budget = (elapsed.as_millis() as usize / FRAME_BUDGET.as_millis() as usize) + 2;
        assert!(
            notifies <= budget,
            "the pump asked for {notifies} frames in {elapsed:?}, the budget is {budget}"
        );
    }
);

#[::core::prelude::v1::test]
fn the_pty_channel_blocks_the_producer_at_capacity() {
    let (tx, _rx) = flume::bounded::<String>(PTY_CHANNEL_CAPACITY);
    for i in 0..PTY_CHANNEL_CAPACITY {
        tx.try_send(format!("chunk {i}"))
            .expect("the channel accepts up to its capacity");
    }
    assert!(tx.is_full(), "the channel is full at capacity");
    assert!(
        tx.try_send("one more".to_string()).is_err(),
        "the producer is blocked at capacity, not dropped"
    );
    // With the consumer paused, a blocking send waits instead of
    // growing the queue; the timeout proves it was waiting.
    assert!(
        tx.send_timeout("one more".to_string(), std::time::Duration::from_millis(50))
            .is_err(),
        "a blocked producer waits for the consumer instead of growing the queue"
    );
}

crate::orion_test!(
    fn a_stale_pump_stops_feeding_when_the_generation_bumps(cx: &mut gpui_kit::TestAppContext) {
        let view = cx.update(|app| app.new(TerminalPane::new));
        let (tx, rx) = flume::bounded::<String>(PTY_CHANNEL_CAPACITY);
        let generation = Arc::new(AtomicU64::new(0));
        cx.update(|app| {
            spawn_pty_pump(view.clone(), rx, Arc::clone(&generation), app);
        });
        tx.send("first\r\n".to_string())
            .expect("the pump is listening");
        cx.run_until_parked();
        let after_first = cx.read(|app| view.read(app).revision());
        assert!(after_first >= 1, "the first chunk was fed: {after_first}");

        // A newer attach owns the view now; the stale pump must stop feeding.
        generation.fetch_add(1, Ordering::SeqCst);
        tx.send("stale\r\n".to_string())
            .expect("the pump is listening");
        drop(tx);
        cx.run_until_parked();

        let after_stale = cx.read(|app| view.read(app).revision());
        assert_eq!(
            after_first, after_stale,
            "a stale pump must not feed the grid"
        );
    }
);

/// What the split asked of the pane when it attached.
#[derive(Clone)]
struct SplitAttach {
    connection: String,
    role: Role,
    keep_size: bool,
}

/// A pane that records what the split asked of it and can emit output.
struct SplitPane {
    cwd: std::path::PathBuf,
    attaches: Arc<Mutex<Vec<SplitAttach>>>,
    detaches: Arc<Mutex<Vec<String>>>,
    sink: Arc<Mutex<Option<FrameSink>>>,
}

impl SplitPane {
    /// The pane's output, as the PTY reader thread would deliver it.
    fn emit(&self, text: &str) {
        let sink = self.sink.lock().expect("the sink's lock").clone();
        if let Some(sink) = sink {
            sink(json!({
                "type": "pty-data",
                "pane_id": "split-pane",
                "data": text,
            }));
        }
    }
}

impl PaneHandle for SplitPane {
    fn id(&self) -> &str {
        "split-pane"
    }

    fn cwd(&self) -> &std::path::Path {
        &self.cwd
    }

    fn write(&self, _data: &str) -> orion_core::Result<()> {
        Ok(())
    }

    fn keys(&self, _keys: &[String]) -> orion_core::Result<()> {
        Ok(())
    }

    fn interrupt(&self) -> orion_core::Result<()> {
        Ok(())
    }

    fn resize(&self, _cols: u16, _rows: u16) -> orion_core::Result<()> {
        Ok(())
    }

    fn clear(&self) {}

    fn status(&self) -> orion_core::protocol::AgentStatus {
        orion_core::protocol::AgentStatus::Idle
    }

    fn prompt(&self) -> Option<orion_core::prompt::DetectedPrompt> {
        None
    }

    fn attach(
        &self,
        connection: &str,
        sink: FrameSink,
        role: Role,
        _cols: u16,
        _rows: u16,
        keep_size: bool,
    ) -> orion_core::Result<()> {
        self.attaches
            .lock()
            .expect("the log's lock")
            .push(SplitAttach {
                connection: connection.to_string(),
                role,
                keep_size,
            });
        // The pane keeps the connection: its output goes on reaching the
        // split until the split lets go of it.
        *self.sink.lock().expect("the sink's lock") = Some(sink);
        self.emit("split-live-output\r\n");
        Ok(())
    }

    fn detach(&self, connection: &str) {
        self.detaches
            .lock()
            .expect("the log's lock")
            .push(connection.to_string());
        // The connection keeps its sink: a detach must stop the split's
        // pump even when the connection still delivers.
    }

    fn detach_all(&self, connection: &str) {
        self.detach(connection);
    }
}

// The split watches the pane: it takes the output, never the size.
crate::orion_test!(
    fn the_split_watches_the_pane_without_taking_its_size(cx: &mut gpui_kit::TestAppContext) {
        let attaches = Arc::new(Mutex::new(Vec::new()));
        let detaches = Arc::new(Mutex::new(Vec::new()));
        let pane = Arc::new(SplitPane {
            cwd: std::path::PathBuf::from("."),
            attaches: Arc::clone(&attaches),
            detaches,
            sink: Arc::new(Mutex::new(None)),
        });
        let handle: Arc<dyn PaneHandle> = pane.clone();
        let view = cx.update(|app| app.new(TerminalPane::new));
        let generation = Arc::new(AtomicU64::new(0));
        cx.update(|app| {
            assert!(
                attach_split_terminal(&view, handle, &generation, app),
                "the split attaches"
            );
        });

        let attaches = attaches.lock().expect("the log's lock").clone();
        assert_eq!(attaches.len(), 1, "the split attaches once");
        let attach = &attaches[0];
        assert_eq!(
            attach.connection, SPLIT_CONNECTION,
            "the split attaches under its own connection id"
        );
        assert_ne!(
            attach.connection, "gpu-terminal",
            "the split never takes the main pane's attachment"
        );
        assert_eq!(
            attach.role,
            Role::Interact,
            "the split sends the role the main pane sends: the main pane keeps the keyboard"
        );
        assert!(
            attach.keep_size,
            "the split asks to keep the pane's size: the attach does not resize it"
        );

        // The split's view shows the pane's output.
        cx.run_until_parked();
        let text = cx.read(|app| view.read(app).visible_text());
        assert!(
            text.contains("split-live-output"),
            "the split shows the pane's output: {text:?}"
        );
    }
);

// The split lets go of the pane: its attachment goes and its pump stops.
crate::orion_test!(
    fn detaching_the_split_stops_its_pump(cx: &mut gpui_kit::TestAppContext) {
        let attaches = Arc::new(Mutex::new(Vec::new()));
        let detaches = Arc::new(Mutex::new(Vec::new()));
        let pane = Arc::new(SplitPane {
            cwd: std::path::PathBuf::from("."),
            attaches: Arc::clone(&attaches),
            detaches: Arc::clone(&detaches),
            sink: Arc::new(Mutex::new(None)),
        });
        let handle: Arc<dyn PaneHandle> = pane.clone();
        let view = cx.update(|app| app.new(TerminalPane::new));
        let generation = Arc::new(AtomicU64::new(0));
        cx.update(|app| {
            assert!(
                attach_split_terminal(&view, handle, &generation, app),
                "the split attaches"
            );
        });
        cx.run_until_parked();
        let fed = cx.read(|app| view.read(app).revision());
        assert!(fed > 0, "the split's pump fed the view: {fed}");

        // The split goes: the pane keeps no split attachment...
        let handle: Arc<dyn PaneHandle> = pane.clone();
        detach_split_terminal(Some(&handle), &generation);
        assert_eq!(
            detaches.lock().expect("the log's lock").clone(),
            vec![SPLIT_CONNECTION.to_string()],
            "the split lets go of the pane under its own connection id"
        );

        // ...and its pump stops feeding the grid it was reading.
        pane.emit("late output\r\n");
        cx.run_until_parked();
        let after = cx.read(|app| view.read(app).revision());
        assert_eq!(fed, after, "a detached split's pump must not feed the grid");
    }
);

/// A real pane in this process: the split's rule is about a real PTY's
/// size, so the test uses one.
fn real_pane() -> Option<Arc<Pane>> {
    let command = if cfg!(windows) { "more.com" } else { "cat" };
    let spec = LaunchSpec::for_command(command, &[]).ok()?;
    let events: Arc<dyn Fn(PaneEvent) + Send + Sync> = Arc::new(|_| {});
    let pane = Pane::spawn(
        PaneConfig {
            id: "split-pane".into(),
            workspace_id: "w".into(),
            tab_id: "t".into(),
            agent: AgentKind::Claude,
            label: "test".into(),
            cwd: std::env::temp_dir(),
            spec,
            shell_path: None,
            args: Vec::new(),
            launch_command: None,
            access: orion_core::access::AccessMode::Supervised,
            size: TerminalSize {
                cols: 120,
                rows: 32,
                pixel_width: 0,
                pixel_height: 0,
            },
        },
        events,
    )
    .ok()?;
    Some(Arc::new(pane))
}

// The agent's PTY keeps the size it had when the split opens.
crate::orion_test!(
    fn the_split_attach_leaves_the_pane_the_size_it_had(cx: &mut gpui_kit::TestAppContext) {
        let Some(pane) = real_pane() else {
            eprintln!("skipped: no command to hold a terminal open on this machine");
            return;
        };
        // The main pane owns the size: it tells the agent how big it is.
        pane.attach(
            "gpu-terminal",
            Arc::new(|_| {}),
            Role::Interact,
            80,
            24,
            false,
        )
        .expect("the main pane attaches");
        let before = pane.size();
        assert_eq!(
            before,
            (24, 80),
            "the main pane sized the agent: {before:?}"
        );

        let view = cx.update(|app| app.new(TerminalPane::new));
        let generation = Arc::new(AtomicU64::new(0));
        let handle: Arc<dyn PaneHandle> = pane.clone();
        cx.update(|app| {
            assert!(
                attach_split_terminal(&view, handle, &generation, app),
                "the split attaches"
            );
        });
        assert_eq!(
            pane.size(),
            before,
            "the split did not resize the agent's PTY"
        );
    }
);

/// A connection that records what the shell sends and answers what the
/// runtime would answer.
#[derive(Clone)]
struct RecordingConnection {
    sent: Arc<Mutex<Vec<Value>>>,
    inbox: Arc<Mutex<std::sync::mpsc::Receiver<Value>>>,
    outbox: std::sync::mpsc::Sender<Value>,
}

impl FrameConnection for RecordingConnection {
    fn read_frame(&mut self) -> std::io::Result<Option<Value>> {
        let inbox = self.inbox.lock().expect("the inbox's lock");
        match inbox.recv() {
            Ok(frame) => Ok(Some(frame)),
            Err(_) => Ok(None),
        }
    }

    fn write_frame(&mut self, frame: &Value) -> std::io::Result<()> {
        self.sent
            .lock()
            .expect("the log's lock")
            .push(frame.clone());
        let answer = match frame.get("type").and_then(Value::as_str) {
            Some("health") => Some(json!({
                "ok": true,
                "version": "0",
                "protocol": PROTOCOL_VERSION,
            })),
            Some("pane-open") => Some(json!({
                "id": frame.get("id").cloned().unwrap_or(Value::Null),
                "ok": true,
                "cwd": ".",
            })),
            _ => None,
        };
        if let Some(answer) = answer {
            let _ = self.outbox.send(answer);
        }
        Ok(())
    }

    fn clone_box(&self) -> Box<dyn FrameConnection> {
        Box::new(self.clone())
    }
}

// The split leaves the runtime's connection interactive.
//
// The role belongs to the connection, not to the pane: a split that sent
// `observe` would turn the main pane read-only on the daemon path.
crate::orion_test!(
    fn the_split_keeps_the_runtime_connection_interactive(cx: &mut gpui_kit::TestAppContext) {
        let (outbox, inbox) = std::sync::mpsc::channel::<Value>();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let connection = RecordingConnection {
            sent: Arc::clone(&sent),
            inbox: Arc::new(Mutex::new(inbox)),
            outbox,
        };
        let client = RuntimeClient::new(Box::new(connection)).expect("the runtime answers");
        let pane = client.pane_by_id("pane-2").expect("the pane is open");

        let view = cx.update(|app| app.new(TerminalPane::new));
        let generation = Arc::new(AtomicU64::new(0));
        cx.update(|app| {
            assert!(
                attach_split_terminal(&view, pane, &generation, app),
                "the split attaches"
            );
        });

        let sent = sent.lock().expect("the log's lock").clone();
        let role = sent
            .iter()
            .find(|frame| frame["type"] == "role")
            .expect("the split sends a role");
        assert_eq!(
            role["mode"], "interact",
            "the split sends the role the main pane sends: the main pane keeps the keyboard"
        );
        let attach = sent
            .iter()
            .find(|frame| frame["type"] == "attach")
            .expect("the split attaches");
        assert_eq!(attach["pane_id"], "pane-2");
        assert_eq!(
            attach["keep_size"], true,
            "the split keeps the pane's size: the attach does not resize it"
        );
    }
);
