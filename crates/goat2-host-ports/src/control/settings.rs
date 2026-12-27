//! The settings allowlist, descriptors, validation and CLI value parsing (moved from goat2-host
//! `control/settings.rs`, PART_HOT Wave 2 W2-ports). The `environment.settings_read` /
//! `environment.settings_update` handlers stay in goat2-host.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;

use goat2_contracts::{
    AgentToolListing, ClientFrame, CursorNameLabel, GoatBotAlertsKnown, HostSettings,
    MAX_AUTOMATIC_GIT_FETCH_INTERVAL_MS, McpSecretInput, McpSecretSource, McpServerConfig,
    McpServerInput, MemoryEpisodicRetention, ModelSelection, SnoozePresetInput,
    StorageCleanupSettingsPatch, THREAD_TITLE_INSTRUCTIONS_MAX_UTF16, WorktreeCleanupPatch,
    is_ecmascript_whitespace, is_reserved_mcp_server_name, limits::MAX_SNOOZE_PRESETS,
    validate_mcp_server_name,
};
use serde_json::{Map, Value, json};

use crate::api::{CommandError, ErrorCode, Reason, SurfaceError, SurfaceResult, command_error};

/// Enforce `allowedModelProviders` and map policy violations to a [`CommandError`].
#[allow(clippy::result_large_err)] // discipline-allow: suppression-reason matches host command CommandError boundary
pub fn check_provider_allowed_cmd(
    providers: &goat2_host_engines::providers::Providers,
    instance_id: &str,
) -> Result<(), CommandError> {
    providers
        .check_model_provider_allowed(instance_id)
        .map_err(|v| command_error(Reason::NotAllowed, v.message))
}

/// Validate that `instance_id` exists, is enabled, and is allowed by `allowedModelProviders`.
#[allow(clippy::result_large_err)] // discipline-allow: suppression-reason matches host command CommandError boundary
pub fn validate_provider_enabled_and_allowed_cmd(
    providers: &goat2_host_engines::providers::Providers,
    instance_id: &str,
) -> Result<(), CommandError> {
    providers
        .validate_instance_enabled_and_allowed(instance_id)
        .map_err(|(denied, msg)| {
            command_error(
                if denied {
                    Reason::NotAllowed
                } else {
                    Reason::InvalidRequest
                },
                msg,
            )
        })
}

/// Enforce `allowedModelProviders` and map policy violations to a typed MCP [`SurfaceResult`].
pub fn check_provider_allowed_surface(
    providers: &goat2_host_engines::providers::Providers,
    instance_id: &str,
) -> Result<(), Box<SurfaceResult>> {
    providers
        .check_model_provider_allowed(instance_id)
        .map_err(|v| {
            Box::new(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                goat2_host_engines::providers::ERR_MODEL_PROVIDER_NOT_ALLOWED,
                v.message,
                false,
            ))
        })
}

/// Normalized `(github_account_choice_patch, github_account_choices)` validated for `UpdateSettings`.
pub type NormalizedGithubAccountSettings = (
    Option<(String, Option<String>)>,
    Option<BTreeMap<String, String>>,
);

/// Validate and normalize `githubAccountChoicePatch` / `githubAccountChoices` and optional
/// `proactiveBot` fields for `ClientFrame::UpdateSettings`.
#[allow(clippy::result_large_err)] // discipline-allow: suppression-reason matches host command CommandError boundary
pub fn validate_update_settings_extras(
    github_account_choices: Option<BTreeMap<String, String>>,
    github_account_choice_patch: Option<BTreeMap<String, Option<String>>>,
    proactive_bot: Option<&goat2_contracts::ProactiveBotSettings>,
    normalize_host: impl Fn(&str) -> Option<String>,
) -> Result<NormalizedGithubAccountSettings, CommandError> {
    if github_account_choices.is_some() && github_account_choice_patch.is_some() {
        return Err(command_error(
            Reason::InvalidRequest,
            "Choose one GitHub account update form.",
        ));
    }
    let patch = if let Some(patch) = github_account_choice_patch {
        if patch.len() != 1 {
            return Err(command_error(
                Reason::InvalidRequest,
                "Choose exactly one GitHub account host.",
            ));
        }
        let Some((host, login)) = patch.into_iter().next() else {
            return Err(command_error(
                Reason::InvalidRequest,
                "Choose exactly one GitHub account host.",
            ));
        };
        let host = normalize_host(&host)
            .ok_or_else(|| command_error(Reason::InvalidRequest, "Invalid GitHub account host."))?;
        Some((host, login))
    } else {
        None
    };
    let choices = if let Some(choices) = github_account_choices {
        let mut normalized = BTreeMap::new();
        for (host, login) in choices {
            let host = normalize_host(&host).ok_or_else(|| {
                command_error(Reason::InvalidRequest, "Invalid GitHub account host.")
            })?;
            if normalized.insert(host, login).is_some() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "Duplicate GitHub account host.",
                ));
            }
        }
        Some(normalized)
    } else {
        None
    };
    if let Some(err) = proactive_bot.and_then(|p| p.validate().err()) {
        return Err(command_error(Reason::InvalidRequest, err));
    }
    Ok((patch, choices))
}

pub const MAX_READ_KEYS: usize = 64;
pub const MAX_SETTING_FILE_BYTES: u64 = 1024 * 1024;

pub const AGENT_WRITABLE_KEYS: [&str; 21] = [
    "computerUseEnabled",
    "promptSuggestions",
    "newWorktreesStartFromOrigin",
    "textGenerationModelSelection",
    "sourceControlWritingStyle",
    "sourceControlCustomInstructions",
    "followChangeRequestTemplates",
    "threadTitleInstructions",
    "disabledGlobalSkills",
    "disabledBuiltInSkills",
    "agentToolListing",
    "mcpLazyStartServers",
    "mcpEagerServers",
    "storageCleanup",
    "worktreeCleanup",
    "snoozePresets",
    "snoozeLimitedThreads",
    "autoResumeLimitedThreads",
    "automaticGitFetchInterval",
    "sidebarAutoSettleOnMerge",
    "sidebarAutoSettleKeepPullRequests",
];

pub const PERSON_ONLY_KEYS: [&str; 57] = [
    "driverDefaultAccounts",
    "providerAccountOrder",
    "pausedAccounts",
    "automaticAccountSwitching",
    "excludeApiKeysFromAutoSwitch",
    "codexAllowExtraCredits",
    "runningSessionSwitchPolicy",
    "claudeOAuthUsageChecks",
    "defaultExecutionMachine",
    "pullRequestWatchPolicy",
    "githubAccountChoices",
    "mcpServers",
    "goatBotAlerts",
    "notifications",
    "proactiveBot",
    "allowedModelProviders",
    "keepAwakeWhileAgentsWork",
    "artifactStorageLimitGiB",
    "projectServerIdleMinutes",
    "projectServerMaxPerProject",
    "projectServerMaxGlobal",
    "projectServerMemoryCapMiB",
    "keepAwakeDisplay",
    "hubStandbyReplication",
    "hubStandbyMachines",
    "lanConnections",
    "directMode",
    "penImpl",
    "publicWebhookBaseUrl",
    "automaticRuntimeUpdates",
    "automaticServerUpdates",
    "automaticUpdateWindow",
    "enableAgentThemeWrites",
    "cuaStrictInputGuards",
    "enableComputerScreenCapture",
    "finalConfirm",
    "vaultFenceEnabled",
    "enableAgentBrowserAccess",
    "blockedBrowserHosts",
    "browserCaptureRedaction",
    "showAgentCursor",
    "cursorNameLabel",
    "cursorWindowBorder",
    "memoryEnabled",
    "memorySyncEnabled",
    "memoryEpisodicRetention",
    "memoryDreamEnabled",
    "memoryDreamRequireL1Approval",
    "memoryDreamModel",
    "memoryDreamAuthorizedProviders",
    "memorySemanticEnabled",
    "tailscaleProxyRouting",
    "cliProxyEnabled",
    "cliProxyEndpoint",
    "providerOrder",
    "modelFavorites",
    "remoteLiveAccess",
];

pub const ALL_KNOWN_KEYS: [&str; 78] = [
    "driverDefaultAccounts",
    "providerAccountOrder",
    "pausedAccounts",
    "automaticAccountSwitching",
    "excludeApiKeysFromAutoSwitch",
    "codexAllowExtraCredits",
    "runningSessionSwitchPolicy",
    "claudeOAuthUsageChecks",
    "defaultExecutionMachine",
    "pullRequestWatchPolicy",
    "githubAccountChoices",
    "computerUseEnabled",
    "cuaStrictInputGuards",
    "enableComputerScreenCapture",
    "finalConfirm",
    "vaultFenceEnabled",
    "promptSuggestions",
    "enableAgentBrowserAccess",
    "blockedBrowserHosts",
    "browserCaptureRedaction",
    "newWorktreesStartFromOrigin",
    "textGenerationModelSelection",
    "sourceControlWritingStyle",
    "sourceControlCustomInstructions",
    "followChangeRequestTemplates",
    "threadTitleInstructions",
    "disabledGlobalSkills",
    "disabledBuiltInSkills",
    "agentToolListing",
    "mcpLazyStartServers",
    "mcpEagerServers",
    "storageCleanup",
    "worktreeCleanup",
    "snoozePresets",
    "snoozeLimitedThreads",
    "autoResumeLimitedThreads",
    "automaticGitFetchInterval",
    "sidebarAutoSettleOnMerge",
    "sidebarAutoSettleKeepPullRequests",
    "mcpServers",
    "goatBotAlerts",
    "keepAwakeWhileAgentsWork",
    "artifactStorageLimitGiB",
    "projectServerIdleMinutes",
    "projectServerMaxPerProject",
    "projectServerMaxGlobal",
    "projectServerMemoryCapMiB",
    "keepAwakeDisplay",
    "hubStandbyReplication",
    "hubStandbyMachines",
    "lanConnections",
    "directMode",
    "penImpl",
    "publicWebhookBaseUrl",
    "automaticRuntimeUpdates",
    "automaticServerUpdates",
    "automaticUpdateWindow",
    "enableAgentThemeWrites",
    "showAgentCursor",
    "cursorNameLabel",
    "cursorWindowBorder",
    "memoryEnabled",
    "memorySyncEnabled",
    "memoryEpisodicRetention",
    "memoryDreamEnabled",
    "memoryDreamRequireL1Approval",
    "memoryDreamModel",
    "memoryDreamAuthorizedProviders",
    "memorySemanticEnabled",
    "tailscaleProxyRouting",
    "cliProxyEnabled",
    "cliProxyEndpoint",
    "providerOrder",
    "modelFavorites",
    "remoteLiveAccess",
    "notifications",
    "proactiveBot",
    "allowedModelProviders",
];

/// Metadata describing one `HostSettings` field for CLI discovery and documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingDescriptor {
    pub key: &'static str,
    pub value_type: &'static str,
    pub agent_writable: bool,
    pub description: &'static str,
}

