//! Settings schema specification table and key validation for `environment.settings_schema`.

use super::validation::MAX_SCHEMA_KEYS;
use crate::api::{ErrorCode, SurfaceResult};

pub struct SettingSchemaSpec {
    pub key: &'static str,
    pub value_type: &'static str,
    pub description: &'static str,
    pub writable_by: &'static str,
    pub readable_by_agent: bool,
    pub allowed_values: Option<&'static [&'static str]>,
    pub reason: Option<&'static str>,
}

const fn agent(
    key: &'static str,
    value_type: &'static str,
    description: &'static str,
) -> SettingSchemaSpec {
    SettingSchemaSpec {
        key,
        value_type,
        description,
        writable_by: "agent",
        readable_by_agent: true,
        allowed_values: None,
        reason: None,
    }
}

const fn person(
    key: &'static str,
    value_type: &'static str,
    description: &'static str,
) -> SettingSchemaSpec {
    SettingSchemaSpec {
        key,
        value_type,
        description,
        writable_by: "person_only",
        readable_by_agent: true,
        allowed_values: None,
        reason: Some(
            "Change it with control.plan and control.run: directly in full access, after a person's one-click approval otherwise.",
        ),
    }
}

impl SettingSchemaSpec {
    const fn always_asks(mut self) -> Self {
        self.reason = Some(
            "Change it with control.run. A person approves every change with one click, in full access too.",
        );
        self
    }

    const fn with_values(mut self, values: &'static [&'static str]) -> Self {
        self.allowed_values = Some(values);
        self
    }
}

