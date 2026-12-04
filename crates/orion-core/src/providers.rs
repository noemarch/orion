//! Provider catalog: which models each agent CLI can run, and how Orion asks it
//! to change.
//!
//! Orion drives the provider CLIs the user has already installed and signed in.
//! It never proxies a request, resells a token, or talks to a provider API, so
//! the catalog is a static list compiled into the binary: the equivalent of a
//! bundled manifest with no fetch step. A machine with no route to the internet
//! still names its models, and nothing here reports anything anywhere.
//!
//! The catalog is deliberately conservative. A provider appears with models
//! only where the CLI's own model names are known; a provider whose switch
//! command Orion has not verified is [`SwitchMode::Relaunch`], because a wrong
//! command typed into a live pane is worse than asking for a relaunch.

use crate::protocol::AgentKind;

/// One model a provider CLI can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelChoice {
    /// The id the CLI itself accepts on its command line or switch command.
    pub id: &'static str,
    /// The name a picker shows for this id.
    pub label: &'static str,
    /// Whether the CLI runs this model when no model is named.
    pub default: bool,
}

/// How a pane moves to another model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchMode {
    /// The CLI changes model from its own prompt: Orion types `command` into
    /// the pane, with `{model}` replaced by the chosen id, so the conversation
    /// continues in place.
    InPlace { command: &'static str },
    /// The CLI reads the model only when it starts: the choice is saved and
    /// applied the next time the pane is (re)launched.
    Relaunch,
    /// Orion knows no way to choose a model for this CLI.
    None,
}

impl SwitchMode {
    /// The word the wire uses for this mode.
    pub fn wire(self) -> &'static str {
        match self {
            SwitchMode::InPlace { .. } => "in_place",
            SwitchMode::Relaunch => "relaunch",
            SwitchMode::None => "none",
        }
    }

    /// The flag the CLI takes at launch, when Orion knows one.
    pub fn launch_flag(self) -> Option<&'static str> {
        match self {
            SwitchMode::InPlace { .. } | SwitchMode::Relaunch => Some("--model"),
            SwitchMode::None => None,
        }
    }

    /// The text that moves a live pane to `model`, when the CLI can do it from
    /// its prompt.
    pub fn in_place_command(self, model: &str) -> Option<String> {
        match self {
            SwitchMode::InPlace { command } => Some(command.replace("{model}", model)),
            SwitchMode::Relaunch | SwitchMode::None => None,
        }
    }
}

/// How a provider command reaches the pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandAction {
    /// Orion types the command into the pane's prompt; the provider runs it.
    Insert,
    /// Nothing is typed: the shell opens its own model picker and calls the model route.
    PickModel,
}

impl CommandAction {
    /// The word the wire uses for this action.
    pub fn wire(self) -> &'static str {
        match self {
            CommandAction::Insert => "insert",
            CommandAction::PickModel => "pick_model",
        }
    }
}

/// One command a provider understands from its own prompt. Orion never executes these itself:
/// an `insert` command is text for the pane, and a `pick_model` is an Orion action the shell
/// performs against the model route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderCommand {
    pub name: &'static str,
    pub description: &'static str,
    pub action: CommandAction,
}

/// What Orion knows about one provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderProfile {
    pub models: &'static [ModelChoice],
    pub switch: SwitchMode,
    /// Commands the provider understands from its prompt, where Orion knows them.
    pub commands: &'static [ProviderCommand],
}

impl ProviderProfile {
    /// Whether `id` is a model this provider names.
    pub fn names(&self, id: &str) -> bool {
        self.models.iter().any(|model| model.id == id)
    }

    /// The model the CLI runs when nothing is named, if the catalog knows it.
    pub fn default_model(&self) -> Option<&'static ModelChoice> {
        self.models.iter().find(|model| model.default)
    }
}

/// Claude Code's model aliases. The CLI resolves these to the account's current
/// build of that tier, so they stay valid across releases; `/model` is the
/// CLI's own in-session switch and keeps the conversation.
const CLAUDE_MODELS: &[ModelChoice] = &[
    ModelChoice {
        id: "opus",
        label: "Opus",
        default: false,
    },
    ModelChoice {
        id: "sonnet",
        label: "Sonnet",
        default: true,
    },
    ModelChoice {
        id: "haiku",
        label: "Haiku",
        default: false,
    },
];

const CLAUDE_COMMANDS: &[ProviderCommand] = &[ProviderCommand {
    name: "clear",
    description: "Start a fresh provider session",
    action: CommandAction::Insert,
}];

const CLAUDE: ProviderProfile = ProviderProfile {
    models: CLAUDE_MODELS,
    switch: SwitchMode::InPlace {
        command: "/model {model}",
    },
    commands: CLAUDE_COMMANDS,
};

/// Codex names its models per account and plan, and its TUI switch is a picker
/// rather than an argument, so Orion saves the choice and applies `--model` on
/// the next launch instead of typing into the pane.
const CODEX_MODELS: &[ModelChoice] = &[
    ModelChoice {
        id: "gpt-5-codex",
        label: "GPT-5 Codex",
        default: true,
    },
    ModelChoice {
        id: "gpt-5",
        label: "GPT-5",
        default: false,
    },
];

const CODEX: ProviderProfile = ProviderProfile {
    models: CODEX_MODELS,
    switch: SwitchMode::Relaunch,
    commands: &[],
};