pub const ALL_SETTING_DESCRIPTORS: [SettingDescriptor; 78] = [
    SettingDescriptor {
        key: "driverDefaultAccounts",
        value_type: "object",
        agent_writable: false,
        description: "The account each provider uses when a new session names none ({driver: instance id}).",
    },
    SettingDescriptor {
        key: "providerAccountOrder",
        value_type: "object",
        agent_writable: false,
        description: "Per provider, the order its other accounts are tried in when the default cannot take work ({driver: [instance id]}).",
    },
    SettingDescriptor {
        key: "pausedAccounts",
        value_type: "object",
        agent_writable: false,
        description: "Per provider, accounts that are never chosen for a session that names no account ({driver: [instance id]}).",
    },
    SettingDescriptor {
        key: "automaticAccountSwitching",
        value_type: "boolean",
        agent_writable: false,
        description: "Let GOAT move work off an account that cannot take it (on by default).",
    },
    SettingDescriptor {
        key: "excludeApiKeysFromAutoSwitch",
        value_type: "boolean",
        agent_writable: false,
        description: "Never choose an API key account in place of a closed one, since it bills per use (on by default).",
    },
    SettingDescriptor {
        key: "codexAllowExtraCredits",
        value_type: "boolean",
        agent_writable: false,
        description: "Let Codex go on with paid credits after the plan limits are used up (off by default).",
    },
    SettingDescriptor {
        key: "runningSessionSwitchPolicy",
        value_type: "string",
        agent_writable: false,
        description: "What running sessions do when their provider account is switched (ask, restart or keep).",
    },
    SettingDescriptor {
        key: "claudeOAuthUsageChecks",
        value_type: "boolean",
        agent_writable: false,
        description: "Let GOAT read Claude usage with the account's own sign-in when a person asks for it (off by default).",
    },
    SettingDescriptor {
        key: "defaultExecutionMachine",
        value_type: "string",
        agent_writable: false,
        description: "Where new work starts (last, hub, or a machine node id).",
    },
    SettingDescriptor {
        key: "pullRequestWatchPolicy",
        value_type: "object",
        agent_writable: false,
        description: "Policy for watched pull request events.",
    },
    SettingDescriptor {
        key: "githubAccountChoices",
        value_type: "object",
        agent_writable: false,
        description: "Preferred GitHub CLI account per forge host.",
    },
    SettingDescriptor {
        key: "computerUseEnabled",
        value_type: "boolean",
        agent_writable: true,
        description: "Enable computer use automation on this host. Agents may turn it off; only a person turns it on (#4146).",
    },
    SettingDescriptor {
        key: "newWorktreesStartFromOrigin",
        value_type: "boolean",
        agent_writable: true,
        description: "Default new worktrees to start from the remote-tracking base ref.",
    },
    SettingDescriptor {
        key: "textGenerationModelSelection",
        value_type: "object",
        agent_writable: true,
        description: "Model selection used for background text generation such as thread titles.",
    },
    SettingDescriptor {
        key: "sourceControlWritingStyle",
        value_type: "enum",
        agent_writable: true,
        description: "Writing style for generated source-control text.",
    },
    SettingDescriptor {
        key: "sourceControlCustomInstructions",
        value_type: "string",
        agent_writable: true,
        description: "Custom source-control writing instructions.",
    },
    SettingDescriptor {
        key: "followChangeRequestTemplates",
        value_type: "boolean",
        agent_writable: true,
        description: "Follow repository change-request templates.",
    },
    SettingDescriptor {
        key: "threadTitleInstructions",
        value_type: "string",
        agent_writable: true,
        description: "Extra instructions appended when generating thread titles.",
    },
    SettingDescriptor {
        key: "disabledGlobalSkills",
        value_type: "string[]",
        agent_writable: true,
        description: "Global skill identifiers disabled on this host.",
    },
    SettingDescriptor {
        key: "disabledBuiltInSkills",
        value_type: "string[]",
        agent_writable: true,
        description: "Built-in skill names disabled on this host.",
    },
    SettingDescriptor {
        key: "agentToolListing",
        value_type: "enum",
        agent_writable: true,
        description: "Agent tool listing profile exposed to models (core, full, or core_eval).",
    },
    SettingDescriptor {
        key: "storageCleanup",
        value_type: "object",
        agent_writable: true,
        description: "Host worktree and storage cleanup retention settings.",
    },
    SettingDescriptor {
        key: "worktreeCleanup",
        value_type: "object|null",
        agent_writable: true,
        description: "Optional override for worktree cleanup policy (null clears the override).",
    },
    SettingDescriptor {
        key: "snoozePresets",
        value_type: "array",
        agent_writable: true,
        description: "Ordered list of thread snooze menu presets.",
    },
    SettingDescriptor {
        key: "snoozeLimitedThreads",
        value_type: "boolean",
        agent_writable: true,
        description: "Automatically snooze threads that hit a provider usage limit until reset.",
    },
    SettingDescriptor {
        key: "autoResumeLimitedThreads",
        value_type: "boolean",
        agent_writable: true,
        description: "Automatically resume usage-limited threads once the limit resets.",
    },
    SettingDescriptor {
        key: "sidebarAutoSettleOnMerge",
        value_type: "boolean",
        agent_writable: true,
        description: "Automatically settle threads when their linked pull requests merge or close.",
    },
    SettingDescriptor {
        key: "sidebarAutoSettleKeepPullRequests",
        value_type: "boolean",
        agent_writable: true,
        description: "Keep threads with open pull requests out of inactivity auto-settlement.",
    },
    SettingDescriptor {
        key: "mcpLazyStartServers",
        value_type: "string[]",
        agent_writable: true,
        description: "Names of stdio MCP servers started on first use and stopped after two idle minutes when the host's lazy default is off (GOAT2_MCP_LAZY_DEFAULT=0); applies to new sessions.",
    },
    SettingDescriptor {
        key: "mcpEagerServers",
        value_type: "string[]",
        agent_writable: true,
        description: "Names of stdio MCP servers that start with every session and stay up; every other stdio server starts on first use and stops after two idle minutes; applies to new sessions.",
    },
    SettingDescriptor {
        key: "mcpServers",
        value_type: "object",
        agent_writable: false,
        description: "Configured external MCP servers (redacted metadata; secrets stored separately).",
    },
    SettingDescriptor {
        key: "goatBotAlerts",
        value_type: "enum",
        agent_writable: false,
        description: "Bot attention notification routing (needs_you, needs_you_and_results, or off).",
    },
    SettingDescriptor {
        key: "keepAwakeWhileAgentsWork",
        value_type: "boolean",
        agent_writable: false,
        description: "Keep this machine awake while agents are actively running.",
    },
    SettingDescriptor {
        key: "artifactStorageLimitGiB",
        value_type: "number",
        agent_writable: false,
        description: "How much compressed text this machine's artifacts may use, in GiB (1 to 1024, default 10). The search index comes on top.",
    },
    SettingDescriptor {
        key: "projectServerIdleMinutes",
        value_type: "number",
        agent_writable: false,
        description: "Minutes without use after which a project server is stopped, unless a person keeps it running (1 to 1440, default 30).",
    },
    SettingDescriptor {
        key: "projectServerMaxPerProject",
        value_type: "number",
        agent_writable: false,
        description: "How many servers one project may run at once (1 to 6, default 3).",
    },
    SettingDescriptor {
        key: "projectServerMaxGlobal",
        value_type: "number",
        agent_writable: false,
        description: "How many project servers this machine may run at once (1 to 16, default 8).",
    },
    SettingDescriptor {
        key: "projectServerMemoryCapMiB",
        value_type: "number",
        agent_writable: false,
        description: "Memory one project server may use, in MiB (256 to 6144, default 2048). One over it for a minute is ended.",
    },
    SettingDescriptor {
        key: "keepAwakeDisplay",
        value_type: "boolean",
        agent_writable: false,
        description: "Also keep the display awake while keep-awake assertions are active.",
    },
    SettingDescriptor {
        key: "hubStandbyReplication",
        value_type: "boolean",
        agent_writable: false,
        description: "Copy this machine's bots to a standby machine in the background while it is the bots' home (off by default).",
    },
    SettingDescriptor {
        key: "hubStandbyMachines",
        value_type: "string[]",
        agent_writable: false,
        description: "Node ids that may hold the standby copy of this machine's bots; empty lets GOAT choose.",
    },
    SettingDescriptor {
        key: "lanConnections",
        value_type: "boolean",
        agent_writable: false,
        description: "Let other machines and phones connect to this one directly on this network (off on Windows).",
    },
    SettingDescriptor {
        key: "directMode",
        value_type: "enum",
        agent_writable: false,
        description: "How other machines and phones reach this one directly: off (relays only), tailnet (Tailscale addresses only) or lan (this network and Tailscale); off on Windows.",
    },
    SettingDescriptor {
        key: "penImpl",
        value_type: "enum",
        agent_writable: false,
        description: "Labs: which Pen implementation this machine runs at its next start, rust (default) or go (a temporary opt-out); GOAT_PEN_IMPL in the host's environment wins.",
    },
    SettingDescriptor {
        key: "publicWebhookBaseUrl",
        value_type: "string|null",
        agent_writable: false,
        description: "Public https address senders use to reach this host's webhooks, shown in webhook addresses; empty clears it.",
    },
    SettingDescriptor {
        key: "automaticRuntimeUpdates",
        value_type: "boolean",
        agent_writable: false,
        description: "Update provider CLIs and OpenCodex on this machine while it is idle (an OpenCodex Child follows its Home).",
    },
    SettingDescriptor {
        key: "automaticServerUpdates",
        value_type: "boolean",
        agent_writable: false,
        description: "Update this machine's GOAT 2 server on its release channel while it is idle (an OpenCodex Child follows its Home).",
    },
    SettingDescriptor {
        key: "automaticUpdateWindow",
        value_type: "object|null",
        agent_writable: false,
        description: "The daily local time, such as 04:00-05:00, at which automatic updates stop running threads instead of waiting for them; null always waits.",
    },
    SettingDescriptor {
        key: "enableAgentThemeWrites",
        value_type: "boolean",
        agent_writable: false,
        description: "Allow agents with settings access to publish environment themes.",
    },
    SettingDescriptor {
        key: "cuaStrictInputGuards",
        value_type: "boolean",
        agent_writable: false,
        description: "Enforce strict computer-use input guards (paste block, chat send confirmation, table-cell edit guard).",
    },
    SettingDescriptor {
        key: "enableComputerScreenCapture",
        value_type: "boolean",
        agent_writable: false,
        description: "Let computer use capture screen pixels; off keeps it to the accessibility tree.",
    },
    SettingDescriptor {
        key: "finalConfirm",
        value_type: "boolean",
        agent_writable: false,
        description: "Pause once before externally visible sends, posts, purchases, deletions, or final submits in normal threads (default false).",
    },
    SettingDescriptor {
        key: "vaultFenceEnabled",
        value_type: "boolean",
        agent_writable: false,
        description: "Start agents behind the Vault fence, which keeps them out of GOAT's data folders and the Keychain (default false).",
    },
    SettingDescriptor {
        key: "promptSuggestions",
        value_type: "boolean",
        agent_writable: true,
        description: "Offer a predicted next prompt in the composer after a run completes (default true).",
    },
    SettingDescriptor {
        key: "enableAgentBrowserAccess",
        value_type: "boolean",
        agent_writable: false,
        description: "Allow agents to use browser tabs on this machine (off refuses every agent tab call).",
    },
    SettingDescriptor {
        key: "blockedBrowserHosts",
        value_type: "array",
        agent_writable: false,
        description: "Hosts agent browser tabs may never reach, each with its subdomains (bare host names; [] clears).",
    },
    SettingDescriptor {
        key: "browserCaptureRedaction",
        value_type: "enum",
        agent_writable: false,
        description: "Where browser captures hide passwords and secrets: all sites, all but localhost (default), or none.",
    },
    SettingDescriptor {
        key: "showAgentCursor",
        value_type: "boolean",
        agent_writable: false,
        description: "Display the agent cursor overlay during screen automation.",
    },
    SettingDescriptor {
        key: "cursorNameLabel",
        value_type: "enum",
        agent_writable: false,
        description: "When to show the bot name badge beside the agent cursor (minimal or always).",
    },
    SettingDescriptor {
        key: "cursorWindowBorder",
        value_type: "boolean",
        agent_writable: false,
        description: "Highlight controlled desktop windows with a native border.",
    },
    SettingDescriptor {
        key: "memoryEnabled",
        value_type: "boolean",
        agent_writable: false,
        description: "Enable the local memory layer on this host.",
    },
    SettingDescriptor {
        key: "memorySyncEnabled",
        value_type: "boolean",
        agent_writable: false,
        description: "Enable multi-device memory synchronization over Pen.",
    },
    SettingDescriptor {
        key: "memoryEpisodicRetention",
        value_type: "enum",
        agent_writable: false,
        description: "Retention policy for daily episodic memory shards (never, 30d, or 90d).",
    },
    SettingDescriptor {
        key: "memoryDreamEnabled",
        value_type: "boolean",
        agent_writable: false,
        description: "Enable scheduled background memory dreaming consolidation.",
    },
    SettingDescriptor {
        key: "memoryDreamRequireL1Approval",
        value_type: "boolean",
        agent_writable: false,
        description: "Require user approval before memory dreaming modifies L1 memory.",
    },
    SettingDescriptor {
        key: "memoryDreamModel",
        value_type: "object",
        agent_writable: false,
        description: "Dreaming model policy (auto, pinned model selection, or deterministic_only).",
    },
    SettingDescriptor {
        key: "memoryDreamAuthorizedProviders",
        value_type: "array",
        agent_writable: false,
        description: "Dreaming provider authorization rules ([] = connected providers enabled by default; !<id> opts out a provider; !* opts out all unless explicitly listed).",
    },
    SettingDescriptor {
        key: "memorySemanticEnabled",
        value_type: "boolean",
        agent_writable: false,
        description: "Enable local semantic memory embeddings on this host.",
    },
    SettingDescriptor {
        key: "automaticGitFetchInterval",
        value_type: "integer",
        agent_writable: true,
        description: "Automatic background Git upstream fetch interval in milliseconds (0 disables; max 86400000).",
    },
    SettingDescriptor {
        key: "tailscaleProxyRouting",
        value_type: "boolean",
        agent_writable: false,
        description: "Opt-in flag permitting Tailscale tailnet addresses (100.64.0.0/10, *.ts.net) for the optional secondary CLI proxy.",
    },
    SettingDescriptor {
        key: "cliProxyEnabled",
        value_type: "boolean",
        agent_writable: false,
        description: "Enable the optional secondary CLI proxy (strictly isolated from OpenCodex).",
    },
    SettingDescriptor {
        key: "cliProxyEndpoint",
        value_type: "string|null",
        agent_writable: false,
        description: "Optional loopback or Tailscale endpoint URL for the secondary CLI proxy (null clears).",
    },
    SettingDescriptor {
        key: "providerOrder",
        value_type: "array",
        agent_writable: false,
        description: "Provider instance ids in the order Settings > Providers and the model picker show them ([] is the built-in order).",
    },
    SettingDescriptor {
        key: "modelFavorites",
        value_type: "array",
        agent_writable: false,
        description: "Models the person starred in the model picker ({provider, model} each, in the order starred).",
    },
    SettingDescriptor {
        key: "remoteLiveAccess",
        value_type: "object",
        agent_writable: false,
        description: "How far other devices reach this machine's live devices, desktop and browser (off, view or control each; default control).",
    },
    SettingDescriptor {
        key: "notifications",
        value_type: "object",
        agent_writable: false,
        description: "Host-owned cross-surface notification policy (quiet hours, turn completion mode, phone-away and desktop-hold timing).",
    },
    SettingDescriptor {
        key: "proactiveBot",
        value_type: "object",
        agent_writable: false,
        description: "Proactive bot activity harvesting, channel opt-ins, quiet hours folding, and morning briefing schedule.",
    },
    SettingDescriptor {
        key: "allowedModelProviders",
        value_type: "string[]",
        agent_writable: false,
        description: "Allowlist of model provider instance IDs, driver kinds, or ACP agent IDs permitted on this host (empty allows all configured providers).",
    },
];

