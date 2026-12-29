//! Host settings a person changes from the UI (docs/structure/71 I-2), kept in
//! `<dataDir>/settings.json` as [HostSettingsFile].

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::attention::GoatBotAlerts;
use crate::browser_capture_redaction::BrowserCaptureRedaction;
use crate::memory::{MemoryDreamModelConfig, MemoryEpisodicRetention};
use crate::model::ModelSelection;
use crate::skills_mcp::{AgentToolListing, McpServerConfig};

/// Most UTF-16 units [HostSettings::thread_title_instructions] may hold after trimming.
pub const THREAD_TITLE_INSTRUCTIONS_MAX_UTF16: usize = 4096;

/// Default interval in milliseconds for automatic background Git upstream fetch
/// (v1 `DEFAULT_AUTOMATIC_GIT_FETCH_INTERVAL = Duration.seconds(30)`).
pub const DEFAULT_AUTOMATIC_GIT_FETCH_INTERVAL_MS: u32 = 30_000;

/// Maximum interval in milliseconds for [HostSettings::automatic_git_fetch_interval] (24 hours).
/// Zero disables automatic background upstream fetches.
pub const MAX_AUTOMATIC_GIT_FETCH_INTERVAL_MS: u32 = 86_400_000;

/// [HostSettingsFile::version] this build writes. A reader refuses any other value
/// (no-downgrade rule).
pub const HOST_SETTINGS_FILE_VERSION: u32 = 1;

/// Most provider instance ids [HostSettings::provider_order] may hold (goat-si/goat#4257).
pub const MAX_PROVIDER_ORDER: usize = 128;

/// Most models [HostSettings::model_favorites] may hold, and most changes one `update_settings`
/// `setModelFavorites` may carry (goat-si/goat#6330).
pub const MAX_MODEL_FAVORITES: usize = 256;

/// Most characters a [ModelFavorite::model] may hold.
pub const MAX_MODEL_FAVORITE_MODEL_CHARS: usize = 256;

mod file_decode;
#[cfg(test)]
mod tests;
mod types;
mod validators;

use file_decode::{host_settings_file_version, read_file_settings};
pub use types::{
    CursorNameLabel, DeviceSettings, DirectMode, LanConnectionsStatus, ModelFavorite,
    ModelFavoriteChange, PhoneProtectedApps, PullRequestWatchPolicy, PullRequestWatchWakeMode,
    SourceControlWritingStyle,
};
use validators::{
    artifact_storage_limit_gib, default_artifact_storage_limit_gib,
    default_automatic_git_fetch_interval, default_goat_bot_alerts, default_true,
    is_default_artifact_storage_limit, is_true,
};
pub(crate) use validators::{
    automatic_git_fetch_interval, present_artifact_storage_limit_gib, project_server_limits,
    source_control_instructions, title_instructions,
};
pub use validators::{
    default_text_generation_model_selection, dream_authorized_providers, hub_standby_machines,
    model_favorites, provider_order,
};

impl HostSettings {
    /// The person's direct connections mode: [Self::direct_mode] when set, else the v1.12 switch
    /// [Self::lan_connections] (on is lan, off is off). None only while both are absent: the migration has not
    /// decided yet (docs/design/pen-lan-off.md rule 5).
    pub fn direct_mode_setting(&self) -> Option<DirectMode> {
        self.direct_mode
            .or(self.lan_connections.map(DirectMode::from_lan))
    }

    /// Stores a person's mode: [Self::direct_mode], with [Self::lan_connections] following it (true only for lan),
    /// so a reader of the v1.12 switch sees the same choice and the migration counts as decided.
    pub fn set_direct_mode(&mut self, mode: DirectMode) {
        self.direct_mode = Some(mode);
        self.lan_connections = Some(mode == DirectMode::Lan);
    }

    /// What happens to running and limit-stopped threads when a driver's default account changes: the person's
    /// choice, else they move to the new account (goat-si/goat#7245).
    pub fn effective_running_session_switch_policy(&self) -> crate::RunningSessionSwitchPolicy {
        self.running_session_switch_policy.unwrap_or_default()
    }
}

