//! Permission modes: one vocabulary across providers, and the flags each one
//! reads.
//!
//! t3code names four modes — Supervised, Auto-accept edits, Auto, Full access —
//! and each provider is asked in its own dialect. Orion keeps the same four
//! words so the composer means the same thing whichever agent is behind it, but
//! it only claims a mode where the installed CLI has a flag that was read from
//! the CLI itself. A mode a provider cannot enforce falls back to
//! [`AccessMode::Supervised`]: asking is always the safe answer.
//!
//! The mode is composed onto the pane's command line when the pane starts and
//! when it is restarted. It is never typed into a running agent: a permission
//! flag is a launch argument, and pretending a live pane changed its policy
//! would be a lie the reader could act on.

use serde::{Deserialize, Serialize};

use crate::protocol::AgentKind;

/// When the agent asks before it acts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccessMode {
    /// The agent asks before commands and file edits.
    #[default]
    Supervised,
    /// File edits are approved automatically; commands may still ask.
    AutoAccept,
    /// The provider's own review approves routine actions and asks about risky
    /// ones.
    Auto,
    /// Commands and edits run without approval prompts.
    FullAccess,
}

impl AccessMode {
    /// Every mode, loosest last, in the order a picker lists them.
    pub const ALL: [AccessMode; 4] = [
        AccessMode::Supervised,
        AccessMode::AutoAccept,
        AccessMode::Auto,
        AccessMode::FullAccess,
    ];

    /// The word the wire and the saved session use.
    pub fn wire(self) -> &'static str {
        match self {
            AccessMode::Supervised => "supervised",
            AccessMode::AutoAccept => "auto-accept",
            AccessMode::Auto => "auto",
            AccessMode::FullAccess => "full-access",
        }
    }

    /// Reads a mode from the wire. An unknown word is not a mode.
    pub fn from_wire(raw: &str) -> Option<Self> {
        Some(match raw {
            "supervised" => AccessMode::Supervised,
            "auto-accept" | "auto_accept" | "autoaccept" => AccessMode::AutoAccept,
            "auto" => AccessMode::Auto,
            "full-access" | "full_access" | "fullaccess" => AccessMode::FullAccess,
            _ => return None,
        })
    }

    /// The name the picker shows.
    pub fn label(self) -> &'static str {
        match self {
            AccessMode::Supervised => "Supervised",
            AccessMode::AutoAccept => "Auto-accept edits",
            AccessMode::Auto => "Auto",
            AccessMode::FullAccess => "Full access",
        }
    }

    /// One plain sentence, in the provider's terms rather than Orion's.
    pub fn detail(self) -> &'static str {
        match self {
            AccessMode::Supervised => "Asks before commands and file edits.",
            AccessMode::AutoAccept => "Approves file edits; commands may still ask.",
            AccessMode::Auto => "The provider approves routine actions and asks about risky ones.",
            AccessMode::FullAccess => "Runs commands and edits without approval prompts.",
        }
    }
}

/// The modes a provider CLI can actually be told to use.
///
/// Only providers whose flags were read from the installed CLI appear here.
/// Everything else answers `Supervised` only; a provider is added when its flag
/// is confirmed, not when it is guessed.
pub fn supports(kind: AgentKind, mode: AccessMode) -> bool {
    match kind {
        // `--permission-mode` accepts `default`, `acceptEdits`, and
        // `bypassPermissions`; there is no value for Auto, so Auto falls back
        // to asking.
        AgentKind::Claude => !matches!(mode, AccessMode::Auto),
        // `opencode --auto` auto-approves anything the config does not deny:
        // that is Full access, and there is no narrower flag.
        AgentKind::OpenCode => matches!(mode, AccessMode::Supervised | AccessMode::FullAccess),
        _ => matches!(mode, AccessMode::Supervised),
    }
}

/// The mode a provider will run in when asked for `mode`: the request itself
/// when it is supported, otherwise the safe fallback.
pub fn effective(kind: AgentKind, mode: AccessMode) -> AccessMode {
    if supports(kind, mode) {
        mode
    } else {
        AccessMode::Supervised
    }
}

/// The arguments this provider reads for this mode, in its own dialect.
///
/// A mode the provider cannot enforce composes no flag at all: the CLI starts
/// with its own safest default, which is what Supervised means here.
pub fn flags(kind: AgentKind, mode: AccessMode) -> Vec<String> {
    let mode = effective(kind, mode);
    let args: &[&str] = match (kind, mode) {
        (AgentKind::Claude, AccessMode::Supervised) => &["--permission-mode", "default"],
        (AgentKind::Claude, AccessMode::AutoAccept) => &["--permission-mode", "acceptEdits"],
        (AgentKind::Claude, AccessMode::FullAccess) => &["--permission-mode", "bypassPermissions"],
        (AgentKind::OpenCode, AccessMode::FullAccess) => &["--auto"],
        _ => &[],
    };
    args.iter().map(|arg| (*arg).to_string()).collect()
}