/// Returns static descriptors for every field defined on `HostSettings`.
pub fn all_setting_descriptors() -> &'static [SettingDescriptor] {
    &ALL_SETTING_DESCRIPTORS
}

/// Returns `true` if `key` is a known `HostSettings` field name (camelCase).
pub fn is_known_key(key: &str) -> bool {
    AGENT_WRITABLE_KEYS.contains(&key) || PERSON_ONLY_KEYS.contains(&key)
}

/// Returns `true` if `key` is in the agent-writable allowlist.
pub fn is_agent_writable(key: &str) -> bool {
    AGENT_WRITABLE_KEYS.contains(&key)
}

pub fn is_person_only(key: &str) -> bool {
    PERSON_ONLY_KEYS.contains(&key)
}

pub fn person_only_reason(key: &str) -> &'static str {
    match key {
        "defaultExecutionMachine" => {
            "It decides where the person's new work runs. A person chooses it."
        }
        "mcpServers" => "External MCP server configuration is person-only.",
        "goatBotAlerts" => "Bot notification routing is person-only.",
        "notifications" => "Cross-surface notification policy is person-only.",
        "proactiveBot" => {
            "Proactive bot harvesting, channel opt-ins, and briefing schedules are person-only. The main bot changes them only in its own chat with the person, with bot.proactive_update, where it also picks the channels it reads. Reading never lets it post."
        }
        "allowedModelProviders" => "Model provider allowlist policy is person-only.",
        "driverDefaultAccounts" => {
            "A person chooses which account a provider uses. An agent changes one with provider.use, which has its own approval."
        }
        "providerAccountOrder" => {
            "A person chooses the order of their accounts. An agent changes it with provider.update, which has its own approval."
        }
        "pausedAccounts" => {
            "A person decides which of their accounts are paused. An agent pauses one with provider.update, which has its own approval."
        }
        "automaticAccountSwitching" => {
            "A person decides whether work may move between their accounts."
        }
        "excludeApiKeysFromAutoSwitch" => {
            "It decides whether work may bill an API key. A person chooses it."
        }
        "codexAllowExtraCredits" => "It spends paid credits. A person chooses it.",
        "runningSessionSwitchPolicy" => "A person decides what happens to running sessions.",
        "claudeOAuthUsageChecks" => "It uses the person's Claude sign-in. A person allows it.",
        "artifactStorageLimitGiB" => "This machine's artifact storage limit is person-only.",
        "projectServerIdleMinutes"
        | "projectServerMaxPerProject"
        | "projectServerMaxGlobal"
        | "projectServerMemoryCapMiB" => {
            "A person decides how much of this machine project servers may use."
        }
        "keepAwakeWhileAgentsWork" | "keepAwakeDisplay" => "Machine sleep policy is person-only.",
        "hubStandbyReplication" | "hubStandbyMachines" => {
            "A person decides whether bot data leaves its home machine."
        }
        "lanConnections" | "directMode" => "Connections on this network are person-only.",
        "penImpl" => {
            "A person chooses which Pen implementation carries this machine's connections."
        }
        "publicWebhookBaseUrl" => {
            "A person chooses the public address webhook senders are given for this machine."
        }
        "automaticRuntimeUpdates" | "automaticServerUpdates" | "automaticUpdateWindow" => {
            "Automatic update policy is person-only."
        }
        "enableAgentThemeWrites" => "Agent theme write permission is person-only.",
        "cuaStrictInputGuards" => "A person chooses whether input guards restrict agents.",
        "enableComputerScreenCapture" => {
            "A person chooses whether computer use may capture screen pixels."
        }
        "finalConfirm" => {
            "A person chooses whether agents pause for final confirmation before external actions."
        }
        "vaultFenceEnabled" => "A person chooses whether agents run behind the Vault fence.",
        "enableAgentBrowserAccess" => "A person chooses whether agents may use the browser.",
        "blockedBrowserHosts" => "A person chooses which browser hosts agents may not use.",
        "browserCaptureRedaction" => {
            "It decides where browser capture redaction runs; a person chooses in Settings."
        }
        "showAgentCursor" => "Agent cursor overlay visibility is person-only.",
        "cursorNameLabel" => "Agent cursor badge display mode is person-only.",
        "cursorWindowBorder" => "Controlled window border highlight is person-only.",
        "memoryEnabled" => "Host memory layer toggle is person-only.",
        "memorySyncEnabled" => "Multi-device memory sync toggle is person-only.",
        "memoryEpisodicRetention" => "Episodic memory retention policy is person-only.",
        "memoryDreamEnabled" => "Background memory dreaming toggle is person-only.",
        "memoryDreamRequireL1Approval" => "Memory dreaming L1 approval policy is person-only.",
        "memoryDreamModel" => "Memory dreaming model selection is person-only.",
        "memoryDreamAuthorizedProviders" => {
            "Authorizing providers to receive memory for LLM dreaming is person-only."
        }
        "memorySemanticEnabled" => "Local semantic memory embeddings toggle is person-only.",
        "providerOrder" => "The order of providers is chosen by a person in Settings > Providers.",
        "modelFavorites" => "A person stars models in the model picker.",
        "remoteLiveAccess" => {
            "A person chooses how far other devices see and control this machine live."
        }
        _ => "This setting can only be changed by a person.",
    }
}

pub fn redact_unknown_key(key: &str) -> String {
    let redacted = crate::secrets::redact::redact_text(key);
    let seg_redacted = redacted
        .split('_')
        .map(crate::secrets::redact::redact_text)
        .collect::<Vec<_>>()
        .join("_");
    if seg_redacted.len() > 64 {
        "[REDACTED]".to_owned()
    } else {
        seg_redacted
    }
}

/// Validates requested keys for `environment.settings_read` (max 64 keys, all known).
pub fn validate_read_keys(keys: &[String]) -> Result<(), Box<SurfaceError>> {
    if keys.len() > MAX_READ_KEYS {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "invalid_request",
            format!("At most {MAX_READ_KEYS} setting keys may be requested at once."),
            false,
        )));
    }
    let unknown: Vec<String> = keys
        .iter()
        .filter(|key| !is_known_key(key.as_str()))
        .map(|key| redact_unknown_key(key))
        .collect();
    if !unknown.is_empty() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "unknown_setting",
            format!("Unknown setting key(s): {}", unknown.join(", ")),
            false,
        )));
    }
    Ok(())
}

/// The frame value of publicWebhookBaseUrl: null or an empty string clears it, an address must be canonical.
fn parse_public_webhook_base_url(key: &str, value: &Value) -> Result<String, Box<SurfaceError>> {
    let raw = match value {
        Value::Null => "",
        Value::String(raw) => raw.as_str(),
        _ => return Err(invalid_value_error(key)),
    };
    goat2_contracts::public_webhook_base_url::clean(raw)
        .map(Option::unwrap_or_default)
        .map_err(|_| invalid_value_error(key))
}

pub fn invalid_value_error(key: &str) -> Box<SurfaceError> {
    Box::new(SurfaceError::new(
        ErrorCode::InvalidRequest,
        "invalid_setting_value",
        format!("Invalid value for setting '{key}'."),
        false,
    ))
}

pub fn parse_bool_value(key: &str, value: &Value) -> Result<bool, Box<SurfaceError>> {
    value.as_bool().ok_or_else(|| invalid_value_error(key))
}

/// The frame value of automaticUpdateWindow: null waits for idle, else `04:00-05:00` or its object.
fn parse_update_window(
    key: &str,
    value: &Value,
) -> Result<Option<goat2_contracts::AutomaticUpdateWindow>, Box<SurfaceError>> {
    let window = match value {
        Value::Null => return Ok(None),
        Value::String(text) => goat2_contracts::AutomaticUpdateWindow::parse(text),
        other => serde_json::from_value(other.clone()).ok(),
    };
    window.map(Some).ok_or_else(|| invalid_value_error(key))
}

fn parse_standby_machines(key: &str, value: &Value) -> Result<Vec<String>, Box<SurfaceError>> {
    goat2_contracts::settings::hub_standby_machines::deserialize_present(value)
        .ok()
        .flatten()
        .ok_or_else(|| invalid_value_error(key))
}

fn parse_account_defaults(
    key: &str,
    value: &Value,
) -> Result<BTreeMap<String, String>, Box<SurfaceError>> {
    let raw = serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
    goat2_contracts::account_settings::clean_defaults(raw).map_err(|_| invalid_value_error(key))
}

fn parse_account_lists(
    key: &str,
    value: &Value,
) -> Result<BTreeMap<String, Vec<String>>, Box<SurfaceError>> {
    let raw = serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
    goat2_contracts::account_settings::clean_lists(raw).map_err(|_| invalid_value_error(key))
}

fn parse_switch_policy(
    key: &str,
    value: &Value,
) -> Result<goat2_contracts::RunningSessionSwitchPolicy, Box<SurfaceError>> {
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn parse_title_instructions(key: &str, value: &Value) -> Result<String, Box<SurfaceError>> {
    let raw = value.as_str().ok_or_else(|| invalid_value_error(key))?;
    let trimmed = raw.trim_matches(is_ecmascript_whitespace);
    if trimmed.encode_utf16().count() > THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 {
        return Err(invalid_value_error(key));
    }
    Ok(trimmed.to_owned())
}

pub fn parse_string_list(key: &str, value: &Value) -> Result<Vec<String>, Box<SurfaceError>> {
    let items = value.as_array().ok_or_else(|| invalid_value_error(key))?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let text = item.as_str().ok_or_else(|| invalid_value_error(key))?;
        out.push(text.to_owned());
    }
    Ok(out)
}

fn parse_mcp_lazy_servers(key: &str, value: &Value) -> Result<Vec<String>, Box<SurfaceError>> {
    let items = parse_string_list(key, value)?;
    if items.len() > 256 {
        return Err(invalid_value_error(key));
    }
    let mut out = Vec::new();
    for item in items {
        let name = item.trim();
        if name.is_empty() {
            return Err(invalid_value_error(key));
        }
        if !out.iter().any(|existing| existing == name) {
            out.push(name.to_owned());
        }
    }
    Ok(out)
}