/// Settings the host applies. Each field has a default, so a file written by an older build reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostSettings {
    /// Which bot attention events reach the person (v1 `goatBotAlerts`,
    /// goatBotSessionRouting.ts:8-10); default `needs_you` (owner O-5).
    #[serde(default = "default_goat_bot_alerts")]
    pub goat_bot_alerts: GoatBotAlerts,
    /// Default for new worktrees whose strategy leaves `startFromOrigin` out (v1
    /// `newWorktreesStartFromOrigin`, packages/contracts/src/settings.ts:1307-1309 @916b5ccc1b2):
    /// true creates them from the remote-tracking base ref. Default true, so a settings.json
    /// written before this field reads as true. An older build that rewrites the file drops it,
    /// and it then reads back as true. A per-project override is not in this contract yet.
    #[serde(default = "default_true")]
    pub new_worktrees_start_from_origin: bool,
    /// Model for background text generation such as thread titles (v1
    /// `textGenerationModelSelection`, packages/contracts/src/settings.ts:1317-1330 @916b5ccc1b2).
    /// Default `{instanceId: "codex", model: "gpt-6-luna", options: [{id: "reasoningEffort",
    /// value: "low"}]}` (v1 model.ts:134,137), so a settings.json written before this field reads
    /// as the default; an older build that rewrites the file drops it, and it reads back as the
    /// default.
    #[serde(default = "default_text_generation_model_selection")]
    pub text_generation_model_selection: ModelSelection,
    #[serde(default)]
    pub source_control_writing_style: SourceControlWritingStyle,
    /// Preferred signed-in GitHub CLI account for each forge host; empty uses gh's active account.
    #[serde(default)]
    pub github_account_choices: BTreeMap<String, String>,
    #[serde(default, with = "source_control_instructions")]
    #[ts(as = "String")]
    #[schemars(with = "String")]
    pub source_control_custom_instructions: String,
    #[serde(default = "default_true")]
    pub follow_change_request_templates: bool,
    /// Extra instructions for generated thread titles (v1 `threadTitleInstructions`,
    /// settings.ts:1331, a TrimmedString defaulting to ""). Trimmed of ECMAScript whitespace on
    /// read like v1; at most [THREAD_TITLE_INSTRUCTIONS_MAX_UTF16] UTF-16 units after trimming
    /// (a GOAT 2 bound; the schema's maxLength counts code points and applies before trimming, so
    /// a padded value serde accepts can fail the schema; serde is authoritative).
    #[serde(default, with = "title_instructions")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(max = 4096))]
    pub thread_title_instructions: String,
    /// Global skills (`goat:<folder>`) switched off on this host (v1 `disabledGlobalSkills`,
    /// `packages/contracts/src/globalSkills.ts:8-12` @916b5ccc1b2).
    #[serde(default)]
    pub disabled_global_skills: Vec<String>,
    /// What `tools/list` exposes to agents: `core` (default), `full`, or `core_eval` (v1
    /// `agentToolListing`, `packages/contracts/src/agentSurface/listing.ts:7-14` @916b5ccc1b2).
    #[serde(default)]
    pub agent_tool_listing: AgentToolListing,
    /// Allow agents with settings access to publish environment themes (v1
    /// `enableAgentThemeWrites`, `packages/contracts/src/settings.ts:1293` @916b5ccc1b2).
    #[serde(default)]
    pub enable_agent_theme_writes: bool,
    /// Names of user-configured stdio MCP servers started on demand in new sessions (PERF-P0-09 opt-in).
    /// On Unix every stdio server is on demand by default (Perf-R5), so this list only matters when the host runs
    /// with `GOAT2_MCP_LAZY_DEFAULT=0`; it is kept so older settings files and clients keep working.
    #[serde(default)]
    pub mcp_lazy_start_servers: Vec<String>,
    /// Names of user-configured stdio MCP servers that start with every new session and stay up (Perf-R5).
    /// Every other stdio server starts on its first call and stops after two idle minutes. Wins over
    /// [Self::mcp_lazy_start_servers].
    #[serde(default)]
    pub mcp_eager_servers: Vec<String>,
    /// Built-in skills switched off on this host (v1 `disabledBuiltInSkills`,
    /// `packages/contracts/src/computerUseSettings.ts:13-19` @916b5ccc1b2). Stored as open strings
    /// so a future built-in skill written by a newer build decodes cleanly without freezing settings.
    #[serde(default)]
    pub disabled_built_in_skills: Vec<String>,
    /// Configured external MCP servers (W4-3). Carries metadata and redacted secret slots only;
    /// raw secret values live exclusively in `<dataDir>/secrets` via `FileSecretStore`.
    #[serde(default)]
    pub mcp_servers: BTreeMap<String, McpServerConfig>,
    /// Worktree cleanup policy; an older settings file receives the owner defaults.
    #[serde(default)]
    pub storage_cleanup: crate::storage_cleanup::StorageCleanupSettings,
    /// Absent uses storage_cleanup rules; v1's null reads as absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::storage_cleanup::WorktreeCleanup")]
    pub worktree_cleanup: Option<crate::storage_cleanup::WorktreeCleanup>,
    /// The snooze menu (C5-32; v1 `snoozePresets`, snoozePresets.ts:44-48 @916b5ccc1b2): at most
    /// [crate::limits::MAX_SNOOZE_PRESETS] presets in menu order. Default v1's five
    /// ([crate::default_snooze_presets]), so a settings.json written before this field reads as the
    /// default; an older build that rewrites the file drops it, and it reads back as the default.
    #[serde(
        default = "crate::snooze::default_snooze_presets",
        with = "crate::snooze::list"
    )]
    #[ts(as = "Vec<crate::SnoozePreset>")]
    #[schemars(with = "Vec<crate::SnoozePreset>", length(max = 8))]
    pub snooze_presets: Vec<crate::SnoozePreset>,
    /// Snooze a thread that hit a provider usage limit until the limit resets (C5-32; v1
    /// `snoozeLimitedThreads`, snoozePresets.ts:44, used by UsageLimitRecoveryWorker.ts:102). Default
    /// false.
    #[serde(default)]
    pub snooze_limited_threads: bool,
    /// Resume a thread that hit a provider usage limit once the limit resets (C5-32; v1
    /// `autoResumeLimitedThreads`, settings.ts:1266). Default false.
    #[serde(default)]
    pub auto_resume_limited_threads: bool,
    /// Copy this machine's bots to a standby machine in the background while it is the bots' home
    /// (Auto Hub). Default false: bot archives leave this machine only when a person moves the home.
    /// A person's setting: only `update_settings` changes it. Left out of the JSON while false so the
    /// default costs no settings bytes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub hub_standby_replication: bool,
    /// Node ids that may hold the standby copy; empty lets GOAT choose. Only read while
    /// [Self::hub_standby_replication] is on. A person's setting; left out while empty.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "hub_standby_machines::deserialize_file"
    )]
    #[ts(as = "Option<Vec<String>>", optional)]
    #[schemars(length(max = 64), inner(length(min = 1, max = 256)))]
    pub hub_standby_machines: Vec<String>,
    /// Keep this machine awake while agents work (C5-35, G6 S5; v1 `keepAwakeWhileAgentsWork`,
    /// settings.ts:1217 @916b5ccc1b2). Default true, so a settings.json written before reads true.
    /// A person's setting (v1 agentSurface/settingsAccess.ts:64: "A person controls whether this
    /// machine is allowed to sleep."): only the local UI's `update_settings` changes it; no agent
    /// surface sets host settings, and the peer router refuses UI commands. R-D's phone command
    /// router is not built yet; its allow list must leave `update_settings` off. The host holds the
    /// machine awake only where `host_status.keepAwakeWhileAgentsWork` says it can.
    #[serde(default = "default_true")]
    pub keep_awake_while_agents_work: bool,
    /// Also prevent display sleep (`Level::Display`) while keep-awake assertions are active
    /// (default false; persisted in settings.json). Left out of the JSON while false so the
    /// default costs no settings bytes. A person's setting: only the local UI's `update_settings`
    /// changes it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub keep_awake_display: bool,
    /// How much compressed text this machine's artifacts may use, in GiB (1 to 1024); the search
    /// index comes on top. A lower limit refuses new writes and deletes nothing. Left out of the JSON at its default of 10. A person's setting:
    /// only the local UI's `update_settings` changes it.
    #[serde(
        rename = "artifactStorageLimitGiB",
        default = "default_artifact_storage_limit_gib",
        skip_serializing_if = "is_default_artifact_storage_limit",
        deserialize_with = "artifact_storage_limit_gib"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 1024))]
    pub artifact_storage_limit_gib: u32,
    /// Minutes without use after which a project server is stopped, unless a person keeps it running (1 to 1440, default 30). A person's setting: only the local UI's `update_settings` changes it.
    #[serde(
        default = "project_server_limits::default_idle_minutes",
        skip_serializing_if = "project_server_limits::is_default_idle_minutes",
        deserialize_with = "project_server_limits::idle_minutes"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 1440))]
    pub project_server_idle_minutes: u32,
    /// How many servers one project may run at once (1 to 6, default 3). A person's setting: only the local UI's `update_settings` changes it.
    #[serde(
        default = "project_server_limits::default_max_per_project",
        skip_serializing_if = "project_server_limits::is_default_max_per_project",
        deserialize_with = "project_server_limits::max_per_project"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 6))]
    pub project_server_max_per_project: u32,
    /// How many project servers this machine may run at once (1 to 16, default 8). A person's setting: only the local UI's `update_settings` changes it.
    #[serde(
        default = "project_server_limits::default_max_global",
        skip_serializing_if = "project_server_limits::is_default_max_global",
        deserialize_with = "project_server_limits::max_global"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 16))]
    pub project_server_max_global: u32,
    /// Memory one project server may use, in MiB (256 to 6144, default 2048). A person's setting: only the local UI's `update_settings` changes it.
    #[serde(
        rename = "projectServerMemoryCapMiB",
        default = "project_server_limits::default_memory_cap_mib",
        skip_serializing_if = "project_server_limits::is_default_memory_cap_mib",
        deserialize_with = "project_server_limits::memory_cap_mib"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 256, max = 6144))]
    pub project_server_memory_cap_mib: u32,
    /// Connections on this network (docs/design/pen-lan-off.md, owner decision 2026-12-07): Pen's direct LAN listener
    /// and LAN discovery. Absent until the first start after the update decides it once from Pen's advice (rule 5);
    /// a person's setting from then on, changed only by the local UI's `update_settings`. Never on on Windows.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub lan_connections: Option<bool>,
    /// Direct connections mode (off, tailnet or lan; Pen's op direct.set mode). Absent on settings written before it
    /// existed: [Self::lan_connections] then decides (on is lan, off is off). Set together with
    /// `lan_connections` ([Self::set_direct_mode]); a later `lan_connections` change from an older UI clears it, so the two
    /// never disagree. Never anything but off on Windows.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "DirectMode")]
    pub direct_mode: Option<DirectMode>,
    /// Provider CLIs and OpenCodex update on their own while this machine is idle (S2; GOAT 1
    /// updated runtimes for a person through `automaticServerUpdates`, settings.ts:1219, default
    /// on). An OpenCodex Child follows its Home's switch. Default true, so a settings.json written
    /// before reads true; an older build that rewrites the file drops it and it reads back true.
    #[serde(default = "default_true")]
    #[ts(as = "Option<bool>", optional)]
    pub automatic_runtime_updates: bool,
    /// This machine's GOAT 2 server updates on its own, on this build's channel, while idle (S3;
    /// v1 `automaticServerUpdates`, settings.ts:1219, default true). The desktop app updates
    /// itself. An OpenCodex Child follows its Home's switch.
    #[serde(default = "default_true")]
    #[ts(as = "Option<bool>", optional)]
    pub automatic_server_updates: bool,
    /// The daily time at which automatic updates stop waiting for running threads and stop them
    /// (#7237). None, the default, always waits. A person's setting.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::update_window::deserialize_file"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::AutomaticUpdateWindow")]
    pub automatic_update_window: Option<crate::AutomaticUpdateWindow>,
    /// Whether computer use is enabled on this host (default true; persisted in settings.json).
    /// When false, computer use requests fail closed without launching or touching desktop apps.
    /// Optional in TypeScript (`computerUseEnabled?: boolean`) so additive consumers stay
    /// source-compatible; the host always serializes it and older files decode it as true.
    #[serde(default = "default_true")]
    #[ts(as = "Option<bool>", optional)]
    pub computer_use_enabled: bool,
    /// Whether computer use may capture screen pixels (Part 90 G-01; default true). False keeps
    /// computer use to accessibility-tree observation and actions: screenshots and image capture
    /// are refused with `screen_capture_disabled` and no pixels reach the model. Left out of the
    /// JSON while true, so the default costs no settings bytes.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    #[ts(as = "Option<bool>", optional)]
    pub enable_computer_screen_capture: bool,
    /// Whether strict computer-use input guards (paste block, chat send confirmation, table-cell
    /// edit guard) are enforced on this host (opt-in, default false; persisted in settings.json).
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub cua_strict_input_guards: bool,
    /// Whether normal threads pause once via `request.ask` before externally visible sends, posts,
    /// purchases, deletions, or final submits not yet confirmed (default false = follow through).
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub final_confirm: bool,
    /// Whether agents start behind the Vault fence, where they cannot read GOAT's data folders or the
    /// Keychain. Off by default, and then nothing changes. Turning it on takes these away from a fenced
    /// agent: Git sign-ins that are only in the Keychain, Docker, Podman and tmux, changes to shell
    /// startup files and login items, and synthetic keyboard and pointer input. A session can then not
    /// be handed to the provider's own terminal UI. Sessions that GOAT cannot fence run as before, and
    /// GOAT goes on asking before it uses a saved secret for them. A person's setting, changed in this
    /// computer's window or on a paired phone. Left out of the JSON while off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub vault_fence_enabled: bool,
    /// Whether Google Workspace data is also checked against the AI account it goes to in chats that run
    /// in full access. Off by default: full access then never stops it, for a model, another chat or
    /// another machine. The other runtime modes always check. A person's setting, never an agent's. Left
    /// out of the JSON while off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub enforce_workspace_transfer_in_full_access: bool,
    /// Whether the composer offers a predicted next prompt after a run completes (default true;
    /// persisted in settings.json; the "composer prompt suggestions" switch). A person's setting:
    /// when on, the host asks a Claude session for its native suggestion and, for a run a person
    /// started that got none, asks the background text model with the run's last message and
    /// answer. Off stops both and clears every shown suggestion.
    #[serde(default = "default_true")]
    #[ts(as = "Option<bool>", optional)]
    pub prompt_suggestions: bool,
    /// Where a new thread, bot or terminal starts when a person opens one (#6216; persisted in
    /// settings.json): `"last"` (default: the machine that client last started new work on),
    /// `"hub"` (the fleet's Home machine) or a machine node id. A person's setting; clients resolve
    /// it and never start work on a Hub or pinned machine that cannot take it without asking.
    /// [crate::execution_machine].
    #[serde(
        default = "crate::execution_machine::default_execution_machine",
        with = "crate::execution_machine::setting"
    )]
    #[ts(as = "Option<String>", optional)]
    #[schemars(with = "String", length(min = 1, max = 256))]
    pub default_execution_machine: String,
    /// Whether agents may use browser tabs on this host (default true; persisted in settings.json;
    /// v1 `enableAgentBrowserAccess`, packages/v1/contracts/src/blockedBrowserHosts.ts:34). A
    /// person's setting: when false, every agent tab call is refused `browser_disabled` before
    /// anything reaches a browser. It governs agent use only; a person's own tabs and live view are
    /// unaffected.
    #[serde(default = "default_true")]
    #[ts(as = "Option<bool>", optional)]
    pub enable_agent_browser_access: bool,
    /// Hosts agent browser tabs may never reach, each blocking itself and its subdomains (v1 `blockedBrowserHosts`;
    /// [crate::blocked_browser_hosts]). A person's setting, enforced on every request in both the desktop and the
    /// headless browser egress guards. Read strictly: an entry that does not normalize, or more than 256, makes the
    /// settings file unreadable (agent browser access then stays off), never a silently shorter list.
    #[serde(
        default,
        deserialize_with = "crate::blocked_browser_hosts::deserialize"
    )]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub blocked_browser_hosts: Vec<String>,
    /// Where browser captures hide passwords, secrets and other sensitive content (default: everywhere except pages this
    /// computer serves to itself). A person's setting. A secret GOAT filled and the blocked hosts stay guarded in every
    /// mode. A value from a newer build screens every site.
    #[serde(
        default,
        deserialize_with = "crate::browser_capture_redaction::deserialize_lenient"
    )]
    #[ts(as = "Option<BrowserCaptureRedaction>", optional)]
    #[schemars(with = "BrowserCaptureRedaction")]
    pub browser_capture_redaction: BrowserCaptureRedaction,
    /// Whether the agent cursor overlay is shown during screen automation (default true).
    #[serde(default = "default_true")]
    #[ts(as = "Option<bool>", optional)]
    pub show_agent_cursor: bool,
    /// When the bot name badge is displayed beside the agent cursor (`minimal` or `always`).
    #[serde(default)]
    #[ts(as = "Option<CursorNameLabel>", optional)]
    pub cursor_name_label: CursorNameLabel,
    /// Whether the native window border highlight is shown around controlled windows (default true).
    #[serde(default = "default_true")]
    #[ts(as = "Option<bool>", optional)]
    pub cursor_window_border: bool,
    /// Whether the local memory layer is enabled on this host (default true).
    #[serde(default = "default_true")]
    #[ts(as = "Option<bool>", optional)]
    pub memory_enabled: bool,
    /// Whether multi-device memory sync over Pen is enabled on this host (default true).
    #[serde(default = "default_true")]
    #[ts(as = "Option<bool>", optional)]
    pub memory_sync_enabled: bool,
    /// Retention policy for daily episodic memory shards (default `90d`).
    #[serde(default)]
    #[ts(as = "Option<MemoryEpisodicRetention>", optional)]
    pub memory_episodic_retention: MemoryEpisodicRetention,
    /// Whether scheduled background memory dreaming consolidation is enabled (default true).
    #[serde(default = "default_true")]
    #[ts(as = "Option<bool>", optional)]
    pub memory_dream_enabled: bool,
    /// Whether memory dreaming proposals affecting L1 require user approval (default false;
    /// dreaming auto-applies L1 changes unless the person explicitly opts in to manual review).
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub memory_dream_require_l1_approval: bool,
    /// Model selection policy for Agentic Memory Dreaming (default `Auto`).
    #[serde(default)]
    #[ts(as = "Option<MemoryDreamModelConfig>", optional)]
    pub memory_dream_model: MemoryDreamModelConfig,
    /// Provider instance IDs / opt-out rules (`!<id>`, `!*`) for Tier 1 / Tier 2 LLM dreaming
    /// consolidation (default empty = connected authenticated ready providers authorized by default).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub memory_dream_authorized_providers: Vec<String>,
    /// Whether local semantic memory embeddings are enabled on this host (default true).
    #[serde(default = "default_true")]
    #[ts(as = "Option<bool>", optional)]
    pub memory_semantic_enabled: bool,
    /// Interval in milliseconds for automatic background Git upstream fetch (v1
    /// `automaticGitFetchInterval`, `packages/contracts/src/settings.ts:1280-1284` @ `9a305e95e5b`).
    /// Default 30_000 ms (30 s); 0 disables background upstream fetch; capped at 86_400_000 ms.
    #[serde(
        default = "default_automatic_git_fetch_interval",
        with = "automatic_git_fetch_interval"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(max = 86_400_000))]
    pub automatic_git_fetch_interval: u32,
    /// Auto-settle a thread once its linked pull request merges (v1 `sidebarAutoSettleOnMerge`,
    /// `packages/contracts/src/settings.ts:1277` @ `064e2b2814d`). Default true.
    #[serde(default = "default_true")]
    #[ts(as = "Option<bool>", optional)]
    pub sidebar_auto_settle_on_merge: bool,
    /// Keep threads with a linked pull request out of inactivity auto-settlement (v1
    /// `sidebarAutoSettleKeepPullRequests`, `packages/contracts/src/settings.ts:1274` @
    /// `064e2b2814d`). Default false.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub sidebar_auto_settle_keep_pull_requests: bool,
    /// Opt-in flag permitting Tailscale tailnet addresses (`100.64.0.0/10`, `*.ts.net`) for the
    /// optional secondary CLI proxy. Managed relays always keep `allowProxy: false`. Default false.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub tailscale_proxy_routing: bool,
    /// Whether the optional secondary CLI proxy is enabled on this host. Strictly isolated from
    /// OpenCodex, which remains primary and never receives CLI proxy env vars. Default false.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub cli_proxy_enabled: bool,
    /// Optional loopback or Tailscale endpoint URL for the secondary CLI proxy. Default None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cli_proxy_endpoint: Option<String>,
    /// Provider instance ids in the order the person put them in Settings > Providers
    /// (goat-si/goat#4257); the model picker's provider rail follows the same order. An instance
    /// not listed (a new one) comes after the listed ones in the built-in order; a listed id the
    /// host no longer reports is skipped. Default empty (the built-in order). A person's setting:
    /// only the local UI's `update_settings` changes it. `update_settings` takes at most
    /// [MAX_PROVIDER_ORDER] distinct instance ids ([provider_order::clean]).
    #[serde(default)]
    #[ts(as = "Option<Vec<String>>", optional)]
    #[schemars(length(max = 128))]
    pub provider_order: Vec<String>,
    /// Models the person starred in the model picker (goat-si/goat#6330; v1 `favorites`), in the
    /// order they were starred, each listed once, at most [MAX_MODEL_FAVORITES]. A person's setting,
    /// changed only by `update_settings.setModelFavorites` (a paired phone may send it with
    /// `settings:write`). Left out while empty (the boot settings frame's wire budget); a host that
    /// keeps stars says so with the phone capability `model_favorites`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<ModelFavorite>>", optional)]
    #[schemars(length(max = 256))]
    pub model_favorites: Vec<ModelFavorite>,
    /// How far people on other machines and paired phones reach this machine's live surfaces
    /// (devices, desktop, browser: `off`, `view` or `control`; default `control` each, owner
    /// 2026-12-09 opt-out). A person's setting: agents never change it ([crate::live_access]).
    #[serde(default)]
    #[ts(as = "Option<crate::RemoteLiveAccess>", optional)]
    pub remote_live_access: crate::RemoteLiveAccess,
    /// Policy for watched pull request events.
    #[serde(default)]
    #[ts(as = "Option<PullRequestWatchPolicy>", optional)]
    pub pull_request_watch_policy: PullRequestWatchPolicy,
    /// This settings feed's host accepts pullRequestWatchPolicy updates; never inferred for old peers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub pull_request_watch_policy_supported: bool,
    /// Host-owned cross-surface notification policy (quiet hours, turn completion, away/hold timing).
    #[serde(default)]
    #[ts(as = "Option<crate::HostNotificationSettings>", optional)]
    pub notifications: crate::HostNotificationSettings,
    /// Host-owned Proactive Bot activity memory, morning briefing, and contextual nudge settings.
    #[serde(default)]
    #[ts(as = "Option<crate::ProactiveBotSettings>", optional)]
    pub proactive_bot: crate::ProactiveBotSettings,
    /// Allowlist of model provider instance IDs, driver kinds, or ACP agent IDs permitted on this
    /// host (empty = all configured providers allowed). Person-only (`SETTINGS_ACCESS` / [crate::CONTROL_REGISTRY]).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::allowed_model_providers::deserialize"
    )]
    #[ts(as = "Option<Vec<String>>", optional)]
    #[schemars(length(max = 128))]
    pub allowed_model_providers: Vec<String>,
    /// The account (provider instance id) each driver uses when a new session names none. A person's setting.
    /// This and the account settings below are left out of the JSON at their defaults.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "crate::account_settings::defaults_file"
    )]
    #[ts(as = "Option<BTreeMap<String, String>>", optional)]
    pub driver_default_accounts: BTreeMap<String, String>,
    /// Per driver, the order its other accounts are tried in when the default cannot take work.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "crate::account_settings::lists_file"
    )]
    #[ts(as = "Option<BTreeMap<String, Vec<String>>>", optional)]
    pub provider_account_order: BTreeMap<String, Vec<String>>,
    /// Per driver, the accounts a person paused: never chosen for a session that names no account.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "crate::account_settings::lists_file"
    )]
    #[ts(as = "Option<BTreeMap<String, Vec<String>>>", optional)]
    pub paused_accounts: BTreeMap<String, Vec<String>>,
    /// Let new work that names no account pass over accounts whose limits are used up. Off, it stops at the first
    /// of them and is refused until the limit ends; signed-out and paused accounts are passed over either way.
    /// Default true (owner 2026-12-23).
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    #[ts(as = "Option<bool>", optional)]
    pub automatic_account_switching: bool,
    /// Never choose an account that signs in with an API key in place of a closed one, since it bills per
    /// use. Default true.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    #[ts(as = "Option<bool>", optional)]
    pub exclude_api_keys_from_auto_switch: bool,
    /// Let Codex go on with paid credits after the plan's own limits are used up. Default false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub codex_allow_extra_credits: bool,
    /// What running sessions do when a person switches their driver's account; absent while not chosen, which
    /// means restart ([Self::effective_running_session_switch_policy]).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::account_settings::policy_file"
    )]
    #[ts(optional)]
    pub running_session_switch_policy: Option<crate::RunningSessionSwitchPolicy>,
    /// Let GOAT read Claude usage with the account's own sign-in when a person asks for it. Default false.
    #[serde(
        default,
        rename = "claudeOAuthUsageChecks",
        skip_serializing_if = "std::ops::Not::not"
    )]
    #[ts(as = "Option<bool>", optional)]
    pub claude_oauth_usage_checks: bool,
    /// The https address senders on the internet use to reach this host's webhooks, shown in webhook addresses
    /// ([crate::public_webhook_base_url]). None: not set. A person's setting; the host never connects to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub public_webhook_base_url: Option<String>,
}