pub const SETTINGS_SCHEMA: [SettingSchemaSpec; 78] = [
    person("driverDefaultAccounts", "object", "The account each provider uses when a new session names none ({driver: instance id})."),
    person("providerAccountOrder", "object", "Per provider, the order its other accounts are tried in when the default cannot take work ({driver: [instance id]})."),
    person("pausedAccounts", "object", "Per provider, accounts that are never chosen for a session that names no account ({driver: [instance id]})."),
    person("automaticAccountSwitching", "boolean", "Let GOAT move work off an account that cannot take it (on by default)."),
    person("excludeApiKeysFromAutoSwitch", "boolean", "Never choose an API key account in place of a closed one, since it bills per use (on by default)."),
    person("codexAllowExtraCredits", "boolean", "Let Codex go on with paid credits after the plan limits are used up (off by default)."),
    person("runningSessionSwitchPolicy", "string", "What running sessions do when their provider account is switched (ask, restart or keep).").with_values(&["ask", "restart", "keep"]),
    person("claudeOAuthUsageChecks", "boolean", "Let GOAT read Claude usage with the account's own sign-in when a person asks for it (off by default)."),
    person("defaultExecutionMachine", "string", "Where new work starts (last, hub, or a machine node id)."),
    person("pullRequestWatchPolicy", "object", "Policy for watched pull request events."),
    agent("computerUseEnabled", "boolean", "Whether desktop computer-use automation is enabled on this host. Outside full access a person approves turning it on (#4146)."),
    agent("promptSuggestions", "boolean", "Whether the composer offers a predicted next prompt after a run completes (default true)."),
    agent("newWorktreesStartFromOrigin", "boolean", "Whether newly created git worktrees default to starting from the remote-tracking base ref."),
    agent("textGenerationModelSelection", "object", "Default provider instance and model used for background text generation such as thread titles."),
    agent("threadTitleInstructions", "string", "Optional extra guidance appended to automatic thread title generation (at most 4096 UTF-16 units)."),
    agent("sourceControlWritingStyle", "string", "Writing style for generated commit and pull request text.").with_values(&["repo_conventions", "conventional_commits", "custom"]),
    agent("sourceControlCustomInstructions", "string", "Custom instructions for generated source-control text."),
    agent("followChangeRequestTemplates", "boolean", "Use the repository's change request template when available."),
    agent("disabledGlobalSkills", "array<string>", "List of global skill identifiers disabled on this host."),
    agent("disabledBuiltInSkills", "array<string>", "List of built-in skill identifiers disabled on this host."),
    agent("agentToolListing", "enum", "Which tool listing mode the host exposes to agent sessions.").with_values(&["core", "full", "core_eval"]),
    agent("storageCleanup", "object", "Automatic storage and worktree retention cleanup policy."),
    agent("worktreeCleanup", "object|null", "Optional override for worktree cleanup thresholds; null falls back to storageCleanup."),
    agent("snoozePresets", "array<object>", "Ordered list of thread snooze menu presets (up to 8 entries)."),
    agent("snoozeLimitedThreads", "boolean", "Automatically snooze threads that hit a provider usage limit until the limit resets."),
    agent("autoResumeLimitedThreads", "boolean", "Automatically resume threads that hit a provider usage limit once the limit resets."),
    agent("automaticGitFetchInterval", "integer", "Periodic isolated upstream git fetch interval in milliseconds (0 disables automatic upstream fetches; max 3600000)."),
    agent("sidebarAutoSettleOnMerge", "boolean", "Automatically settle a thread once its linked pull request merges."),
    agent("sidebarAutoSettleKeepPullRequests", "boolean", "Keep threads with open pull requests from auto-settling due to inactivity."),
    agent("mcpLazyStartServers", "string[]", "Names of stdio MCP servers started on first use and stopped after two idle minutes when the host's lazy default is off (GOAT2_MCP_LAZY_DEFAULT=0); applies to new sessions."),
    agent("mcpEagerServers", "string[]", "Names of stdio MCP servers that start with every session and stay up; every other stdio server starts on first use and stops after two idle minutes; applies to new sessions."),
    person("mcpServers", "object", "Configured external MCP servers with redacted secret slot metadata."),
    person("goatBotAlerts", "enum", "Which bot attention events trigger notifications for the person.").with_values(&["needs_you", "needs_you_and_results", "off"]),
    person("keepAwakeWhileAgentsWork", "boolean", "Whether the host prevents the machine from sleeping while agents are working."),
    person("artifactStorageLimitGiB", "number", "How much compressed text this machine's artifacts may use, in GiB (1 to 1024, default 10). The search index comes on top."),
    person("projectServerIdleMinutes", "number", "Minutes without use after which a project server is stopped, unless a person keeps it running (1 to 1440, default 30)."),
    person("projectServerMaxPerProject", "number", "How many servers one project may run at once (1 to 6, default 3)."),
    person("projectServerMaxGlobal", "number", "How many project servers this machine may run at once (1 to 16, default 8)."),
    person("projectServerMemoryCapMiB", "number", "Memory one project server may use, in MiB (256 to 6144, default 2048). One over it for a minute is ended."),
    person("keepAwakeDisplay", "boolean", "Whether the host also prevents display sleep while keep-awake assertions are active."),
    person("hubStandbyReplication", "boolean", "Whether this machine copies its bots to a standby machine in the background while it is the bots' home."),
    person("hubStandbyMachines", "string[]", "Node ids that may hold the standby copy; empty lets GOAT choose."),
    person("lanConnections", "boolean", "Whether other machines and phones may connect to this one directly on this network (off on Windows)."),
    person("directMode", "enum", "How other machines and phones reach this one directly: off (relays only), tailnet (Tailscale addresses only) or lan (this network and Tailscale); off on Windows.").with_values(&["off", "tailnet", "lan"]),
    person("automaticRuntimeUpdates", "boolean", "Whether provider CLIs and OpenCodex update on their own while this machine is idle (an OpenCodex Child follows its Home)."),
    person("automaticServerUpdates", "boolean", "Whether this machine's GOAT 2 server (and the desktop app's installs) update on their own while idle (an OpenCodex Child follows its Home)."),
    person("automaticUpdateWindow", "object|null", "The daily local time at which automatic updates stop running threads instead of waiting for them; null always waits."),
    person("enableAgentThemeWrites", "boolean", "Whether agents with settings access are allowed to publish environment themes."),
    person("cuaStrictInputGuards", "boolean", "Whether strict computer-use input guards (paste block, chat send confirmation, table-cell edit guard) are enforced."),
    person("enableComputerScreenCapture", "boolean", "Whether computer use may capture screen pixels; false keeps it to the accessibility tree and refuses screenshots."),
    person("finalConfirm", "boolean", "Whether normal threads pause once via request.ask before externally visible sends, posts, purchases, deletions, or final submits (default false)."),
    person("vaultFenceEnabled", "boolean", "Whether agents start behind the Vault fence, which keeps them out of GOAT's data folders and the Keychain (default false).").always_asks(),
    person("enforceWorkspaceTransferInFullAccess", "boolean", "Whether Google Workspace data is also checked before it reaches an AI account in full access (default false)."),
    person("enableAgentBrowserAccess", "boolean", "Whether agents may use browser tabs on this machine (off refuses every agent tab call)."),
    person("blockedBrowserHosts", "array", "Hosts agent browser tabs may never reach, each with its subdomains (bare host names)."),
    person("browserCaptureRedaction", "enum", "Where browser captures hide passwords and secrets: every site, every site but localhost (default), or none.").with_values(&["all", "skip-localhost", "off"]),
    person("githubAccountChoices", "object", "Preferred GitHub CLI account per forge host."),
    person("showAgentCursor", "boolean", "Whether the agent cursor overlay is displayed during screen automation."),
    person("cursorNameLabel", "enum", "When the bot name badge is displayed beside the agent cursor.").with_values(&["minimal", "always"]),
    person("cursorWindowBorder", "boolean", "Whether the native window border highlight is shown around controlled windows."),
    person("memoryEnabled", "boolean", "Whether the local persistent memory layer is enabled on this host."),
    person("memorySyncEnabled", "boolean", "Whether multi-device memory synchronization over Pen is enabled on this host."),
    person("memoryEpisodicRetention", "enum", "Retention policy for daily episodic memory shards.").with_values(&["never", "30d", "90d"]),
    person("memoryDreamEnabled", "boolean", "Whether scheduled background memory dreaming consolidation is enabled on this host."),
    person("memoryDreamRequireL1Approval", "boolean", "Whether memory dreaming proposals affecting L1 memory require user approval."),
    person("memoryDreamModel", "object", "Dreaming model policy: auto, a pinned model selection, or deterministic_only."),
    person("memoryDreamAuthorizedProviders", "array", "Dreaming provider authorization rules ([] = connected providers enabled by default; !<id> opts out a provider; !* opts out all unless explicitly listed)."),
    person("memorySemanticEnabled", "boolean", "Whether local semantic memory embeddings are enabled on this host."),
    person("tailscaleProxyRouting", "boolean", "Whether Tailscale tailnet hosts (100.64.0.0/10, *.ts.net) are permitted for the optional secondary CLI proxy."),
    person("cliProxyEnabled", "boolean", "Whether the optional secondary CLI proxy is enabled on this host (strictly isolated from OpenCodex)."),
    person("publicWebhookBaseUrl", "string|null", "Public https address senders use to reach this host's webhooks."),
    person("cliProxyEndpoint", "string|null", "Optional loopback or Tailscale endpoint URL for the secondary CLI proxy."),
    person("providerOrder", "array", "Provider instance ids in the order Settings > Providers and the model picker's provider rail show them; unlisted providers follow in the built-in order."),
    person("modelFavorites", "array", "Models the person starred in the model picker ({provider, model} each, in the order starred)."),
    person("remoteLiveAccess", "object", "How far other devices reach this machine's live devices, desktop and browser: off, view or control each (default control)."),
    person("notifications", "object", "Host-owned cross-surface notification policy: quiet hours, turn completion mode, phone-away and desktop-hold timing, and preview redaction (hidePreviews)."),
    person("proactiveBot", "object", "Proactive bot activity harvesting, channel opt-ins, quiet hours folding, and morning briefing schedule."),
    person("allowedModelProviders", "string[]", "Allowlist of model provider instance IDs, driver kinds, or ACP agent IDs permitted on this host (empty allows all configured providers)."),
];

pub fn find_schema_spec(key: &str) -> Option<&'static SettingSchemaSpec> {
    SETTINGS_SCHEMA.iter().find(|spec| spec.key == key)
}

#[allow(clippy::result_large_err)] // reason: returns SurfaceResult directly for MCP dispatch
pub fn validate_schema_keys(keys: &[String]) -> Result<(), SurfaceResult> {
    if keys.len() > MAX_SCHEMA_KEYS {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_request",
            format!("At most {MAX_SCHEMA_KEYS} setting keys may be requested at once."),
            false,
        ));
    }
    let unknown: Vec<String> = keys
        .iter()
        .filter(|key| find_schema_spec(key.as_str()).is_none())
        .map(|key| crate::secrets::redact::redact_text(key))
        .collect();
    if !unknown.is_empty() {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "unknown_setting",
            format!("Unknown setting key(s): {}", unknown.join(", ")),
            false,
        ));
    }
    Ok(())
}
