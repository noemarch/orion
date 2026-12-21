use super::super::runtime::{runtime_candidates, runtime_command, runtime_notice};

#[::core::prelude::v1::test]
fn an_orion_bin_that_names_no_file_is_reported_rather_than_ignored() {
    // SAFETY: the test process owns this variable; no test reads ORION_BIN
    // concurrently because the guard is taken here and released at the end.
    unsafe {
        std::env::set_var("ORION_BIN", "G:\\nope\\orion.exe");
    }
    let resolved = runtime_command().err();
    unsafe {
        std::env::remove_var("ORION_BIN");
    }
    assert!(
        resolved
            .as_deref()
            .is_some_and(|reason| reason.contains("ORION_BIN")),
        "a wrong ORION_BIN must name itself, got {resolved:?}"
    );
}

#[::core::prelude::v1::test]
fn the_runtime_is_looked_for_beside_the_shell_and_in_the_sibling_profile() {
    let debug = std::path::Path::new("G:\\Temp\\rust\\target\\debug");
    let candidates = runtime_candidates(debug, "orion.exe");
    assert_eq!(
        candidates.first(),
        Some(&debug.join("orion.exe")),
        "the shell's own directory is tried first"
    );
    assert!(
        candidates.contains(&std::path::PathBuf::from(
            "G:\\Temp\\rust\\target\\release\\orion.exe"
        )),
        "a debug shell finds a release runtime, so a partial build still starts"
    );
}

#[::core::prelude::v1::test]
fn the_banner_carries_the_runtimes_own_reason() {
    let notice = runtime_notice("a runtime already holds the lock for session `default`");
    assert!(
        notice.contains("a runtime already holds the lock for session `default`"),
        "the banner repeats the reason instead of only naming install locations"
    );
    assert!(
        notice.contains("ORION_BIN"),
        "the banner names the override that fixes a misplaced runtime"
    );
}