impl Default for HostSettings {
    fn default() -> Self {
        Self {
            goat_bot_alerts: default_goat_bot_alerts(),
            new_worktrees_start_from_origin: true,
            text_generation_model_selection: default_text_generation_model_selection(),
            pull_request_watch_policy: Default::default(),
            pull_request_watch_policy_supported: false,
            source_control_writing_style: Default::default(),
            github_account_choices: BTreeMap::new(),
            source_control_custom_instructions: String::new(),
            follow_change_request_templates: true,
            thread_title_instructions: String::new(),
            disabled_global_skills: Vec::new(),
            agent_tool_listing: AgentToolListing::default(),
            enable_agent_theme_writes: false,
            mcp_lazy_start_servers: Vec::new(),
            mcp_eager_servers: Vec::new(),
            disabled_built_in_skills: Vec::new(),
            mcp_servers: BTreeMap::new(),
            storage_cleanup: Default::default(),
            worktree_cleanup: None,
            snooze_presets: crate::snooze::default_snooze_presets(),
            snooze_limited_threads: false,
            auto_resume_limited_threads: false,
            keep_awake_while_agents_work: true,
            keep_awake_display: false,
            artifact_storage_limit_gib: default_artifact_storage_limit_gib(),
            project_server_idle_minutes: crate::PROJECT_SERVER_DEFAULT_IDLE_MINUTES,
            project_server_max_per_project: crate::PROJECT_SERVER_DEFAULT_MAX_PER_PROJECT,
            project_server_max_global: crate::PROJECT_SERVER_DEFAULT_MAX_GLOBAL,
            project_server_memory_cap_mib: crate::PROJECT_SERVER_DEFAULT_MEMORY_CAP_MIB,
            hub_standby_replication: false,
            hub_standby_machines: Vec::new(),
            lan_connections: None,
            public_webhook_base_url: None,
            direct_mode: None,
            automatic_runtime_updates: true,
            automatic_server_updates: true,
            automatic_update_window: None,
            computer_use_enabled: true,
            enable_computer_screen_capture: true,
            cua_strict_input_guards: false,
            final_confirm: false,
            vault_fence_enabled: false,
            enforce_workspace_transfer_in_full_access: false,
            prompt_suggestions: true,
            default_execution_machine: crate::execution_machine::default_execution_machine(),
            enable_agent_browser_access: true,
            blocked_browser_hosts: Vec::new(),
            browser_capture_redaction: BrowserCaptureRedaction::SkipLocalhost,
            show_agent_cursor: true,
            cursor_name_label: CursorNameLabel::Minimal,
            cursor_window_border: true,
            memory_enabled: true,
            memory_sync_enabled: true,
            memory_episodic_retention: MemoryEpisodicRetention::Days90,
            memory_dream_enabled: true,
            memory_dream_require_l1_approval: false,
            memory_dream_model: MemoryDreamModelConfig::default(),
            memory_dream_authorized_providers: Vec::new(),
            memory_semantic_enabled: true,
            automatic_git_fetch_interval: DEFAULT_AUTOMATIC_GIT_FETCH_INTERVAL_MS,
            sidebar_auto_settle_on_merge: true,
            sidebar_auto_settle_keep_pull_requests: false,
            tailscale_proxy_routing: false,
            cli_proxy_enabled: false,
            cli_proxy_endpoint: None,
            provider_order: Vec::new(),
            model_favorites: Vec::new(),
            remote_live_access: crate::RemoteLiveAccess::default(),
            notifications: crate::HostNotificationSettings::default(),
            proactive_bot: crate::ProactiveBotSettings::default(),
            allowed_model_providers: Vec::new(),
            driver_default_accounts: BTreeMap::new(),
            provider_account_order: BTreeMap::new(),
            paused_accounts: BTreeMap::new(),
            automatic_account_switching: true,
            exclude_api_keys_from_auto_switch: true,
            codex_allow_extra_credits: false,
            running_session_switch_policy: None,
            claude_oauth_usage_checks: false,
        }
    }
}

/// `<dataDir>/settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostSettingsFile {
    /// Always [HOST_SETTINGS_FILE_VERSION]; any other value is refused, so a build never rewrites
    /// a newer file it cannot fully read.
    #[serde(with = "host_settings_file_version")]
    #[ts(type = "1")]
    #[schemars(with = "u32", extend("const" = 1))]
    pub version: u32,
    #[serde(deserialize_with = "read_file_settings")]
    pub settings: HostSettings,
}
