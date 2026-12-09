//! `orion service`: the per-user Windows background-task verbs (Milestone 9).
//!
//! Install registers the Orion daemon as a Task Scheduler task that starts
//! at logon, hidden, least-privilege, under the signed-in user — never as
//! SYSTEM, never with elevation. Status reports the task and the daemon's
//! session lock side by side (the lock, not the task state, decides whether
//! a daemon is running). Uninstall deletes the task and nothing else: it
//! never ends a running daemon.
//!
//! Everything goes through `schtasks.exe` with argument vectors — never a
//! shell string — so paths with spaces survive verbatim. A path or session
//! containing a double quote cannot be quoted safely into the task command
//! and is rejected up front.

use std::path::{Path, PathBuf};

/// What `orion service` was asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceVerb {
    Install,
    Status,
    Uninstall,
}

/// The `orion service` arguments, parsed by the `orion` binary.
#[derive(Debug, Clone)]
pub struct ServiceArgs {
    pub verb: ServiceVerb,
    pub state_dir: Option<PathBuf>,
    pub session: Option<String>,
    /// Install only: also start the task once after creating it.
    pub start: bool,
}

/// Runs the verb and returns the process exit code.
///
/// Exit codes: `0` success (for `status`: installed *and* the lock held),
/// `1` a `schtasks` or runtime failure (its stderr is passed through
/// verbatim), `2` bad arguments or an unsupported platform.
pub fn run_service(args: ServiceArgs) -> i32 {
    #[cfg(windows)]
    {
        windows::run(args)
    }
    #[cfg(not(windows))]
    {
        let _ = args;
        eprintln!("orion service: unsupported on this platform (Windows only)");
        2
    }
}

/// The fixed per-user task name. The `\Orion\` folder keeps it namespaced
/// away from anything else on the machine.
#[cfg(any(windows, test))]
const TASK_NAME: &str = r"\Orion\OrionDaemon";

/// Resolves the session to act on: the flag when given (trimmed, non-empty),
/// otherwise the environment/default session.
#[cfg(any(windows, test))]
fn resolve_session(requested: Option<String>, current: String) -> String {
    match requested {
        Some(session) => {
            let trimmed = session.trim().to_string();
            if trimmed.is_empty() {
                current
            } else {
                trimmed
            }
        }
        None => current,
    }
}

/// Resolves the state directory: the flag when given (made absolute against
/// the working directory, so a task launched from anywhere still finds it),
/// otherwise the store's default data directory.
#[cfg(any(windows, test))]
fn resolve_state_dir(requested: Option<PathBuf>) -> PathBuf {
    match requested {
        Some(dir) => absolute_path(&dir),
        None => crate::engine::store::default_data_dir(),
    }
}

#[cfg(any(windows, test))]
fn absolute_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

/// The daemon launch as `(program, arguments)`, before any quoting. The
/// `--session` flag rides along only for a non-default session, so the
/// common case matches a hand-run `orion daemon` exactly.
#[cfg(any(windows, test))]
fn task_parts(exe: &Path, state_dir: &Path, session: &str) -> (String, String) {
    let mut arguments = format!("daemon --state-dir \"{}\"", state_dir.display());
    if session != "default" {
        arguments.push_str(&format!(" --session \"{session}\""));
    }
    (exe.display().to_string(), arguments)
}

/// The one-argument `/TR` command string: `"<exe>" daemon --state-dir
/// "<dir>"`, plus ` --session "<session>"` for a non-default session.
#[cfg(any(windows, test))]
fn task_command(exe: &Path, state_dir: &Path, session: &str) -> String {
    let (program, arguments) = task_parts(exe, state_dir, session);
    format!("\"{program}\" {arguments}")
}

/// Rejects any value carrying a double quote. The task command quotes every
/// path and the session, so an embedded quote would break out of the
/// quoting and silently change what the task runs.
#[cfg(any(windows, test))]
fn validate_no_quotes(exe: &Path, state_dir: &Path, session: &str) -> Result<(), String> {
    if exe.display().to_string().contains('"') {
        return Err(format!(
            "executable path contains a double-quote character, which cannot be quoted safely into a task command: {}",
            exe.display()
        ));
    }
    if state_dir.display().to_string().contains('"') {
        return Err(format!(
            "state directory contains a double-quote character, which cannot be quoted safely into a task command: {}",
            state_dir.display()
        ));
    }
    if session.contains('"') {
        return Err(format!(
            "session contains a double-quote character, which cannot be quoted safely into a task command: {session}"
        ));
    }
    Ok(())
}