/// `providerOrder` (goat-si/goat#4257): distinct provider instance ids, at most
/// [goat2_contracts::MAX_PROVIDER_ORDER]; the same check `update_settings` applies.
pub fn parse_remote_live_access(
    key: &str,
    value: &Value,
) -> Result<goat2_contracts::RemoteLiveAccessPatch, Box<SurfaceError>> {
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn parse_provider_order(key: &str, value: &Value) -> Result<Vec<String>, Box<SurfaceError>> {
    goat2_contracts::provider_order::clean(parse_string_list(key, value)?)
        .map_err(|_| invalid_value_error(key))
}

pub fn parse_dream_authorized_providers(
    key: &str,
    value: &Value,
) -> Result<Vec<String>, Box<SurfaceError>> {
    goat2_contracts::dream_authorized_providers::clean(parse_string_list(key, value)?)
        .map_err(|_| invalid_value_error(key))
}

/// `blockedBrowserHosts` (Track 6A-2): bare host names, normalized; any entry that is not a host refuses the value.
pub fn parse_blocked_browser_hosts(
    key: &str,
    value: &Value,
) -> Result<Vec<String>, Box<SurfaceError>> {
    goat2_contracts::blocked_browser_hosts::clean(parse_string_list(key, value)?)
        .map_err(|_| invalid_value_error(key))
}

pub fn parse_model_selection(
    key: &str,
    value: &Value,
) -> Result<ModelSelection, Box<SurfaceError>> {
    let obj = value.as_object().ok_or_else(|| invalid_value_error(key))?;
    if !obj
        .keys()
        .all(|k| matches!(k.as_str(), "instanceId" | "model" | "options"))
    {
        return Err(invalid_value_error(key));
    }
    let selection: ModelSelection =
        serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
    if !crate::control::provider::validate_instance_id(selection.instance_id.as_str())
        || selection.model.trim().is_empty()
    {
        return Err(invalid_value_error(key));
    }
    Ok(selection)
}

pub fn parse_agent_tool_listing(
    key: &str,
    value: &Value,
) -> Result<AgentToolListing, Box<SurfaceError>> {
    if !value.is_string() {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn parse_storage_cleanup(
    key: &str,
    value: &Value,
) -> Result<StorageCleanupSettingsPatch, Box<SurfaceError>> {
    if !value.is_object() {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn parse_worktree_cleanup(
    key: &str,
    value: &Value,
) -> Result<Option<WorktreeCleanupPatch>, Box<SurfaceError>> {
    if value.is_null() {
        return Ok(None);
    }
    if !value.is_object() {
        return Err(invalid_value_error(key));
    }
    let patch: WorktreeCleanupPatch =
        serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
    Ok(Some(patch))
}

pub fn parse_snooze_presets(
    key: &str,
    value: &Value,
) -> Result<Vec<SnoozePresetInput>, Box<SurfaceError>> {
    let items = value.as_array().ok_or_else(|| invalid_value_error(key))?;
    if items.len() > MAX_SNOOZE_PRESETS {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn parse_goat_bot_alerts(
    key: &str,
    value: &Value,
) -> Result<GoatBotAlertsKnown, Box<SurfaceError>> {
    if !value.is_string() {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn parse_browser_capture_redaction(
    key: &str,
    value: &Value,
) -> Result<goat2_contracts::browser_capture_redaction::BrowserCaptureRedaction, Box<SurfaceError>>
{
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn parse_cursor_name_label(
    key: &str,
    value: &Value,
) -> Result<CursorNameLabel, Box<SurfaceError>> {
    if !value.is_string() {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

/// directMode's value: "off", "tailnet" or "lan".
pub fn parse_direct_mode(
    key: &str,
    value: &Value,
) -> Result<goat2_contracts::DirectMode, Box<SurfaceError>> {
    value
        .as_str()
        .and_then(goat2_contracts::DirectMode::parse)
        .ok_or_else(|| invalid_value_error(key))
}

/// penImpl's value: "go" or "rust".
pub fn parse_pen_impl(
    key: &str,
    value: &Value,
) -> Result<goat2_contracts::PenImplChoice, Box<SurfaceError>> {
    match value.as_str() {
        Some("go") => Ok(goat2_contracts::PenImplChoice::Go),
        Some("rust") => Ok(goat2_contracts::PenImplChoice::Rust),
        _ => Err(invalid_value_error(key)),
    }
}

pub fn parse_memory_episodic_retention(
    key: &str,
    value: &Value,
) -> Result<MemoryEpisodicRetention, Box<SurfaceError>> {
    if !value.is_string() {
        return Err(invalid_value_error(key));
    }
    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))
}

pub fn default_true() -> bool {
    true
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StrictMcpSecretSlot {
    has_value: bool,
    #[serde(default)]
    source: McpSecretSource,
    #[serde(default)]
    reference_provider: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case", deny_unknown_fields)]
pub enum StrictMcpServerEntry {
    Stdio {
        #[serde(default = "default_true")]
        enabled: bool,
        #[serde(default)]
        disabled: bool,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, Value>,
    },
    Http {
        #[serde(default = "default_true")]
        enabled: bool,
        #[serde(default)]
        disabled: bool,
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, Value>,
    },
}

pub fn parse_mcp_secret_entry(value: &Value) -> Result<McpSecretInput, ()> {
    if let Ok(input) = serde_json::from_value::<McpSecretInput>(value.clone()) {
        return Ok(input);
    }
    let slot = serde_json::from_value::<StrictMcpSecretSlot>(value.clone()).map_err(|_| ())?;
    if !slot.has_value {
        return Err(());
    }
    let _ = (slot.source, slot.reference_provider);
    Ok(McpSecretInput::Keep)
}

pub fn parse_mcp_server_entry(value: &Value) -> Result<McpServerInput, ()> {
    if let Ok(input) = serde_json::from_value::<McpServerInput>(value.clone()) {
        return Ok(input);
    }
    let entry = serde_json::from_value::<StrictMcpServerEntry>(value.clone()).map_err(|_| ())?;
    match entry {
        StrictMcpServerEntry::Stdio {
            enabled,
            disabled,
            command,
            args,
            env,
        } => {
            let mut mapped_env = BTreeMap::new();
            for (k, v) in env {
                mapped_env.insert(k, parse_mcp_secret_entry(&v)?);
            }
            Ok(McpServerInput::Stdio {
                enabled: enabled && !disabled,
                command,
                args,
                env: mapped_env,
            })
        }
        StrictMcpServerEntry::Http {
            enabled,
            disabled,
            url,
            headers,
        } => {
            let mut mapped_headers = BTreeMap::new();
            for (k, v) in headers {
                mapped_headers.insert(k, parse_mcp_secret_entry(&v)?);
            }
            Ok(McpServerInput::Http {
                enabled: enabled && !disabled,
                url,
                headers: mapped_headers,
            })
        }
    }
}

pub fn parse_mcp_servers(
    key: &str,
    value: &Value,
) -> Result<BTreeMap<String, McpServerInput>, Box<SurfaceError>> {
    let obj = value.as_object().ok_or_else(|| invalid_value_error(key))?;
    let mut out = BTreeMap::new();
    for (name, server_val) in obj {
        if is_reserved_mcp_server_name(name) || validate_mcp_server_name(name).is_err() {
            return Err(invalid_value_error(key));
        }
        let input = parse_mcp_server_entry(server_val).map_err(|_| invalid_value_error(key))?;
        crate::mcp_servers::validate_server_input(name, &input)
            .map_err(|_| invalid_value_error(key))?;
        out.insert(name.clone(), input);
    }
    Ok(out)
}

fn parse_artifact_storage_limit(key: &str, value: &Value) -> Result<u32, Box<SurfaceError>> {
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| (1..=goat2_contracts::ARTIFACT_MAX_STORAGE_LIMIT_GIB).contains(n))
        .ok_or_else(|| invalid_value_error(key))
}

/// The limits of project servers, in the ranges of [goat2_contracts::HostSettings].
fn parse_project_server_limit(key: &str, value: &Value) -> Result<u32, Box<SurfaceError>> {
    let range = match key {
        "projectServerIdleMinutes" => 1..=1440,
        "projectServerMaxPerProject" => 1..=6,
        "projectServerMaxGlobal" => 1..=16,
        _ => 256..=6144,
    };
    (value.as_u64().and_then(|n| u32::try_from(n).ok()))
        .filter(|n| range.contains(n))
        .ok_or_else(|| invalid_value_error(key))
}

fn parse_automatic_git_fetch_interval(key: &str, value: &Value) -> Result<u32, Box<SurfaceError>> {
    let Some(n) = value.as_u64() else {
        return Err(invalid_value_error(key));
    };
    let Ok(ms) = u32::try_from(n) else {
        return Err(invalid_value_error(key));
    };
    if ms > MAX_AUTOMATIC_GIT_FETCH_INTERVAL_MS {
        return Err(invalid_value_error(key));
    }
    Ok(ms)
}

pub fn validate_value_for_key(key: &str, value: &Value) -> Result<(), Box<SurfaceError>> {
    match key {
        "computerUseEnabled"
        | "promptSuggestions"
        | "newWorktreesStartFromOrigin"
        | "snoozeLimitedThreads"
        | "autoResumeLimitedThreads"
        | "sidebarAutoSettleOnMerge"
        | "sidebarAutoSettleKeepPullRequests" => {
            parse_bool_value(key, value)?;
        }
        "sourceControlWritingStyle" => {
            serde_json::from_value::<goat2_contracts::SourceControlWritingStyle>(value.clone())
                .map_err(|_| invalid_value_error(key))?;
        }
        "sourceControlCustomInstructions" => {
            value.as_str().ok_or_else(|| invalid_value_error(key))?;
        }
        "followChangeRequestTemplates" => {
            parse_bool_value(key, value)?;
        }
        "threadTitleInstructions" => {
            parse_title_instructions(key, value)?;
        }
        "mcpLazyStartServers" | "mcpEagerServers" => {
            parse_mcp_lazy_servers(key, value)?;
        }
        "disabledGlobalSkills" | "disabledBuiltInSkills" => {
            parse_string_list(key, value)?;
        }
        "textGenerationModelSelection" => {
            parse_model_selection(key, value)?;
        }
        "agentToolListing" => {
            parse_agent_tool_listing(key, value)?;
        }
        "storageCleanup" => {
            parse_storage_cleanup(key, value)?;
        }
        "worktreeCleanup" => {
            parse_worktree_cleanup(key, value)?;
        }
        "snoozePresets" => {
            parse_snooze_presets(key, value)?;
        }
        "automaticGitFetchInterval" => {
            parse_automatic_git_fetch_interval(key, value)?;
        }
        _ => {
            return Err(Box::new(SurfaceError::new(
                ErrorCode::InvalidRequest,
                "setting_not_allowed",
                format!(
                    "Unknown setting '{}' cannot be updated.",
                    redact_unknown_key(key)
                ),
                false,
            )));
        }
    }
    Ok(())
}

/// Validates a settings update patch without ever echoing raw values.
pub fn validate_patch(patch: &Map<String, Value>) -> Result<(), Box<SurfaceError>> {
    if patch.is_empty() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "empty_patch",
            "Settings patch must contain at least one key.",
            false,
        )));
    }

    // Check ALL keys before validating any values so person-only or unknown keys always fail first.
    let person_only: Vec<&str> = patch
        .keys()
        .map(String::as_str)
        .filter(|key| is_person_only(key))
        .collect();
    if !person_only.is_empty() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "setting_not_allowed",
            format!(
                "Person-only setting(s) cannot be changed by an agent: {}",
                person_only.join(", ")
            ),
            false,
        )));
    }

    let unknown: Vec<String> = patch
        .keys()
        .filter(|key| !is_agent_writable(key.as_str()))
        .map(|key| redact_unknown_key(key))
        .collect();
    if !unknown.is_empty() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "setting_not_allowed",
            format!("Unknown setting key(s): {}", unknown.join(", ")),
            false,
        )));
    }

    for (key, value) in patch {
        validate_value_for_key(key, value)?;
        agent_value_refusal(key, value)?;
    }
    Ok(())
}

/// Values an agent may never write even for an agent-writable key (#4146): agents may turn
/// computer use off but only a person turns it on (Settings, or `goat2 computer-use on` at that
/// machine). Checked on every agent path (local and host-targeted `environment.settings_update`).
pub fn agent_value_refusal(key: &str, value: &Value) -> Result<(), Box<SurfaceError>> {
    if key == "computerUseEnabled" && value == &Value::Bool(true) {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "setting_person_only_enable",
            "Only a person can turn computer use on; agents may only turn it off.",
            false,
        )));
    }
    Ok(())
}