/// Puts the mode's flag on a pane's stored arguments.
///
/// The pane keeps the arguments it was launched with, and a restart rebuilds
/// its command from them, so the function first removes whatever permission
/// flag is already there. Applying a mode twice therefore yields the same
/// command line, and a mode change replaces the old flag instead of stacking a
/// second one behind it.
pub fn apply(kind: AgentKind, args: &[String], mode: AccessMode) -> Vec<String> {
    let mut out = strip(kind, args);
    out.extend(flags(kind, mode));
    out
}

/// The arguments with every permission flag this provider understands removed,
/// and nothing else touched.
fn strip(kind: AgentKind, args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match kind {
            // Skip the flag and the value that follows it, if any.
            AgentKind::Claude if arg == "--permission-mode" => {
                index += 2;
                continue;
            }
            AgentKind::Claude if arg.starts_with("--permission-mode=") => {
                index += 1;
                continue;
            }
            AgentKind::OpenCode if arg == "--auto" => {
                index += 1;
                continue;
            }
            _ => {}
        }
        out.push(arg.clone());
        index += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn every_mode_round_trips_through_the_wire() {
        for mode in AccessMode::ALL {
            assert_eq!(AccessMode::from_wire(mode.wire()), Some(mode));
        }
        assert_eq!(AccessMode::from_wire("yolo"), None);
        assert_eq!(AccessMode::default(), AccessMode::Supervised);
    }

    #[test]
    fn claude_reads_three_of_the_four_modes() {
        assert_eq!(
            flags(AgentKind::Claude, AccessMode::Supervised),
            args(&["--permission-mode", "default"])
        );
        assert_eq!(
            flags(AgentKind::Claude, AccessMode::AutoAccept),
            args(&["--permission-mode", "acceptEdits"])
        );
        assert_eq!(
            flags(AgentKind::Claude, AccessMode::FullAccess),
            args(&["--permission-mode", "bypassPermissions"])
        );
        // No `auto` value exists, so the pane asks instead of pretending.
        assert_eq!(
            effective(AgentKind::Claude, AccessMode::Auto),
            AccessMode::Supervised
        );
        assert_eq!(
            flags(AgentKind::Claude, AccessMode::Auto),
            args(&["--permission-mode", "default"])
        );
    }

    #[test]
    fn opencode_reads_full_access_and_nothing_narrower() {
        assert!(flags(AgentKind::OpenCode, AccessMode::Supervised).is_empty());
        assert!(flags(AgentKind::OpenCode, AccessMode::AutoAccept).is_empty());
        assert_eq!(
            flags(AgentKind::OpenCode, AccessMode::FullAccess),
            args(&["--auto"])
        );
    }

    #[test]
    fn a_provider_with_no_verified_flag_always_asks() {
        for kind in [AgentKind::Codex, AgentKind::Cursor, AgentKind::Pi] {
            for mode in AccessMode::ALL {
                assert_eq!(effective(kind, mode), AccessMode::Supervised);
                assert!(flags(kind, mode).is_empty());
            }
        }
    }

    #[test]
    fn applying_a_mode_twice_yields_one_flag() {
        let first = apply(
            AgentKind::Claude,
            &args(&["--resume", "abc"]),
            AccessMode::FullAccess,
        );
        assert_eq!(
            first,
            args(&["--resume", "abc", "--permission-mode", "bypassPermissions"])
        );
        let second = apply(AgentKind::Claude, &first, AccessMode::AutoAccept);
        assert_eq!(
            second,
            args(&["--resume", "abc", "--permission-mode", "acceptEdits"])
        );
        let third = apply(AgentKind::Claude, &second, AccessMode::Supervised);
        assert_eq!(
            third,
            args(&["--resume", "abc", "--permission-mode", "default"])
        );
    }

    #[test]
    fn an_equals_form_and_a_dangling_flag_are_both_stripped() {
        assert_eq!(
            apply(
                AgentKind::Claude,
                &args(&["--permission-mode=plan"]),
                AccessMode::Supervised
            ),
            args(&["--permission-mode", "default"])
        );
        assert_eq!(
            apply(
                AgentKind::Claude,
                &args(&["x", "--permission-mode"]),
                AccessMode::Supervised
            ),
            args(&["x", "--permission-mode", "default"])
        );
    }

    #[test]
    fn opencode_switching_to_supervised_drops_auto() {
        let args = apply(
            AgentKind::OpenCode,
            &args(&["--auto"]),
            AccessMode::Supervised,
        );
        assert!(args.is_empty());
    }

    #[test]
    fn arguments_that_are_not_permission_flags_are_left_alone() {
        let original = args(&["--auto", "--model", "x", "--permission-mode", "plan"]);
        let out = apply(AgentKind::Pi, &original, AccessMode::FullAccess);
        assert_eq!(out, original);
    }
}