/// Normalizes a command string for equality: quotes removed, whitespace
/// collapsed, case folded. Windows paths compare case-insensitively, and
/// `/Query /V` may re-quote the command it reports.
#[cfg(any(windows, test))]
fn normalize_command(command: &str) -> String {
    command
        .replace('"', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

#[cfg(any(windows, test))]
fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The registration XML for the logon task: interactive token (the current
/// user, least privilege — no `/RU SYSTEM`, no run-level elevation), a
/// hidden window, and restart-on-failure. `/XML` is the only per-user route
/// to a truly hidden window; if a host's `schtasks` proves brittle against
/// this schema, the documented fallback is a plain `/Create /SC ONLOGON`
/// task whose `/TR` runs PowerShell with `-WindowStyle Hidden` around the
/// same daemon command (see the module docs of the probe evidence).
#[cfg(any(windows, test))]
fn task_xml(exe: &Path, state_dir: &Path, session: &str) -> String {
    let (program, arguments) = task_parts(exe, state_dir, session);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Orion runtime daemon (installed by orion service install)</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <LogonType>InteractiveToken</LogonType>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>true</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>3</Count>
    </RestartOnFailure>
  </Settings>
  <Actions>
    <Exec>
      <Command>{}</Command>
      <Arguments>{}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        xml_escape(&program),
        xml_escape(&arguments)
    )
}

/// Reads one labeled value out of `schtasks /FO LIST` output: the text
/// after the first `:` on the line whose label matches (case-insensitive).
#[cfg(any(windows, test))]
fn query_line(output: &str, label: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if name.trim().eq_ignore_ascii_case(label) {
            Some(value.trim().to_string())
        } else {
            None
        }
    })
}

/// The task's state (`Ready`, `Running`, …) from `/Query` output, or
/// `Unknown` when the output carries no status line.
#[cfg(any(windows, test))]
fn parse_task_state(output: &str) -> String {
    query_line(output, "Status").unwrap_or_else(|| "Unknown".to_string())
}