/// Validates `patch` and builds a `ClientFrame::UpdateSettings` containing only the
/// agent-writable fields.
pub fn build_update_frame(
    req_id: String,
    client_request_id: String,
    patch: &Map<String, Value>,
) -> Result<ClientFrame, Box<SurfaceError>> {
    validate_patch(patch)?;

    let mut computer_use_enabled = None;
    let mut prompt_suggestions = None;
    let mut new_worktrees_start_from_origin = None;
    let mut text_generation_model_selection = None;
    let mut source_control_writing_style = None;
    let mut source_control_custom_instructions = None;
    let mut follow_change_request_templates = None;
    let mut thread_title_instructions = None;
    let mut disabled_global_skills = None;
    let mut disabled_built_in_skills = None;
    let mut agent_tool_listing = None;
    let mut mcp_lazy_start_servers = None;
    let mut mcp_eager_servers = None;
    let mut storage_cleanup = None;
    let mut worktree_cleanup = None;
    let mut snooze_presets = None;
    let mut snooze_limited_threads = None;
    let mut auto_resume_limited_threads = None;
    let mut automatic_git_fetch_interval = None;
    let mut sidebar_auto_settle_on_merge = None;
    let mut sidebar_auto_settle_keep_pull_requests = None;

    for (key, value) in patch {
        match key.as_str() {
            "computerUseEnabled" => {
                computer_use_enabled = Some(parse_bool_value(key, value)?);
            }
            "newWorktreesStartFromOrigin" => {
                new_worktrees_start_from_origin = Some(parse_bool_value(key, value)?);
            }
            "textGenerationModelSelection" => {
                text_generation_model_selection = Some(parse_model_selection(key, value)?);
            }
            "sourceControlWritingStyle" => {
                source_control_writing_style = Some(
                    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?,
                );
            }
            "sourceControlCustomInstructions" => {
                source_control_custom_instructions = Some(
                    value
                        .as_str()
                        .ok_or_else(|| invalid_value_error(key))?
                        .trim_matches(is_ecmascript_whitespace)
                        .to_owned(),
                );
            }
            "followChangeRequestTemplates" => {
                follow_change_request_templates = Some(parse_bool_value(key, value)?);
            }
            "threadTitleInstructions" => {
                thread_title_instructions = Some(parse_title_instructions(key, value)?);
            }
            "disabledGlobalSkills" => {
                disabled_global_skills = Some(parse_string_list(key, value)?);
            }
            "disabledBuiltInSkills" => {
                disabled_built_in_skills = Some(parse_string_list(key, value)?);
            }
            "mcpLazyStartServers" => {
                mcp_lazy_start_servers = Some(parse_mcp_lazy_servers(key, value)?);
            }
            "mcpEagerServers" => {
                mcp_eager_servers = Some(parse_mcp_lazy_servers(key, value)?);
            }
            "agentToolListing" => {
                agent_tool_listing = Some(parse_agent_tool_listing(key, value)?);
            }
            "storageCleanup" => {
                storage_cleanup = Some(parse_storage_cleanup(key, value)?);
            }
            "worktreeCleanup" => {
                worktree_cleanup = Some(parse_worktree_cleanup(key, value)?);
            }
            "snoozePresets" => {
                snooze_presets = Some(parse_snooze_presets(key, value)?);
            }
            "snoozeLimitedThreads" => {
                snooze_limited_threads = Some(parse_bool_value(key, value)?);
            }
            "autoResumeLimitedThreads" => {
                auto_resume_limited_threads = Some(parse_bool_value(key, value)?);
            }
            "automaticGitFetchInterval" => {
                automatic_git_fetch_interval =
                    Some(parse_automatic_git_fetch_interval(key, value)?);
            }
            "sidebarAutoSettleOnMerge" => {
                sidebar_auto_settle_on_merge = Some(parse_bool_value(key, value)?);
            }
            "sidebarAutoSettleKeepPullRequests" => {
                sidebar_auto_settle_keep_pull_requests = Some(parse_bool_value(key, value)?);
            }
            "promptSuggestions" => {
                prompt_suggestions = Some(parse_bool_value(key, value)?);
            }
            _ => unreachable!("validate_patch enforces agent-writable allowlist"),
        }
    }

    Ok(ClientFrame::UpdateSettings {
        req_id,
        client_request_id,
        goat_bot_alerts: None,
        storage_cleanup,
        worktree_cleanup,
        snooze_presets,
        snooze_limited_threads,
        auto_resume_limited_threads,
        sidebar_auto_settle_on_merge,
        sidebar_auto_settle_keep_pull_requests,
        keep_awake_while_agents_work: None,
        keep_awake_display: None,
        artifact_storage_limit_gib: None,
        project_server_idle_minutes: None,
        project_server_max_per_project: None,
        project_server_max_global: None,
        project_server_memory_cap_mib: None,
        hub_standby_replication: None,
        hub_standby_machines: None,
        lan_connections: None,
        public_webhook_base_url: None,
        direct_mode: None,
        pen_impl: None,
        automatic_runtime_updates: None,
        automatic_server_updates: None,
        automatic_update_window: None,
        computer_use_enabled,
        cua_strict_input_guards: None,
        enable_computer_screen_capture: None,
        final_confirm: None,
        vault_fence_enabled: None,
        default_execution_machine: None,
        prompt_suggestions,
        enable_agent_browser_access: None,
        blocked_browser_hosts: None,
        browser_capture_redaction: None,
        show_agent_cursor: None,
        cursor_name_label: None,
        cursor_window_border: None,
        new_worktrees_start_from_origin,
        text_generation_model_selection,
        source_control_writing_style,
        github_account_choices: None,
        github_account_choice_patch: None,
        pull_request_watch_policy: None,
        source_control_custom_instructions,
        follow_change_request_templates,
        thread_title_instructions,
        disabled_global_skills,
        agent_tool_listing,
        enable_agent_theme_writes: None,
        mcp_lazy_start_servers,
        mcp_eager_servers,
        disabled_built_in_skills,
        memory_enabled: None,
        memory_sync_enabled: None,
        memory_episodic_retention: None,
        memory_dream_enabled: None,
        memory_dream_require_l1_approval: None,
        memory_dream_model: None,
        memory_dream_authorized_providers: None,
        memory_semantic_enabled: None,
        automatic_git_fetch_interval,
        provider_order: None,
        set_model_favorites: None,
        remote_live_access: None,
        notifications: None,
        proactive_bot: None,
        allowed_model_providers: None,
        driver_default_accounts: None,
        provider_account_order: None,
        paused_accounts: None,
        automatic_account_switching: None,
        exclude_api_keys_from_auto_switch: None,
        codex_allow_extra_credits: None,
        running_session_switch_policy: None,
        claude_oauth_usage_checks: None,
        machine: None,
    })
}

/// Builds a `ClientFrame::UpdateSettings` frame that updates only `textGenerationModelSelection`.
pub fn text_generation_update_frame(
    client_request_id: String,
    selection: ModelSelection,
) -> ClientFrame {
    ClientFrame::UpdateSettings {
        req_id: "mcp".to_owned(),
        client_request_id,
        goat_bot_alerts: None,
        storage_cleanup: None,
        worktree_cleanup: None,
        snooze_presets: None,
        snooze_limited_threads: None,
        auto_resume_limited_threads: None,
        sidebar_auto_settle_on_merge: None,
        sidebar_auto_settle_keep_pull_requests: None,
        keep_awake_while_agents_work: None,
        keep_awake_display: None,
        artifact_storage_limit_gib: None,
        project_server_idle_minutes: None,
        project_server_max_per_project: None,
        project_server_max_global: None,
        project_server_memory_cap_mib: None,
        hub_standby_replication: None,
        hub_standby_machines: None,
        lan_connections: None,
        public_webhook_base_url: None,
        direct_mode: None,
        pen_impl: None,
        automatic_runtime_updates: None,
        automatic_server_updates: None,
        automatic_update_window: None,
        computer_use_enabled: None,
        cua_strict_input_guards: None,
        enable_computer_screen_capture: None,
        final_confirm: None,
        vault_fence_enabled: None,
        default_execution_machine: None,
        prompt_suggestions: None,
        enable_agent_browser_access: None,
        blocked_browser_hosts: None,
        browser_capture_redaction: None,
        show_agent_cursor: None,
        cursor_name_label: None,
        cursor_window_border: None,
        new_worktrees_start_from_origin: None,
        text_generation_model_selection: Some(selection),
        source_control_writing_style: None,
        github_account_choices: None,
        github_account_choice_patch: None,
        pull_request_watch_policy: None,
        source_control_custom_instructions: None,
        follow_change_request_templates: None,
        thread_title_instructions: None,
        disabled_global_skills: None,
        agent_tool_listing: None,
        enable_agent_theme_writes: None,
        mcp_lazy_start_servers: None,
        mcp_eager_servers: None,
        disabled_built_in_skills: None,
        memory_enabled: None,
        memory_sync_enabled: None,
        memory_episodic_retention: None,
        memory_dream_enabled: None,
        memory_dream_require_l1_approval: None,
        memory_dream_model: None,
        memory_dream_authorized_providers: None,
        memory_semantic_enabled: None,
        automatic_git_fetch_interval: None,
        provider_order: None,
        set_model_favorites: None,
        remote_live_access: None,
        notifications: None,
        proactive_bot: None,
        allowed_model_providers: None,
        driver_default_accounts: None,
        provider_account_order: None,
        paused_accounts: None,
        automatic_account_switching: None,
        exclude_api_keys_from_auto_switch: None,
        codex_allow_extra_credits: None,
        running_session_switch_policy: None,
        claude_oauth_usage_checks: None,
        machine: None,
    }
}

/// Parses a CLI string value for an agent-writable setting `key` into a validated
/// `serde_json::Value`, strictly enforcing the agent allowlist.
#[cfg(any(test, feature = "test-support"))]
pub fn parse_cli_value(key: &str, raw: &str) -> Result<Value, Box<SurfaceError>> {
    if is_person_only(key) {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "setting_not_allowed",
            format!("Person-only setting '{key}' cannot be changed from the agent surface."),
            false,
        )));
    }
    if !is_agent_writable(key) {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "setting_not_allowed",
            format!(
                "Unknown setting '{}' cannot be updated.",
                redact_unknown_key(key)
            ),
            false,
        )));
    }

    let parsed = match key {
        "computerUseEnabled"
        | "promptSuggestions"
        | "newWorktreesStartFromOrigin"
        | "snoozeLimitedThreads"
        | "autoResumeLimitedThreads"
        | "sidebarAutoSettleOnMerge"
        | "sidebarAutoSettleKeepPullRequests"
        | "followChangeRequestTemplates" => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "on" | "1" => Value::Bool(true),
            "false" | "off" | "0" => Value::Bool(false),
            _ => return Err(invalid_value_error(key)),
        },
        "threadTitleInstructions"
        | "agentToolListing"
        | "sourceControlWritingStyle"
        | "sourceControlCustomInstructions" => Value::String(raw.to_owned()),
        "textGenerationModelSelection"
        | "mcpLazyStartServers"
        | "mcpEagerServers"
        | "disabledGlobalSkills"
        | "disabledBuiltInSkills"
        | "storageCleanup"
        | "worktreeCleanup"
        | "snoozePresets" => {
            serde_json::from_str::<Value>(raw).map_err(|_| invalid_value_error(key))?
        }
        "automaticGitFetchInterval" => {
            let ms = raw
                .trim()
                .parse::<u32>()
                .map_err(|_| invalid_value_error(key))?;
            Value::from(ms)
        }
        _ => unreachable!("is_agent_writable checked above"),
    };

    validate_value_for_key(key, &parsed)?;
    agent_value_refusal(key, &parsed)?;
    Ok(parsed)
}

