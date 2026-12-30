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

const fn agent(
    key: &'static str,
    value_type: &'static str,
    description: &'static str,
) -> SettingDescriptor {
    SettingDescriptor {
        key,
        value_type,
        description,
        agent_writable: true,
    }
}

const fn person(
    key: &'static str,
    value_type: &'static str,
    description: &'static str,
) -> SettingDescriptor {
    SettingDescriptor {
        agent_writable: false,
        ..agent(key, value_type, description)
    }
}

pub const ALL_SETTING_DESCRIPTORS: [SettingDescriptor; 78] = [
    person(
        "driverDefaultAccounts",
        "object",
        "The account each provider uses when a new session names none ({driver: instance id}).",
    ),
    person(
        "providerAccountOrder",
        "object",
        "Per provider, the order its other accounts are tried in when the default cannot take work ({driver: [instance id]}).",
    ),
    person(
        "pausedAccounts",
        "object",
        "Per provider, accounts that are never chosen for a session that names no account ({driver: [instance id]}).",
    ),
    person(
        "automaticAccountSwitching",
        "boolean",
        "Let GOAT move work off an account that cannot take it (on by default).",
    ),
    person(
        "excludeApiKeysFromAutoSwitch",
        "boolean",
        "Never choose an API key account in place of a closed one, since it bills per use (on by default).",
    ),
    person(
        "codexAllowExtraCredits",
        "boolean",
        "Let Codex go on with paid credits after the plan limits are used up (off by default).",
    ),
    person(
        "runningSessionSwitchPolicy",
        "string",
        "What running sessions do when their provider account is switched (ask, restart or keep).",
    ),
    person(
        "claudeOAuthUsageChecks",
        "boolean",
        "Let GOAT read Claude usage with the account's own sign-in when a person asks for it (off by default).",
    ),
    person(
        "defaultExecutionMachine",
        "string",
        "Where new work starts (last, hub, or a machine node id).",
    ),
    person(
        "pullRequestWatchPolicy",
        "object",
        "Policy for watched pull request events.",
    ),
    person(
        "githubAccountChoices",
        "object",
        "Preferred GitHub CLI account per forge host.",
    ),
    agent(
        "computerUseEnabled",
        "boolean",
        "Enable computer use automation on this host. Agents may turn it off; only a person turns it on (#4146).",
    ),
    agent(
        "newWorktreesStartFromOrigin",
        "boolean",
        "Default new worktrees to start from the remote-tracking base ref.",
    ),
    agent(
        "textGenerationModelSelection",
        "object",
        "Model selection used for background text generation such as thread titles.",
    ),
    agent(
        "sourceControlWritingStyle",
        "enum",
        "Writing style for generated source-control text.",
    ),
    agent(
        "sourceControlCustomInstructions",
        "string",
        "Custom source-control writing instructions.",
    ),
    agent(
        "followChangeRequestTemplates",
        "boolean",
        "Follow repository change-request templates.",
    ),
    agent(
        "threadTitleInstructions",
        "string",
        "Extra instructions appended when generating thread titles.",
    ),
    agent(
        "disabledGlobalSkills",
        "string[]",
        "Global skill identifiers disabled on this host.",
    ),
    agent(
        "disabledBuiltInSkills",
        "string[]",
        "Built-in skill names disabled on this host.",
    ),
    agent(
        "agentToolListing",
        "enum",
        "Agent tool listing profile exposed to models (core, full, or core_eval).",
    ),
    agent(
        "storageCleanup",
        "object",
        "Host worktree and storage cleanup retention settings.",
    ),
    agent(
        "worktreeCleanup",
        "object|null",
        "Optional override for worktree cleanup policy (null clears the override).",
    ),
    agent(
        "snoozePresets",
        "array",
        "Ordered list of thread snooze menu presets.",
    ),
    agent(
        "snoozeLimitedThreads",
        "boolean",
        "Automatically snooze threads that hit a provider usage limit until reset.",
    ),
    agent(
        "autoResumeLimitedThreads",
        "boolean",
        "Automatically resume usage-limited threads once the limit resets.",
    ),
    agent(
        "sidebarAutoSettleOnMerge",
        "boolean",
        "Automatically settle threads when their linked pull requests merge or close.",
    ),
    agent(
        "sidebarAutoSettleKeepPullRequests",
        "boolean",
        "Keep threads with open pull requests out of inactivity auto-settlement.",
    ),
    agent(
        "mcpLazyStartServers",
        "string[]",
        "Names of stdio MCP servers started on first use and stopped after two idle minutes when the host's lazy default is off (GOAT2_MCP_LAZY_DEFAULT=0); applies to new sessions.",
    ),
    agent(
        "mcpEagerServers",
        "string[]",
        "Names of stdio MCP servers that start with every session and stay up; every other stdio server starts on first use and stops after two idle minutes; applies to new sessions.",
    ),
    person(
        "mcpServers",
        "object",
        "Configured external MCP servers (redacted metadata; secrets stored separately).",
    ),
    person(
        "goatBotAlerts",
        "enum",
        "Bot attention notification routing (needs_you, needs_you_and_results, or off).",
    ),
    person(
        "keepAwakeWhileAgentsWork",
        "boolean",
        "Keep this machine awake while agents are actively running.",
    ),
    person(
        "artifactStorageLimitGiB",
        "number",
        "How much compressed text this machine's artifacts may use, in GiB (1 to 1024, default 10). The search index comes on top.",
    ),
    person(
        "projectServerIdleMinutes",
        "number",
        "Minutes without use after which a project server is stopped, unless a person keeps it running (1 to 1440, default 30).",
    ),
    person(
        "projectServerMaxPerProject",
        "number",
        "How many servers one project may run at once (1 to 6, default 3).",
    ),
    person(
        "projectServerMaxGlobal",
        "number",
        "How many project servers this machine may run at once (1 to 16, default 8).",
    ),
    person(
        "projectServerMemoryCapMiB",
        "number",
        "Memory one project server may use, in MiB (256 to 6144, default 2048). One over it for a minute is ended.",
    ),
    person(
        "keepAwakeDisplay",
        "boolean",
        "Also keep the display awake while keep-awake assertions are active.",
    ),
    person(
        "hubStandbyReplication",
        "boolean",
        "Copy this machine's bots to a standby machine in the background while it is the bots' home (off by default).",
    ),
    person(
        "hubStandbyMachines",
        "string[]",
        "Node ids that may hold the standby copy of this machine's bots; empty lets GOAT choose.",
    ),
    person(
        "lanConnections",
        "boolean",
        "Let other machines and phones connect to this one directly on this network (off on Windows).",
    ),
    person(
        "directMode",
        "enum",
        "How other machines and phones reach this one directly: off (relays only), tailnet (Tailscale addresses only) or lan (this network and Tailscale); off on Windows.",
    ),
    person(
        "publicWebhookBaseUrl",
        "string|null",
        "Public https address senders use to reach this host's webhooks, shown in webhook addresses; empty clears it.",
    ),
    person(
        "automaticRuntimeUpdates",
        "boolean",
        "Update provider CLIs and OpenCodex on this machine while it is idle (an OpenCodex Child follows its Home).",
    ),
    person(
        "automaticServerUpdates",
        "boolean",
        "Update this machine's GOAT 2 server on its release channel while it is idle (an OpenCodex Child follows its Home).",
    ),
    person(
        "automaticUpdateWindow",
        "object|null",
        "The daily local time, such as 04:00-05:00, at which automatic updates stop running threads instead of waiting for them; null always waits.",
    ),
    person(
        "enableAgentThemeWrites",
        "boolean",
        "Allow agents with settings access to publish environment themes.",
    ),
    person(
        "cuaStrictInputGuards",
        "boolean",
        "Enforce strict computer-use input guards (paste block, chat send confirmation, table-cell edit guard).",
    ),
    person(
        "enableComputerScreenCapture",
        "boolean",
        "Let computer use capture screen pixels; off keeps it to the accessibility tree.",
    ),
    person(
        "finalConfirm",
        "boolean",
        "Pause once before externally visible sends, posts, purchases, deletions, or final submits in normal threads (default false).",
    ),
    person(
        "vaultFenceEnabled",
        "boolean",
        "Start agents behind the Vault fence, which keeps them out of GOAT's data folders and the Keychain (default false).",
    ),
    person(
        "enforceWorkspaceTransferInFullAccess",
        "boolean",
        "Check Google Workspace data before it reaches an AI account in full access too (default false).",
    ),
    agent(
        "promptSuggestions",
        "boolean",
        "Offer a predicted next prompt in the composer after a run completes (default true).",
    ),
    person(
        "enableAgentBrowserAccess",
        "boolean",
        "Allow agents to use browser tabs on this machine (off refuses every agent tab call).",
    ),
    person(
        "blockedBrowserHosts",
        "array",
        "Hosts agent browser tabs may never reach, each with its subdomains (bare host names; [] clears).",
    ),
    person(
        "browserCaptureRedaction",
        "enum",
        "Where browser captures hide passwords and secrets: all sites, all but localhost (default), or none.",
    ),
    person(
        "showAgentCursor",
        "boolean",
        "Display the agent cursor overlay during screen automation.",
    ),
    person(
        "cursorNameLabel",
        "enum",
        "When to show the bot name badge beside the agent cursor (minimal or always).",
    ),
    person(
        "cursorWindowBorder",
        "boolean",
        "Highlight controlled desktop windows with a native border.",
    ),
    person(
        "memoryEnabled",
        "boolean",
        "Enable the local memory layer on this host.",
    ),
    person(
        "memorySyncEnabled",
        "boolean",
        "Enable multi-device memory synchronization over Pen.",
    ),
    person(
        "memoryEpisodicRetention",
        "enum",
        "Retention policy for daily episodic memory shards (never, 30d, or 90d).",
    ),
    person(
        "memoryDreamEnabled",
        "boolean",
        "Enable scheduled background memory dreaming consolidation.",
    ),
    person(
        "memoryDreamRequireL1Approval",
        "boolean",
        "Require user approval before memory dreaming modifies L1 memory.",
    ),
    person(
        "memoryDreamModel",
        "object",
        "Dreaming model policy (auto, pinned model selection, or deterministic_only).",
    ),
    person(
        "memoryDreamAuthorizedProviders",
        "array",
        "Dreaming provider authorization rules ([] = connected providers enabled by default; !<id> opts out a provider; !* opts out all unless explicitly listed).",
    ),
    person(
        "memorySemanticEnabled",
        "boolean",
        "Enable local semantic memory embeddings on this host.",
    ),
    agent(
        "automaticGitFetchInterval",
        "integer",
        "Automatic background Git upstream fetch interval in milliseconds (0 disables; max 86400000).",
    ),
    person(
        "tailscaleProxyRouting",
        "boolean",
        "Opt-in flag permitting Tailscale tailnet addresses (100.64.0.0/10, *.ts.net) for the optional secondary CLI proxy.",
    ),
    person(
        "cliProxyEnabled",
        "boolean",
        "Enable the optional secondary CLI proxy (strictly isolated from OpenCodex).",
    ),
    person(
        "cliProxyEndpoint",
        "string|null",
        "Optional loopback or Tailscale endpoint URL for the secondary CLI proxy (null clears).",
    ),
    person(
        "providerOrder",
        "array",
        "Provider instance ids in the order Settings > Providers and the model picker show them ([] is the built-in order).",
    ),
    person(
        "modelFavorites",
        "array",
        "Models the person starred in the model picker ({provider, model} each, in the order starred).",
    ),
    person(
        "remoteLiveAccess",
        "object",
        "How far other devices reach this machine's live devices, desktop and browser (off, view or control each; default control).",
    ),
    person(
        "notifications",
        "object",
        "Host-owned cross-surface notification policy (quiet hours, turn completion mode, phone-away and desktop-hold timing).",
    ),
    person(
        "proactiveBot",
        "object",
        "Proactive bot activity harvesting, channel opt-ins, quiet hours folding, and morning briefing schedule.",
    ),
    person(
        "allowedModelProviders",
        "string[]",
        "Allowlist of model provider instance IDs, driver kinds, or ACP agent IDs permitted on this host (empty allows all configured providers).",
    ),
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