/// `status` exits 0 only when the task is installed *and* a daemon holds
/// the session lock.
#[cfg(any(windows, test))]
fn status_exit_code(installed: bool, daemon_running: bool) -> i32 {
    if installed && daemon_running {
        0
    } else {
        1
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::io::Write;
    use std::process::Command;

    struct CmdOut {
        success: bool,
        code: Option<i32>,
        stdout: String,
        stderr: String,
    }

    fn schtasks(args: &[&str]) -> Result<CmdOut, String> {
        let output = Command::new("schtasks")
            .args(args)
            .output()
            .map_err(|error| format!("failed to run schtasks: {error}"))?;
        Ok(CmdOut {
            success: output.status.success(),
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    /// `schtasks` chatter goes to the terminal verbatim, stdout and stderr
    /// alike; a failure is explained by schtasks itself, not by us.
    fn passthrough(out: &CmdOut) {
        let _ = std::io::stdout().write_all(out.stdout.as_bytes());
        let _ = std::io::stderr().write_all(out.stderr.as_bytes());
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
    }

    fn failure_code(out: &CmdOut) -> i32 {
        out.code.filter(|code| *code != 0).unwrap_or(1)
    }

    fn query_task() -> Result<CmdOut, String> {
        schtasks(&["/Query", "/TN", TASK_NAME, "/FO", "LIST", "/V"])
    }

    /// Writes the task XML as UTF-16LE with a BOM, the encoding `schtasks
    /// /XML` expects.
    fn write_xml_file(path: &Path, xml: &str) -> std::io::Result<()> {
        let mut bytes = vec![0xFF_u8, 0xFE_u8];
        for unit in xml.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(path, bytes)
    }

    pub(super) fn run(args: ServiceArgs) -> i32 {
        match args.verb {
            ServiceVerb::Install => install(&args),
            ServiceVerb::Status => status(&args),
            ServiceVerb::Uninstall => uninstall(&args),
        }
    }

    fn install(args: &ServiceArgs) -> i32 {
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                eprintln!("orion service install: cannot find the current executable: {error}");
                return 1;
            }
        };
        let state_dir = resolve_state_dir(args.state_dir.clone());
        let session = resolve_session(args.session.clone(), crate::runtime::current_session());
        if let Err(message) = validate_no_quotes(&exe, &state_dir, &session) {
            eprintln!("orion service install: {message}");
            return 2;
        }

        // Refuse to clobber a task that already exists with a different
        // command — it may be someone's deliberate registration.
        match query_task() {
            Ok(out) if out.success => {
                let expected = task_command(&exe, &state_dir, &session);
                let existing = query_line(&out.stdout, "Task To Run")
                    .unwrap_or_else(|| out.stdout.trim().to_string());
                if normalize_command(&existing) != normalize_command(&expected) {
                    println!("{}", out.stdout.trim_end());
                    eprintln!(
                        "orion service install: refusing to overwrite the existing {TASK_NAME} task, \
                         which runs a different command (shown above). \
                         Uninstall it first if that is really what you want."
                    );
                    return 1;
                }
            }
            Ok(_) => {} // No task yet: the create below installs it.
            Err(message) => {
                eprintln!("orion service install: {message}");
                return 1;
            }
        }

        let xml_path =
            std::env::temp_dir().join(format!("orion-daemon-task-{}.xml", std::process::id()));
        if let Err(error) = write_xml_file(&xml_path, &task_xml(&exe, &state_dir, &session)) {
            eprintln!(
                "orion service install: cannot write the task XML to {}: {error}",
                xml_path.display()
            );
            return 1;
        }
        let xml_text = xml_path.display().to_string();
        let created = schtasks(&["/Create", "/TN", TASK_NAME, "/XML", &xml_text, "/F"]);
        let _ = std::fs::remove_file(&xml_path);
        let created = match created {
            Ok(out) => out,
            Err(message) => {
                eprintln!("orion service install: {message}");
                return 1;
            }
        };
        passthrough(&created);
        if !created.success {
            return failure_code(&created);
        }
        println!("installed task {TASK_NAME}");

        if args.start {
            match schtasks(&["/Run", "/TN", TASK_NAME]) {
                Ok(out) => {
                    passthrough(&out);
                    if !out.success {
                        return failure_code(&out);
                    }
                }
                Err(message) => {
                    eprintln!("orion service install: {message}");
                    return 1;
                }
            }
        }
        0
    }

    fn status(args: &ServiceArgs) -> i32 {
        let state_dir = resolve_state_dir(args.state_dir.clone());
        let session = resolve_session(args.session.clone(), crate::runtime::current_session());
        let runtime_dir = state_dir.join("runtime");

        let (installed, task_state) = match query_task() {
            Ok(out) if out.success => (true, parse_task_state(&out.stdout)),
            Ok(_) => (false, "Unknown".to_string()),
            Err(message) => {
                eprintln!("orion service status: {message}");
                (false, "Unknown".to_string())
            }
        };
        // Running is decided by the session lock, never by the task state:
        // a daemon started by hand holds the lock without the task knowing,
        // and a task can claim Running after its daemon died.
        let daemon_running = crate::runtime::lock::is_held_at(&runtime_dir, &session);
        let lock_pid = crate::runtime::lock::lock_owner_at(&runtime_dir, &session);

        println!("installed: {installed}");
        println!("task_state: {task_state}");
        println!("daemon_running: {daemon_running}");
        match lock_pid {
            Some(pid) => println!("lock_pid: {pid}"),
            None => println!("lock_pid: none"),
        }
        println!("session: {session}");
        println!("state_dir: {}", state_dir.display());
        if task_state == "Running" && !daemon_running {
            println!("warning: task_state=Running but lock is free");
        }
        status_exit_code(installed, daemon_running)
    }

    fn uninstall(args: &ServiceArgs) -> i32 {
        let state_dir = resolve_state_dir(args.state_dir.clone());
        let session = resolve_session(args.session.clone(), crate::runtime::current_session());
        let runtime_dir = state_dir.join("runtime");

        // The daemon is the user's to stop: uninstall deletes the task and
        // says so, but never ends the process (no /End, no taskkill).
        if crate::runtime::lock::is_held_at(&runtime_dir, &session) {
            match crate::runtime::lock::lock_owner_at(&runtime_dir, &session) {
                Some(pid) => {
                    println!("daemon still running (pid {pid}) — stop it yourself");
                }
                None => println!("daemon still running — stop it yourself"),
            }
        }

        let installed = match query_task() {
            Ok(out) => out.success,
            Err(message) => {
                eprintln!("orion service uninstall: {message}");
                return 1;
            }
        };
        if !installed {
            // A missing task is the goal state, so uninstalling again is a
            // successful no-op, not an error — unlike a failed delete of a
            // task that exists, which passes schtasks' verdict through.
            println!("task {TASK_NAME} is not installed; nothing to delete");
            return 0;
        }
        match schtasks(&["/Delete", "/TN", TASK_NAME, "/F"]) {
            Ok(out) => {
                passthrough(&out);
                if out.success {
                    println!("uninstalled task {TASK_NAME}");
                    0
                } else {
                    failure_code(&out)
                }
            }
            Err(message) => {
                eprintln!("orion service uninstall: {message}");
                1
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_task_command_quotes_paths_with_spaces() {
        let exe = Path::new(r"C:\Program Files\Orion\orion.exe");
        let dir = Path::new(r"C:\Users\A B\orion svc probe");
        assert_eq!(
            task_command(exe, dir, "default"),
            r#""C:\Program Files\Orion\orion.exe" daemon --state-dir "C:\Users\A B\orion svc probe""#
        );
    }

    #[test]
    fn service_task_command_includes_only_non_default_session() {
        let exe = Path::new(r"C:\Orion\orion.exe");
        let dir = Path::new(r"C:\Orion\data");
        assert_eq!(
            task_command(exe, dir, "work"),
            r#""C:\Orion\orion.exe" daemon --state-dir "C:\Orion\data" --session "work""#
        );
        assert!(
            !task_command(exe, dir, "default").contains("--session"),
            "the default session needs no flag: the daemon defaults to it"
        );
    }

    #[test]
    fn service_rejects_double_quotes_in_command_parts() {
        let exe = Path::new(r"C:\Orion\orion.exe");
        let dir = Path::new(r"C:\Orion\data");
        assert!(validate_no_quotes(exe, dir, "default").is_ok());
        assert!(
            validate_no_quotes(Path::new(r#"C:\Or"ion\orion.exe"#), dir, "default").is_err(),
            "a quote in the executable path is rejected"
        );
        assert!(
            validate_no_quotes(exe, Path::new(r#"C:\Or"ion\data"#), "default").is_err(),
            "a quote in the state directory is rejected"
        );
        assert!(
            validate_no_quotes(exe, dir, r#"bad"session"#).is_err(),
            "a quote in the session is rejected"
        );
    }

    #[test]
    fn service_normalize_command_ignores_quotes_and_case() {
        let a = r#""C:\Orion\ORION.EXE" daemon --state-dir "C:\Orion\data""#;
        let b = r"C:\Orion\orion.exe daemon --state-dir C:\Orion\DATA";
        assert_eq!(normalize_command(a), normalize_command(b));
        // ...but a genuinely different command stays different.
        let c = r#""C:\Orion\orion.exe" daemon --state-dir "C:\Other\data""#;
        assert_ne!(normalize_command(a), normalize_command(c));
    }

    #[test]
    fn service_task_xml_is_hidden_interactive_and_restarting() {
        let xml = task_xml(
            Path::new(r"C:\A&B\orion.exe"),
            Path::new(r"C:\A&B\data dir"),
            "default",
        );
        assert!(
            xml.contains("<Hidden>true</Hidden>"),
            "the window is hidden:\n{xml}"
        );
        assert!(
            xml.contains("<LogonType>InteractiveToken</LogonType>"),
            "the principal is the interactive user:\n{xml}"
        );
        assert!(xml.contains("<LogonTrigger>"), "it starts at logon:\n{xml}");
        assert!(
            xml.contains("<RestartOnFailure>"),
            "failures restart:\n{xml}"
        );
        assert!(xml.contains("<Count>3</Count>"), "three restarts:\n{xml}");
        assert!(!xml.contains("SYSTEM"), "never a SYSTEM principal:\n{xml}");
        assert!(
            xml.contains(r"C:\A&amp;B\orion.exe"),
            "the program path is XML-escaped:\n{xml}"
        );
        assert!(
            xml.contains(r#"<Arguments>daemon --state-dir "C:\A&amp;B\data dir"</Arguments>"#),
            "the arguments match the /TR command's tail:\n{xml}"
        );
    }

    #[test]
    fn service_parses_query_status_and_task_to_run() {
        let output = "\
TaskName:                             \\Orion\\OrionDaemon\r\n\
Next Run Time:                        N/A\r\n\
Status:                               Running\r\n\
Task To Run:                          \"C:\\Program Files\\Orion\\orion.exe\" daemon --state-dir \"C:\\Data Dir\"\r\n\
";
        assert_eq!(parse_task_state(output), "Running");
        assert_eq!(
            query_line(output, "Task To Run").as_deref(),
            Some(r#""C:\Program Files\Orion\orion.exe" daemon --state-dir "C:\Data Dir""#)
        );
        assert_eq!(
            parse_task_state("garbage without labels"),
            "Unknown",
            "unparseable output reports Unknown, not a guess"
        );
    }

    #[test]
    fn service_status_exit_code_requires_installed_and_running() {
        assert_eq!(status_exit_code(true, true), 0);
        assert_eq!(
            status_exit_code(true, false),
            1,
            "installed but not running"
        );
        assert_eq!(
            status_exit_code(false, true),
            1,
            "running but not installed"
        );
        assert_eq!(status_exit_code(false, false), 1);
    }

    #[test]
    fn service_resolve_session_trims_and_defaults() {
        assert_eq!(
            resolve_session(None, "default".to_string()),
            "default",
            "no flag keeps the current session"
        );
        assert_eq!(
            resolve_session(Some(" work ".to_string()), "default".to_string()),
            "work"
        );
        assert_eq!(
            resolve_session(Some("  ".to_string()), "env-session".to_string()),
            "env-session",
            "a blank flag falls back to the current session"
        );
    }
}