pub fn validate_human_value_for_key(key: &str, value: &Value) -> Result<(), Box<SurfaceError>> {
    match key {
        "defaultExecutionMachine" => value
            .as_str()
            .filter(|id| goat2_contracts::execution_machine::is_default_execution_machine(id))
            .map(|_| ())
            .ok_or_else(|| invalid_value_error(key)),
        "pullRequestWatchPolicy" => {
            serde_json::from_value::<goat2_contracts::PullRequestWatchPolicy>(value.clone())
                .map_err(|_| invalid_value_error(key))?;
            Ok(())
        }
        "githubAccountChoices" => {
            serde_json::from_value::<BTreeMap<String, String>>(value.clone())
                .map_err(|_| invalid_value_error(key))?;
            Ok(())
        }
        "computerUseEnabled"
        | "promptSuggestions"
        | "newWorktreesStartFromOrigin"
        | "snoozeLimitedThreads"
        | "autoResumeLimitedThreads"
        | "sidebarAutoSettleOnMerge"
        | "sidebarAutoSettleKeepPullRequests"
        | "threadTitleInstructions"
        | "sourceControlWritingStyle"
        | "sourceControlCustomInstructions"
        | "followChangeRequestTemplates"
        | "mcpLazyStartServers"
        | "mcpEagerServers"
        | "disabledGlobalSkills"
        | "disabledBuiltInSkills"
        | "textGenerationModelSelection"
        | "agentToolListing"
        | "storageCleanup"
        | "worktreeCleanup"
        | "snoozePresets"
        | "automaticGitFetchInterval" => validate_value_for_key(key, value),
        "goatBotAlerts" => {
            parse_goat_bot_alerts(key, value)?;
            Ok(())
        }
        "artifactStorageLimitGiB" => parse_artifact_storage_limit(key, value).map(|_| ()),
        "projectServerIdleMinutes"
        | "projectServerMaxPerProject"
        | "projectServerMaxGlobal"
        | "projectServerMemoryCapMiB" => parse_project_server_limit(key, value).map(|_| ()),
        "keepAwakeWhileAgentsWork"
        | "keepAwakeDisplay"
        | "hubStandbyReplication"
        | "automaticAccountSwitching"
        | "excludeApiKeysFromAutoSwitch"
        | "codexAllowExtraCredits"
        | "claudeOAuthUsageChecks"
        | "lanConnections"
        | "automaticRuntimeUpdates"
        | "automaticServerUpdates"
        | "enableAgentThemeWrites"
        | "cuaStrictInputGuards"
        | "enableComputerScreenCapture"
        | "finalConfirm"
        | "vaultFenceEnabled"
        | "enableAgentBrowserAccess"
        | "showAgentCursor"
        | "cursorWindowBorder"
        | "memoryEnabled"
        | "memorySyncEnabled"
        | "memoryDreamEnabled"
        | "memoryDreamRequireL1Approval"
        | "memorySemanticEnabled"
        | "tailscaleProxyRouting"
        | "cliProxyEnabled" => {
            parse_bool_value(key, value)?;
            Ok(())
        }
        "automaticUpdateWindow" => {
            parse_update_window(key, value)?;
            Ok(())
        }
        "publicWebhookBaseUrl" => {
            parse_public_webhook_base_url(key, value)?;
            Ok(())
        }
        "cliProxyEndpoint" => match value {
            Value::Null => Ok(()),
            Value::String(s) if s.trim().len() <= 256 && !s.chars().any(char::is_control) => Ok(()),
            _ => Err(invalid_value_error(key)),
        },
        "providerOrder" => {
            parse_provider_order(key, value)?;
            Ok(())
        }
        "modelFavorites" => {
            serde_json::from_value::<Vec<goat2_contracts::ModelFavorite>>(value.clone())
                .map_err(|_| invalid_value_error(key))?;
            Ok(())
        }
        "memoryDreamAuthorizedProviders" => {
            parse_dream_authorized_providers(key, value)?;
            Ok(())
        }
        "memoryDreamModel" => {
            let parsed: goat2_contracts::MemoryDreamModelConfig =
                serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
            if parsed.mode == goat2_contracts::MemoryDreamModelMode::Pinned
                && parsed.selection.as_ref().is_none_or(|s| {
                    s.instance_id.as_str().trim().is_empty() || s.model.trim().is_empty()
                })
            {
                return Err(invalid_value_error(key));
            }
            Ok(())
        }
        "blockedBrowserHosts" => {
            parse_blocked_browser_hosts(key, value)?;
            Ok(())
        }
        "browserCaptureRedaction" => {
            parse_browser_capture_redaction(key, value)?;
            Ok(())
        }
        "remoteLiveAccess" => {
            parse_remote_live_access(key, value)?;
            Ok(())
        }
        "notifications" => {
            let _: goat2_contracts::HostNotificationSettings =
                serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
            Ok(())
        }
        "proactiveBot" => {
            let parsed: goat2_contracts::ProactiveBotSettings =
                serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
            parsed.validate().map_err(|_| invalid_value_error(key))?;
            Ok(())
        }
        "hubStandbyMachines" => parse_standby_machines(key, value).map(drop),
        "driverDefaultAccounts" => parse_account_defaults(key, value).map(drop),
        "providerAccountOrder" | "pausedAccounts" => parse_account_lists(key, value).map(drop),
        "runningSessionSwitchPolicy" => parse_switch_policy(key, value).map(drop),
        "allowedModelProviders" => {
            let raw: Vec<String> =
                serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
            goat2_contracts::allowed_model_providers::clean(raw)
                .map_err(|_| invalid_value_error(key))?;
            Ok(())
        }
        "cursorNameLabel" => {
            parse_cursor_name_label(key, value)?;
            Ok(())
        }
        "directMode" => {
            parse_direct_mode(key, value)?;
            Ok(())
        }
        "penImpl" => {
            parse_pen_impl(key, value)?;
            Ok(())
        }
        "memoryEpisodicRetention" => {
            parse_memory_episodic_retention(key, value)?;
            Ok(())
        }
        "mcpServers" => {
            parse_mcp_servers(key, value)?;
            Ok(())
        }
        _ => Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "unknown_setting",
            format!("Unknown setting key: {}", redact_unknown_key(key)),
            false,
        ))),
    }
}

/// Validates a human-privileged settings update patch across all 21 `HostSettings` fields
/// without ever echoing raw values.
pub fn validate_human_patch(patch: &Map<String, Value>) -> Result<(), Box<SurfaceError>> {
    if patch.is_empty() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "empty_patch",
            "Settings patch must contain at least one key.",
            false,
        )));
    }

    let unknown: Vec<String> = patch
        .keys()
        .filter(|key| !is_known_key(key.as_str()))
        .map(|key| redact_unknown_key(key))
        .collect();
    if !unknown.is_empty() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "unknown_setting",
            format!("Unknown setting key(s): {}", unknown.join(", ")),
            false,
        )));
    }

    for (key, value) in patch {
        validate_human_value_for_key(key, value)?;
    }
    Ok(())
}

