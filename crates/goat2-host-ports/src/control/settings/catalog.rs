//! Settings catalog descriptors, access classification, key redaction, and agent readback.

use goat2_contracts::{ControlAccess, HostSettings};
use serde_json::{Value, json};

use super::MAX_READ_KEYS;
use crate::api::{ErrorCode, SurfaceError};

/// Every setting somebody may write, in the order `environment.settings_read` lists them.
pub fn known_setting_keys() -> impl Iterator<Item = &'static str> {
    goat2_contracts::setting_controls().map(|control| control.id)
}

fn setting_access(key: &str) -> Option<ControlAccess> {
    goat2_contracts::control(key)
        .filter(|control| control.is_setting())
        .map(|control| control.access)
}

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
        key: "enforceWorkspaceTransferInFullAccess",
        value_type: "boolean",
        agent_writable: false,
        description: "Check Google Workspace data before it reaches an AI account in full access too (default false).",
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
    is_agent_writable(key) || is_person_only(key)
}

/// Returns `true` if `key` is in the agent-writable allowlist.
pub fn is_agent_writable(key: &str) -> bool {
    setting_access(key) == Some(ControlAccess::Agent)
}

pub fn is_person_only(key: &str) -> bool {
    setting_access(key) == Some(ControlAccess::Person)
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
        "enforceWorkspaceTransferInFullAccess" => {
            "A person decides whether Google Workspace data is checked before it reaches an AI account in full access."
        }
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
        "automaticGitFetchInterval" => Some(json!(settings.automatic_git_fetch_interval)),
        "sidebarAutoSettleOnMerge" => Some(json!(settings.sidebar_auto_settle_on_merge)),
        "sidebarAutoSettleKeepPullRequests" => {
            Some(json!(settings.sidebar_auto_settle_keep_pull_requests))
        }
        _ => None,
    }
}
