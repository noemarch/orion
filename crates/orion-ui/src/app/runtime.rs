//! Runtime discovery and connection: the shell talks to a runtime daemon, or
//! starts one when none is listening.

use std::sync::Arc;

use orion_core::runtime::{Runtime, RuntimeClient, RuntimeStream};

/// The runtime session this shell belongs to.
///
/// `ORION_RUNTIME_SESSION` names an isolated runtime, which is how a second
/// shell and the tests keep out of each other's way.
pub(super) fn runtime_session() -> String {
    std::env::var("ORION_RUNTIME_SESSION")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "default".to_string())
}

/// The runtime the shell talks to.
///
/// The runtime is another process: the terminals it owns outlive this window.
/// When no runtime is running, one is started and waited for.
pub(super) async fn connect_or_start_runtime(session: &str) -> Result<Arc<dyn Runtime>, String> {
    if let Some(runtime) = try_connect_runtime(session).await {
        return Ok(runtime);
    }
    start_runtime(session)?;
    // The runtime needs a moment to bind its socket.
    for _ in 0..50 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if let Some(runtime) = try_connect_runtime(session).await {
            return Ok(runtime);
        }
    }
    // The daemon is detached, so a failed start is invisible here as anything
    // but a timeout. Its own words are the only explanation left.
    Err(orion_core::runtime::read_daemon_log(session)
        .unwrap_or_else(|| "the runtime did not answer before the shell gave up".to_string()))
}

/// A runtime that answers, if one is listening.
async fn try_connect_runtime(session: &str) -> Option<Arc<dyn Runtime>> {
    let stream = RuntimeStream::connect(session).await.ok()?;
    // The handshake writes a frame and waits for the answer, so it belongs on a
    // blocking thread rather than an async worker.
    let client = tokio::task::spawn_blocking(move || RuntimeClient::new(Box::new(stream)))
        .await
        .ok()?
        .ok()?;
    Some(Arc::new(client) as Arc<dyn Runtime>)
}

/// Starts a runtime for `session`.
///
/// The runtime is detached: it must outlive the shell that started it, or
/// closing the shell would take the terminals with it.
fn start_runtime(session: &str) -> Result<(), String> {
    let mut command = runtime_command()?;
    command.arg("daemon");
    command.env("ORION_RUNTIME_SESSION", session);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        // Give the daemon a hidden console rather than no console at all. With
        // DETACHED_PROCESS it has none, so every console child it spawns without
        // explicit flags gets a fresh *visible* window. A hidden console is
        // inherited by those children, so they stay invisible. The daemon still
        // outlives this shell - process lifetime does not follow the parent.
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(daemon_log_stdio(session))
        .stderr(daemon_log_stdio(session))
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("could not start the runtime: {error}"))
}

/// A handle the daemon writes its output to, so a failed start leaves a reason
/// behind instead of vanishing into a null device.
fn daemon_log_stdio(session: &str) -> std::process::Stdio {
    match orion_core::runtime::open_daemon_log(session) {
        Ok(file) => std::process::Stdio::from(file),
        Err(_) => std::process::Stdio::null(),
    }
}

/// The command that starts a runtime.
///
/// `ORION_BIN` wins, then the binary beside the shell's own, then the cargo
/// target directories a development build leaves both binaries in, then `PATH`.
pub(super) fn runtime_command() -> Result<std::process::Command, String> {
    if let Some(path) = std::env::var_os("ORION_BIN").filter(|value| !value.is_empty()) {
        let path = std::path::PathBuf::from(path);
        if path.is_file() {
            return Ok(std::process::Command::new(path));
        }
        return Err(format!(
            "ORION_BIN names `{}`, which is not a file",
            path.display()
        ));
    }
    let exe_name = if cfg!(windows) { "orion.exe" } else { "orion" };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Some(candidate) = runtime_candidates(dir, exe_name)
                .into_iter()
                .find(|candidate| candidate.is_file())
            {
                return Ok(std::process::Command::new(candidate));
            }
        }
    }
    Ok(std::process::Command::new("orion"))
}

/// The places a runtime can sit when it is not beside the shell.
///
/// `cargo run --bin orion-ui` leaves both binaries in the cargo target
/// directory, which is not the shell's own directory when `CARGO_TARGET_DIR`
/// moves it.
pub(super) fn runtime_candidates(dir: &std::path::Path, exe_name: &str) -> Vec<std::path::PathBuf> {
    let mut candidates = vec![dir.join(exe_name)];
    if let Some(target) = std::env::var_os("CARGO_TARGET_DIR").filter(|value| !value.is_empty()) {
        let target = std::path::PathBuf::from(target);
        candidates.push(target.join("debug").join(exe_name));
        candidates.push(target.join("release").join(exe_name));
    }
    // A shell run from `target/debug` finds a release runtime, and the reverse,
    // by stepping to the sibling profile directory.
    if let (Some(profile), Some(target)) = (dir.file_name(), dir.parent()) {
        for sibling in ["debug", "release"] {
            if profile != std::ffi::OsStr::new(sibling) {
                candidates.push(target.join(sibling).join(exe_name));
            }
        }
    }
    candidates
}

/// The banner shown when the shell runs on its in-process engine.
///
/// It carries the runtime's own last words, because the common failures — a
/// taken session, a missing binary — need different fixes and the generic
/// sentence hid that.
pub(super) fn runtime_notice(reason: &str) -> String {
    format!(
        "Orion could not start or reach its runtime, so terminals will end when Orion closes. The runtime said: {reason}. Check that `orion` sits beside `orion-ui`, set ORION_BIN, or put it on PATH."
    )
}