/// Validates `patch` across all `UpdateSettings` fields for human callers and builds a
/// `ClientFrame::UpdateSettings`. Refuses `mcpServers`, which requires dedicated MCP frames.
pub fn build_human_update_frame(
    req_id: String,
    client_request_id: String,
    patch: &Map<String, Value>,
) -> Result<ClientFrame, Box<SurfaceError>> {
    validate_human_patch(patch)?;
    if patch.contains_key("mcpServers") {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "mcp_servers_requires_dedicated_frames",
            "mcpServers requires dedicated MCP server upsert/remove frames (use build_human_update_frames or `goat2 mcp`).",
            false,
        )));
    }
    if patch.contains_key("tailscaleProxyRouting")
        || patch.contains_key("cliProxyEnabled")
        || patch.contains_key("cliProxyEndpoint")
    {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "routing_settings_requires_dedicated_endpoint",
            "Proxy routing settings must be updated through the local UI routing endpoint (/api/fleet/routing-settings).",
            false,
        )));
    }
    // goat-si/goat#6330: stars change one at a time (update_settings.setModelFavorites), never as a whole list.
    if patch.contains_key("modelFavorites") {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "model_favorites_requires_star",
            "Model favorites are starred and unstarred in the model picker.",
            false,
        )));
    }

    let mut goat_bot_alerts = None;
    let mut storage_cleanup = None;
    let mut worktree_cleanup = None;
    let mut snooze_presets = None;
    let mut snooze_limited_threads = None;
    let mut auto_resume_limited_threads = None;
    let mut sidebar_auto_settle_on_merge = None;
    let mut sidebar_auto_settle_keep_pull_requests = None;
    let mut keep_awake_while_agents_work = None;
    let mut keep_awake_display = None;
    let mut artifact_storage_limit_gib = None;
    let mut project_server_idle_minutes = None;
    let mut project_server_max_per_project = None;
    let mut project_server_max_global = None;
    let mut project_server_memory_cap_mib = None;
    let mut hub_standby_replication = None;
    let mut hub_standby_machines = None;
    let mut driver_default_accounts = None;
    let mut provider_account_order = None;
    let mut paused_accounts = None;
    let mut automatic_account_switching = None;
    let mut exclude_api_keys_from_auto_switch = None;
    let mut codex_allow_extra_credits = None;
    let mut running_session_switch_policy = None;
    let mut claude_oauth_usage_checks = None;
    let mut lan_connections = None;
    let mut public_webhook_base_url = None;
    let mut automatic_runtime_updates = None;
    let mut automatic_server_updates = None;
    let mut automatic_update_window = None;
    let mut computer_use_enabled = None;
    let mut cua_strict_input_guards = None;
    let mut enable_computer_screen_capture = None;
    let mut final_confirm = None;
    let mut vault_fence_enabled = None;
    let mut default_execution_machine = None;
    let mut prompt_suggestions = None;
    let mut enable_agent_browser_access = None;
    let mut show_agent_cursor = None;
    let mut cursor_name_label = None;
    let mut direct_mode = None;
    let mut pen_impl = None;
    let mut cursor_window_border = None;
    let mut memory_enabled = None;
    let mut memory_sync_enabled = None;
    let mut memory_episodic_retention = None;
    let mut memory_dream_enabled = None;
    let mut memory_dream_require_l1_approval = None;
    let mut memory_dream_model = None;
    let mut memory_dream_authorized_providers = None;
    let mut memory_semantic_enabled = None;
    let mut automatic_git_fetch_interval = None;
    let mut new_worktrees_start_from_origin = None;
    let mut text_generation_model_selection = None;
    let mut source_control_writing_style = None;
    let mut github_account_choices = None;
    let mut pull_request_watch_policy = None;
    let mut source_control_custom_instructions = None;
    let mut follow_change_request_templates = None;
    let mut thread_title_instructions = None;
    let mut disabled_global_skills = None;
    let mut agent_tool_listing = None;
    let mut mcp_lazy_start_servers = None;
    let mut mcp_eager_servers = None;
    let mut enable_agent_theme_writes = None;
    let mut disabled_built_in_skills = None;
    let mut provider_order = None;
    let mut blocked_browser_hosts = None;
    let mut browser_capture_redaction = None;
    let mut remote_live_access = None;
    let mut notifications = None;
    let mut proactive_bot = None;
    let mut allowed_model_providers = None;

    for (key, value) in patch {
        match key.as_str() {
            "goatBotAlerts" => {
                goat_bot_alerts = Some(parse_goat_bot_alerts(key, value)?);
            }
            "storageCleanup" => {
                storage_cleanup = Some(parse_storage_cleanup(key, value)?);
            }
            "worktreeCleanup" => {
                worktree_cleanup = Some(parse_worktree_cleanup(key, value)?);
            }
            "snoozePresets" => {
                snooze_presets = Some(parse_snooze_presets(key, value)?);
            }
            "snoozeLimitedThreads" => {
                snooze_limited_threads = Some(parse_bool_value(key, value)?);
            }
            "autoResumeLimitedThreads" => {
                auto_resume_limited_threads = Some(parse_bool_value(key, value)?);
            }
            "sidebarAutoSettleOnMerge" => {
                sidebar_auto_settle_on_merge = Some(parse_bool_value(key, value)?);
            }
            "sidebarAutoSettleKeepPullRequests" => {
                sidebar_auto_settle_keep_pull_requests = Some(parse_bool_value(key, value)?);
            }
            "keepAwakeWhileAgentsWork" => {
                keep_awake_while_agents_work = Some(parse_bool_value(key, value)?);
            }
            "keepAwakeDisplay" => {
                keep_awake_display = Some(parse_bool_value(key, value)?);
            }
            "artifactStorageLimitGiB" => {
                artifact_storage_limit_gib = Some(parse_artifact_storage_limit(key, value)?);
            }
            "projectServerIdleMinutes" => {
                project_server_idle_minutes = Some(parse_project_server_limit(key, value)?);
            }
            "projectServerMaxPerProject" => {
                project_server_max_per_project = Some(parse_project_server_limit(key, value)?);
            }
            "projectServerMaxGlobal" => {
                project_server_max_global = Some(parse_project_server_limit(key, value)?);
            }
            "projectServerMemoryCapMiB" => {
                project_server_memory_cap_mib = Some(parse_project_server_limit(key, value)?);
            }
            "hubStandbyReplication" => {
                hub_standby_replication = Some(parse_bool_value(key, value)?);
            }
            "hubStandbyMachines" => {
                hub_standby_machines = Some(parse_standby_machines(key, value)?);
            }
            "driverDefaultAccounts" => {
                driver_default_accounts = Some(Box::new(parse_account_defaults(key, value)?));
            }
            "providerAccountOrder" => {
                provider_account_order = Some(Box::new(parse_account_lists(key, value)?));
            }
            "pausedAccounts" => {
                paused_accounts = Some(Box::new(parse_account_lists(key, value)?));
            }
            "runningSessionSwitchPolicy" => {
                running_session_switch_policy = Some(parse_switch_policy(key, value)?);
            }
            "automaticAccountSwitching" => {
                automatic_account_switching = Some(parse_bool_value(key, value)?);
            }
            "excludeApiKeysFromAutoSwitch" => {
                exclude_api_keys_from_auto_switch = Some(parse_bool_value(key, value)?);
            }
            "codexAllowExtraCredits" => {
                codex_allow_extra_credits = Some(parse_bool_value(key, value)?);
            }
            "claudeOAuthUsageChecks" => {
                claude_oauth_usage_checks = Some(parse_bool_value(key, value)?);
            }
            "publicWebhookBaseUrl" => {
                public_webhook_base_url = Some(parse_public_webhook_base_url(key, value)?);
            }
            "lanConnections" => {
                lan_connections = Some(parse_bool_value(key, value)?);
            }
            "automaticRuntimeUpdates" => {
                automatic_runtime_updates = Some(parse_bool_value(key, value)?);
            }
            "automaticServerUpdates" => {
                automatic_server_updates = Some(parse_bool_value(key, value)?);
            }
            "automaticUpdateWindow" => {
                automatic_update_window = Some(parse_update_window(key, value)?);
            }
            "computerUseEnabled" => {
                computer_use_enabled = Some(parse_bool_value(key, value)?);
            }
            "cuaStrictInputGuards" => {
                cua_strict_input_guards = Some(parse_bool_value(key, value)?);
            }
            "enableComputerScreenCapture" => {
                enable_computer_screen_capture = Some(parse_bool_value(key, value)?);
            }
            "finalConfirm" => {
                final_confirm = Some(parse_bool_value(key, value)?);
            }
            "vaultFenceEnabled" => {
                vault_fence_enabled = Some(parse_bool_value(key, value)?);
            }
            "defaultExecutionMachine" => {
                default_execution_machine = Some(
                    value
                        .as_str()
                        .ok_or_else(|| invalid_value_error(key))?
                        .to_owned(),
                );
            }
            "promptSuggestions" => {
                prompt_suggestions = Some(parse_bool_value(key, value)?);
            }
            "enableAgentBrowserAccess" => {
                enable_agent_browser_access = Some(parse_bool_value(key, value)?);
            }
            "showAgentCursor" => {
                show_agent_cursor = Some(parse_bool_value(key, value)?);
            }
            "cursorNameLabel" => {
                cursor_name_label = Some(parse_cursor_name_label(key, value)?);
            }
            "directMode" => {
                direct_mode = Some(parse_direct_mode(key, value)?);
            }
            "penImpl" => {
                pen_impl = Some(parse_pen_impl(key, value)?);
            }
            "cursorWindowBorder" => {
                cursor_window_border = Some(parse_bool_value(key, value)?);
            }
            "memoryEnabled" => {
                memory_enabled = Some(parse_bool_value(key, value)?);
            }
            "memorySyncEnabled" => {
                memory_sync_enabled = Some(parse_bool_value(key, value)?);
            }
            "memoryEpisodicRetention" => {
                memory_episodic_retention = Some(parse_memory_episodic_retention(key, value)?);
            }
            "memoryDreamEnabled" => {
                memory_dream_enabled = Some(parse_bool_value(key, value)?);
            }
            "memoryDreamRequireL1Approval" => {
                memory_dream_require_l1_approval = Some(parse_bool_value(key, value)?);
            }
            "memoryDreamModel" => {
                let parsed: goat2_contracts::MemoryDreamModelConfig =
                    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
                if parsed.mode == goat2_contracts::MemoryDreamModelMode::Pinned
                    && parsed.selection.as_ref().is_none_or(|s| {
                        s.instance_id.as_str().trim().is_empty() || s.model.trim().is_empty()
                    })
                {
                    return Err(invalid_value_error(key));
                }
                memory_dream_model = Some(Box::new(parsed));
            }
            "memoryDreamAuthorizedProviders" => {
                memory_dream_authorized_providers =
                    Some(Box::new(parse_dream_authorized_providers(key, value)?));
            }
            "memorySemanticEnabled" => {
                memory_semantic_enabled = Some(parse_bool_value(key, value)?);
            }
            "automaticGitFetchInterval" => {
                automatic_git_fetch_interval =
                    Some(parse_automatic_git_fetch_interval(key, value)?);
            }
            "newWorktreesStartFromOrigin" => {
                new_worktrees_start_from_origin = Some(parse_bool_value(key, value)?);
            }
            "textGenerationModelSelection" => {
                text_generation_model_selection = Some(parse_model_selection(key, value)?);
            }
            "sourceControlWritingStyle" => {
                source_control_writing_style = Some(
                    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?,
                );
            }
            "pullRequestWatchPolicy" => {
                pull_request_watch_policy = Some(
                    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?,
                );
            }
            "githubAccountChoices" => {
                github_account_choices = Some(
                    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?,
                );
            }
            "sourceControlCustomInstructions" => {
                source_control_custom_instructions = Some(
                    value
                        .as_str()
                        .ok_or_else(|| invalid_value_error(key))?
                        .trim_matches(is_ecmascript_whitespace)
                        .to_owned(),
                );
            }
            "followChangeRequestTemplates" => {
                follow_change_request_templates = Some(parse_bool_value(key, value)?);
            }
            "threadTitleInstructions" => {
                thread_title_instructions = Some(parse_title_instructions(key, value)?);
            }
            "disabledGlobalSkills" => {
                disabled_global_skills = Some(parse_string_list(key, value)?);
            }
            "mcpLazyStartServers" => {
                mcp_lazy_start_servers = Some(parse_mcp_lazy_servers(key, value)?);
            }
            "mcpEagerServers" => {
                mcp_eager_servers = Some(parse_mcp_lazy_servers(key, value)?);
            }
            "agentToolListing" => {
                agent_tool_listing = Some(parse_agent_tool_listing(key, value)?);
            }
            "enableAgentThemeWrites" => {
                enable_agent_theme_writes = Some(parse_bool_value(key, value)?);
            }
            "disabledBuiltInSkills" => {
                disabled_built_in_skills = Some(parse_string_list(key, value)?);
            }
            "remoteLiveAccess" => {
                remote_live_access = Some(parse_remote_live_access(key, value)?);
            }
            "notifications" => {
                let parsed: goat2_contracts::HostNotificationSettings =
                    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
                notifications = Some(parsed.normalized());
            }
            "proactiveBot" => {
                let parsed: goat2_contracts::ProactiveBotSettings =
                    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
                parsed.validate().map_err(|_| invalid_value_error(key))?;
                proactive_bot = Some(Box::new(parsed.normalized()));
            }
            "allowedModelProviders" => {
                let raw: Vec<String> =
                    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
                let cleaned = goat2_contracts::allowed_model_providers::clean(raw)
                    .map_err(|_| invalid_value_error(key))?;
                allowed_model_providers = Some(Box::new(cleaned));
            }
            "providerOrder" => {
                provider_order = Some(parse_provider_order(key, value)?);
            }
            "blockedBrowserHosts" => {
                blocked_browser_hosts = Some(parse_blocked_browser_hosts(key, value)?);
            }
            "browserCaptureRedaction" => {
                browser_capture_redaction = Some(parse_browser_capture_redaction(key, value)?);
            }
            _ => unreachable!(
                "validate_human_patch enforces known settings and mcpServers rejected above"
            ),
        }
    }

    Ok(ClientFrame::UpdateSettings {
        req_id,
        client_request_id,
        goat_bot_alerts,
        storage_cleanup,
        worktree_cleanup,
        snooze_presets,
        snooze_limited_threads,
        auto_resume_limited_threads,
        sidebar_auto_settle_on_merge,
        sidebar_auto_settle_keep_pull_requests,
        keep_awake_while_agents_work,
        keep_awake_display,
        artifact_storage_limit_gib,
        project_server_idle_minutes,
        project_server_max_per_project,
        project_server_max_global,
        project_server_memory_cap_mib,
        hub_standby_replication,
        hub_standby_machines,
        lan_connections,
        public_webhook_base_url,
        direct_mode,
        pen_impl,
        automatic_runtime_updates,
        automatic_server_updates,
        automatic_update_window,
        computer_use_enabled,
        cua_strict_input_guards,
        enable_computer_screen_capture,
        final_confirm,
        vault_fence_enabled,
        default_execution_machine,
        prompt_suggestions,
        enable_agent_browser_access,
        blocked_browser_hosts,
        browser_capture_redaction,
        show_agent_cursor,
        cursor_name_label,
        cursor_window_border,
        memory_enabled,
        memory_sync_enabled,
        memory_episodic_retention,
        memory_dream_enabled,
        memory_dream_require_l1_approval,
        memory_dream_model,
        memory_dream_authorized_providers,
        memory_semantic_enabled,
        automatic_git_fetch_interval,
        new_worktrees_start_from_origin,
        text_generation_model_selection,
        source_control_writing_style,
        github_account_choices,
        github_account_choice_patch: None,
        pull_request_watch_policy,
        source_control_custom_instructions,
        follow_change_request_templates,
        thread_title_instructions,
        disabled_global_skills,
        agent_tool_listing,
        enable_agent_theme_writes,
        mcp_lazy_start_servers,
        mcp_eager_servers,
        disabled_built_in_skills,
        provider_order,
        set_model_favorites: None,
        remote_live_access,
        notifications,
        proactive_bot,
        allowed_model_providers,
        driver_default_accounts,
        provider_account_order,
        paused_accounts,
        automatic_account_switching,
        exclude_api_keys_from_auto_switch,
        codex_allow_extra_credits,
        running_session_switch_policy,
        claude_oauth_usage_checks,
        machine: None,
    })
}

/// Validates `patch` across all 21 `HostSettings` fields and emits the full sequence of
/// `ClientFrame`s required to apply it (`UpsertMcpServer`, `RemoveMcpServer`, `UpdateSettings`).
pub fn build_human_update_frames(
    req_id_prefix: &str,
    client_request_id_prefix: &str,
    patch: &Map<String, Value>,
    current_mcp_servers: Option<&BTreeMap<String, McpServerConfig>>,
) -> Result<Vec<ClientFrame>, Box<SurfaceError>> {
    validate_human_patch(patch)?;

    let mut frames = Vec::new();

    if let Some(mcp_val) = patch.get("mcpServers") {
        let servers = parse_mcp_servers("mcpServers", mcp_val)?;
        let target_names: HashSet<String> = servers.keys().cloned().collect();

        for (idx, (name, server)) in servers.into_iter().enumerate() {
            frames.push(ClientFrame::UpsertMcpServer {
                machine: None,
                req_id: format!("{req_id_prefix}-mcp-upsert-{idx}"),
                client_request_id: format!("{client_request_id_prefix}-mcp-upsert-{idx}"),
                name,
                server,
            });
        }

        if let Some(current) = current_mcp_servers {
            for (idx, name) in current
                .keys()
                .filter(|name| !target_names.contains(name.as_str()))
                .enumerate()
            {
                frames.push(ClientFrame::RemoveMcpServer {
                    req_id: format!("{req_id_prefix}-mcp-remove-{idx}"),
                    client_request_id: format!("{client_request_id_prefix}-mcp-remove-{idx}"),
                    name: name.clone(),
                    machine: None,
                });
            }
        }
    }

    let settings_patch: Map<String, Value> = patch
        .iter()
        .filter(|(key, _)| key.as_str() != "mcpServers")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if !settings_patch.is_empty() {
        frames.push(build_human_update_frame(
            format!("{req_id_prefix}-settings"),
            format!("{client_request_id_prefix}-settings"),
            &settings_patch,
        )?);
    }

    Ok(frames)
}

pub fn read_setting_json_file(key: &str, path_str: &str) -> Result<Value, Box<SurfaceError>> {
    if path_str.trim().is_empty() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "invalid_setting_file",
            format!("Setting file path for '{key}' must not be empty."),
            false,
        )));
    }
    let file = std::fs::File::open(path_str).map_err(|_| {
        Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "invalid_setting_file",
            format!("Unable to read setting file for '{key}'."),
            false,
        ))
    })?;
    let meta = file.metadata().map_err(|_| {
        Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "invalid_setting_file",
            format!("Unable to inspect setting file for '{key}'."),
            false,
        ))
    })?;
    if !meta.is_file() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "invalid_setting_file",
            format!("Setting file for '{key}' must be a regular file."),
            false,
        )));
    }
    if meta.len() > MAX_SETTING_FILE_BYTES {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "invalid_setting_file",
            format!("Setting file for '{key}' exceeds the 1 MiB size limit."),
            false,
        )));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SETTING_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| {
            Box::new(SurfaceError::new(
                ErrorCode::InvalidRequest,
                "invalid_setting_file",
                format!("Unable to read setting file for '{key}'."),
                false,
            ))
        })?;
    if bytes.len() as u64 > MAX_SETTING_FILE_BYTES {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "invalid_setting_file",
            format!("Setting file for '{key}' exceeds the 1 MiB size limit."),
            false,
        )));
    }
    serde_json::from_slice::<Value>(&bytes).map_err(|_| invalid_value_error(key))
}