/// OpenCode addresses a model by provider-qualified id.
const OPENCODE_MODELS: &[ModelChoice] = &[
    ModelChoice {
        id: "anthropic/claude-sonnet-4-5",
        label: "Claude Sonnet 4.5 (Anthropic)",
        default: true,
    },
    ModelChoice {
        id: "openai/gpt-5",
        label: "GPT-5 (OpenAI)",
        default: false,
    },
];

const OPENCODE: ProviderProfile = ProviderProfile {
    models: OPENCODE_MODELS,
    switch: SwitchMode::Relaunch,
    commands: &[],
};

/// Pi requires `--provider` beside `--model`, and rejects flags that change its
/// execution mode, so Orion only ever supplies the launch flag.
const PI_MODELS: &[ModelChoice] = &[
    ModelChoice {
        id: "anthropic/claude-sonnet-4-5",
        label: "Claude Sonnet 4.5 (Anthropic)",
        default: true,
    },
    ModelChoice {
        id: "openai/gpt-5",
        label: "GPT-5 (OpenAI)",
        default: false,
    },
];

const PI: ProviderProfile = ProviderProfile {
    models: PI_MODELS,
    switch: SwitchMode::Relaunch,
    commands: &[],
};

/// Providers Orion cannot name a model for. The pane keeps whatever the CLI
/// chose for itself; Orion never invents a flag.
const UNKNOWN: ProviderProfile = ProviderProfile {
    models: &[],
    switch: SwitchMode::None,
    commands: &[],
};

/// The catalog entry for a provider kind.
///
/// Shells are not providers: a shell pane runs a shell, and asking it to change
/// model is meaningless. They answer [`SwitchMode::None`] like any provider
/// Orion has no models for.
pub fn profile(kind: AgentKind) -> &'static ProviderProfile {
    match kind {
        AgentKind::Claude => &CLAUDE,
        AgentKind::Codex => &CODEX,
        AgentKind::OpenCode => &OPENCODE,
        AgentKind::Pi => &PI,
        _ => &UNKNOWN,
    }
}

/// Every provider the catalog names models for, in the order `/api/agents`
/// lists agents.
pub fn named_providers() -> Vec<AgentKind> {
    crate::agents::AgentRegistry::discover_all()
        .into_iter()
        .map(|agent| agent.kind)
        .filter(|kind| !profile(*kind).models.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn every_named_provider_has_exactly_one_default_model() {
        for kind in named_providers() {
            let profile = profile(kind);
            assert!(
                !profile.models.is_empty(),
                "{:?} is listed but names no model",
                kind
            );
            assert_eq!(
                profile.models.iter().filter(|m| m.default).count(),
                1,
                "{:?} must name exactly one default model",
                kind
            );
        }
    }

    #[::core::prelude::v1::test]
    fn model_ids_are_unique_within_a_provider() {
        for kind in named_providers() {
            let profile = profile(kind);
            for (index, model) in profile.models.iter().enumerate() {
                assert!(
                    !profile.models[index + 1..]
                        .iter()
                        .any(|other| other.id == model.id),
                    "{:?} names {:?} twice",
                    kind,
                    model.id
                );
                assert!(!model.id.trim().is_empty(), "{:?} has an empty id", kind);
            }
        }
    }

    #[::core::prelude::v1::test]
    fn the_catalog_covers_the_four_providers_the_brief_names() {
        for kind in [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::OpenCode,
            AgentKind::Pi,
        ] {
            assert!(
                !profile(kind).models.is_empty(),
                "{:?} must name models",
                kind
            );
        }
    }

    #[::core::prelude::v1::test]
    fn an_unknown_provider_names_no_model_and_switches_nothing() {
        let profile = profile(AgentKind::Devin);
        assert!(profile.models.is_empty());
        assert_eq!(profile.switch, SwitchMode::None);
        assert_eq!(profile.switch.launch_flag(), None);
        assert_eq!(profile.switch.in_place_command("anything"), None);
    }

    #[::core::prelude::v1::test]
    fn claude_switches_in_place_by_typing_its_own_command() {
        let profile = profile(AgentKind::Claude);
        assert_eq!(
            profile.switch,
            SwitchMode::InPlace {
                command: "/model {model}"
            }
        );
        assert_eq!(
            profile.switch.in_place_command("opus").as_deref(),
            Some("/model opus")
        );
        assert!(profile.names("sonnet"));
        assert!(!profile.names("claude-sonnet-4-5"));
    }

    #[::core::prelude::v1::test]
    fn a_relaunch_provider_never_types_into_the_pane() {
        let profile = profile(AgentKind::Codex);
        assert_eq!(profile.switch, SwitchMode::Relaunch);
        assert_eq!(profile.switch.in_place_command("gpt-5"), None);
        assert_eq!(profile.switch.launch_flag(), Some("--model"));
    }

    #[::core::prelude::v1::test]
    fn only_claude_code_names_a_command_and_nobody_invents_one() {
        let claude = profile(AgentKind::Claude);
        assert_eq!(claude.commands.len(), 1);
        assert_eq!(claude.commands[0].name, "clear");
        assert_eq!(claude.commands[0].action, CommandAction::Insert);
        assert!(!claude.commands[0].description.is_empty());
        for kind in [AgentKind::Codex, AgentKind::OpenCode, AgentKind::Pi] {
            assert!(
                profile(kind).commands.is_empty(),
                "{:?} must not name a command Orion has not verified",
                kind
            );
        }
        assert!(profile(AgentKind::Devin).commands.is_empty());
    }
}