/// Parses a human CLI string value (or `@path/to/file.json`) for any known `HostSettings` key
/// into a validated `serde_json::Value` without ever echoing raw values in errors.
pub fn parse_human_cli_value(key: &str, raw: &str) -> Result<Value, Box<SurfaceError>> {
    if !is_known_key(key) {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "unknown_setting",
            format!("Unknown setting key: {}", redact_unknown_key(key)),
            false,
        )));
    }

    let parsed = if let Some(path_str) = raw.strip_prefix('@') {
        read_setting_json_file(key, path_str)?
    } else {
        match key {
            "computerUseEnabled"
            | "promptSuggestions"
            | "newWorktreesStartFromOrigin"
            | "snoozeLimitedThreads"
            | "autoResumeLimitedThreads"
            | "sidebarAutoSettleOnMerge"
            | "sidebarAutoSettleKeepPullRequests"
            | "keepAwakeWhileAgentsWork"
            | "keepAwakeDisplay"
            | "hubStandbyReplication"
            | "automaticAccountSwitching"
            | "excludeApiKeysFromAutoSwitch"
            | "codexAllowExtraCredits"
            | "claudeOAuthUsageChecks"
            | "lanConnections"
            | "automaticRuntimeUpdates"
            | "automaticServerUpdates"
            | "enableAgentThemeWrites"
            | "cuaStrictInputGuards"
            | "enableComputerScreenCapture"
            | "finalConfirm"
            | "vaultFenceEnabled"
            | "enableAgentBrowserAccess"
            | "showAgentCursor"
            | "cursorWindowBorder"
            | "memoryEnabled"
            | "memorySyncEnabled"
            | "memoryDreamEnabled"
            | "memoryDreamRequireL1Approval"
            | "memorySemanticEnabled"
            | "tailscaleProxyRouting"
            | "cliProxyEnabled"
            | "followChangeRequestTemplates" => match raw.trim().to_ascii_lowercase().as_str() {
                "true" | "on" | "1" => Value::Bool(true),
                "false" | "off" | "0" => Value::Bool(false),
                _ => return Err(invalid_value_error(key)),
            },
            "cliProxyEndpoint" | "publicWebhookBaseUrl" => {
                let trimmed = raw.trim();
                if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
                    Value::Null
                } else {
                    Value::String(trimmed.to_owned())
                }
            }
            "threadTitleInstructions"
            | "sourceControlWritingStyle"
            | "sourceControlCustomInstructions"
            | "agentToolListing"
            | "defaultExecutionMachine"
            | "goatBotAlerts"
            | "cursorNameLabel"
            | "browserCaptureRedaction"
            | "directMode"
            | "penImpl"
            | "runningSessionSwitchPolicy"
            | "memoryEpisodicRetention" => Value::String(raw.to_owned()),
            "textGenerationModelSelection"
            | "githubAccountChoices"
            | "pullRequestWatchPolicy"
            | "mcpLazyStartServers"
            | "mcpEagerServers"
            | "disabledGlobalSkills"
            | "disabledBuiltInSkills"
            | "storageCleanup"
            | "worktreeCleanup"
            | "snoozePresets"
            | "providerOrder"
            | "modelFavorites"
            | "memoryDreamModel"
            | "memoryDreamAuthorizedProviders"
            | "blockedBrowserHosts"
            | "mcpServers"
            | "notifications"
            | "proactiveBot"
            | "hubStandbyMachines"
            | "driverDefaultAccounts"
            | "providerAccountOrder"
            | "pausedAccounts"
            | "allowedModelProviders" => {
                serde_json::from_str::<Value>(raw).map_err(|_| invalid_value_error(key))?
            }
            _ => unreachable!("is_known_key checked above"),
        }
    };

    validate_human_value_for_key(key, &parsed)?;
    Ok(parsed)
}

pub fn agent_setting_value(settings: &HostSettings, key: &str) -> Option<Value> {
    match key {
        "computerUseEnabled" => Some(json!(settings.computer_use_enabled)),
        "defaultExecutionMachine" => Some(json!(settings.default_execution_machine)),
        "promptSuggestions" => Some(json!(settings.prompt_suggestions)),
        "newWorktreesStartFromOrigin" => Some(json!(settings.new_worktrees_start_from_origin)),
        "textGenerationModelSelection" => Some(json!(settings.text_generation_model_selection)),
        "sourceControlWritingStyle" => Some(json!(settings.source_control_writing_style)),
        "githubAccountChoices" => Some(json!(settings.github_account_choices)),
        "pullRequestWatchPolicy" => Some(json!(settings.pull_request_watch_policy)),
        "sourceControlCustomInstructions" => {
            Some(json!(settings.source_control_custom_instructions))
        }
        "followChangeRequestTemplates" => Some(json!(settings.follow_change_request_templates)),
        "threadTitleInstructions" => Some(json!(settings.thread_title_instructions)),
        "mcpLazyStartServers" => Some(json!(settings.mcp_lazy_start_servers)),
        "mcpEagerServers" => Some(json!(settings.mcp_eager_servers)),
        "disabledGlobalSkills" => Some(json!(settings.disabled_global_skills)),
        "disabledBuiltInSkills" => Some(json!(settings.disabled_built_in_skills)),
        "agentToolListing" => Some(json!(settings.agent_tool_listing)),
        "storageCleanup" => Some(settings.storage_cleanup.shown()),
        "worktreeCleanup" => Some(json!(settings.worktree_cleanup)),
        "snoozePresets" => Some(json!(settings.snooze_presets)),
        "snoozeLimitedThreads" => Some(json!(settings.snooze_limited_threads)),
        "autoResumeLimitedThreads" => Some(json!(settings.auto_resume_limited_threads)),
        "sidebarAutoSettleOnMerge" => Some(json!(settings.sidebar_auto_settle_on_merge)),
        "sidebarAutoSettleKeepPullRequests" => {
            Some(json!(settings.sidebar_auto_settle_keep_pull_requests))
        }
        _ => None,
    }
}

#[cfg(test)]
mod storage_cleanup_tests {
    use super::*;

    /// The wire leaves these two out while they have their defaults; a reader still sees them.
    #[test]
    fn build_output_settings_are_shown_at_any_value() {
        let mut settings = HostSettings::default();
        for (hours, gib) in [(Some(24), Some(50)), (Some(48), Some(7)), (None, None)] {
            settings.storage_cleanup.worktree_build_output_hours = hours;
            settings.storage_cleanup.worktree_build_output_budget_gib = gib;
            let value = agent_setting_value(&settings, "storageCleanup").unwrap();
            assert_eq!(value.get("worktreeBuildOutputHours"), Some(&json!(hours)));
            assert_eq!(value.get("worktreeBuildOutputBudgetGib"), Some(&json!(gib)));
            assert_eq!(value["worktreeAfterDays"], json!(7));
        }
    }
}

#[cfg(test)]
mod model_favorites_tests {
    //! goat-si/goat#6330: stars are a person's setting that changes one star at a time
    //! (update_settings.setModelFavorites); no settings patch, agent or person, replaces the list.
    use super::*;

    #[test]
    fn model_favorites_are_person_only_and_never_written_as_a_whole_list() {
        assert!(is_known_key("modelFavorites"));
        assert!(is_person_only("modelFavorites"));
        assert!(!is_agent_writable("modelFavorites"));
        let mut patch = Map::new();
        patch.insert(
            "modelFavorites".to_owned(),
            json!([{ "provider": "codex", "model": "gpt-6-luna" }]),
        );
        assert!(validate_human_patch(&patch).is_ok());
        let refused = build_human_update_frame("r".into(), "c".into(), &patch)
            .expect_err("a whole list is refused");
        assert_eq!(refused.reason, "model_favorites_requires_star");
        patch.insert(
            "modelFavorites".to_owned(),
            json!([{ "provider": "codex" }]),
        );
        assert!(validate_human_patch(&patch).is_err());
    }
}

#[cfg(test)]
mod lazy_server_list_tests {
    use super::*;
    #[test]
    fn cleans_and_validates_server_names() {
        assert_eq!(
            parse_mcp_lazy_servers("mcpLazyStartServers", &json!([" a ", "a", "b"])).unwrap(),
            vec!["a", "b"]
        );
        assert!(parse_mcp_lazy_servers("mcpLazyStartServers", &json!([""])).is_err());
        assert!(parse_mcp_lazy_servers("mcpLazyStartServers", &json!(true)).is_err());
        assert!(parse_mcp_lazy_servers("mcpLazyStartServers", &json!(vec!["a"; 257])).is_err());
    }
}

#[cfg(test)]
mod memory_v3_external_sources_tests {
    //! Memory v3 (docs/design/memory-v3-personal-assistant.md §6): external read-only folders are
    //! registered only through the memory_external_source_* commands, never through a settings
    //! patch, so no agent, phone, peer or generic settings write can add or widen one.
    use super::*;
    use serde_json::json;

    fn patch() -> Map<String, Value> {
        let mut p = Map::new();
        p.insert(
            "memoryExternalSources".to_owned(),
            json!([{ "path": "/data/notes" }]),
        );
        p
    }

    #[test]
    fn agent_settings_update_refuses_external_memory_folders() {
        let err = validate_patch(&patch()).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest, "{err:?}");
        assert!(!is_known_key("memoryExternalSources"));
        assert!(!is_agent_writable("memoryExternalSources"));
    }

    #[test]
    fn generic_settings_writes_cannot_carry_external_memory_folders() {
        assert!(
            build_human_update_frame("r".to_owned(), "c".to_owned(), &patch()).is_err(),
            "the human settings path refuses the key too"
        );
        let settings = serde_json::to_value(HostSettings::default()).unwrap();
        assert!(
            settings.get("memoryExternalSources").is_none(),
            "not a HostSettings field"
        );
        let frame: Result<ClientFrame, _> = serde_json::from_value(json!({
            "type": "update_settings",
            "reqId": "r",
            "clientRequestId": "c",
            "memoryExternalSources": [{ "path": "/data/notes" }]
        }));
        if let Ok(frame) = frame {
            let back = serde_json::to_value(&frame).unwrap();
            assert!(back.get("memoryExternalSources").is_none(), "{back}");
        }
    }

    #[test]
    fn parse_human_cli_value_handles_memory_dream_model() {
        let auto = parse_human_cli_value("memoryDreamModel", r#"{"mode":"auto"}"#)
            .expect("auto dream model JSON should parse");
        assert_eq!(auto, json!({"mode": "auto"}));

        let det = parse_human_cli_value("memoryDreamModel", r#"{"mode":"deterministic_only"}"#)
            .expect("deterministic_only dream model JSON should parse");
        assert_eq!(det, json!({"mode": "deterministic_only"}));

        assert!(
            parse_human_cli_value("memoryDreamModel", "not-json").is_err(),
            "malformed JSON must return an error, never panic"
        );
        assert!(
            parse_human_cli_value("memoryDreamModel", r#"{"mode":"pinned"}"#).is_err(),
            "pinned mode without selection must be rejected by validator"
        );
    }

    #[test]
    fn human_settings_accepts_opt_out_tokens_for_memory_dream_authorized_providers() {
        let mut patch = Map::new();
        patch.insert(
            "memoryDreamAuthorizedProviders".to_owned(),
            json!(["!antigravity", "!*", "codex"]),
        );
        let frame = build_human_update_frame("req-1".to_owned(), "cid-1".to_owned(), &patch)
            .expect("opt-out and wildcard tokens must pass human settings validator");
        let serialized = serde_json::to_value(&frame).expect("serialize frame");
        assert_eq!(
            serialized["memoryDreamAuthorizedProviders"],
            json!(["!antigravity", "!*", "codex"])
        );

        let mut bad_patch = Map::new();
        bad_patch.insert("memoryDreamAuthorizedProviders".to_owned(), json!(["!123"]));
        assert!(
            build_human_update_frame("req-2".to_owned(), "cid-2".to_owned(), &bad_patch).is_err(),
            "invalid opt-out token must be rejected"
        );
    }
}

#[test]
fn external_disabled_with_redacted_secret_slots_keeps_the_secret_and_opt_out() {
    let entry = json!({
        "transport":"stdio","command":"fixture","disabled":true,
        "env":{"KEY":{"hasValue":true}}
    });
    let input = parse_mcp_server_entry(&entry).unwrap();
    assert!(
        matches!(input, McpServerInput::Stdio {enabled:false, env, ..}
        if env.get("KEY") == Some(&McpSecretInput::Keep))
    );
}

#[test]
fn default_execution_machine_is_a_person_only_string() {
    let key = "defaultExecutionMachine";
    for raw in ["last", "hub", "desk.1"] {
        let value = parse_human_cli_value(key, raw).unwrap();
        assert_eq!(value, json!(raw));
        let patch = Map::from_iter([(key.to_owned(), value)]);
        let frame = build_human_update_frame("r".into(), "c".into(), &patch).unwrap();
        assert_eq!(serde_json::to_value(frame).unwrap()[key], raw);
        assert_eq!(
            parse_cli_value(key, raw).unwrap_err().code,
            ErrorCode::PermissionDenied
        );
        assert_eq!(
            validate_patch(&patch).unwrap_err().code,
            ErrorCode::PermissionDenied
        );
    }
    for bad in [json!(""), json!("not a machine"), Value::Null, json!(true)] {
        assert!(validate_human_value_for_key(key, &bad).is_err());
    }
}
