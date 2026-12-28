//! Host settings a person changes from the UI (docs/structure/71 I-2), kept in
//! `<dataDir>/settings.json` as [HostSettingsFile].

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::attention::GoatBotAlerts;
use crate::browser_capture_redaction::BrowserCaptureRedaction;
use crate::memory::{MemoryDreamModelConfig, MemoryEpisodicRetention};
use crate::model::{ModelSelection, ProviderOptionSelection, ProviderOptionSelectionValue};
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

/// One starred model of the model picker (v1 `ModelFavorite`, packages/contracts/src/settings.ts:242).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelFavorite {
    /// Provider instance id (v1 `ProviderInstanceId` slug: a letter, then letters, digits, `_` or
    /// `-`, at most 64 characters).
    #[schemars(length(min = 1, max = 64))]
    pub provider: String,
    /// The provider's model id: trimmed, non-empty, no control characters, at most
    /// [MAX_MODEL_FAVORITE_MODEL_CHARS] characters.
    #[schemars(length(min = 1, max = 256))]
    pub model: String,
}

/// One star (`favorite: true`) or unstar (`false`) in `update_settings.setModelFavorites` (v1
/// `setModelFavorites`, packages/shared/src/serverSettings.ts:416-431): a star adds the model at the
/// end unless it is already listed, an unstar removes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelFavoriteChange {
    /// See [ModelFavorite::provider].
    #[schemars(length(min = 1, max = 64))]
    pub provider: String,
    /// See [ModelFavorite::model].
    #[schemars(length(min = 1, max = 256))]
    pub model: String,
    /// Whether the model is starred after this change.
    pub favorite: bool,
}

/// When the bot name badge is shown beside the agent cursor.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CursorNameLabel {
    /// Show the name badge only when multiple bots are active or waiting for user input.
    #[default]
    Minimal,
    /// Always show the name badge beside the agent cursor.
    Always,
}

/// Source-control writing style (v1 settings.ts:887-902).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceControlWritingStyle {
    #[default]
    RepoConventions,
    ConventionalCommits,
    Custom,
}

/// What a watched pull request event does to its thread (v1 settings.ts:907-948).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestWatchWakeMode {
    #[default]
    React,
    KeepAsContext,
    Ignore,
}

/// Per-event watch policy. Defaults preserve the existing watch behavior.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestWatchPolicy {
    #[serde(default)]
    pub checks_failed: PullRequestWatchWakeMode,
    #[serde(default)]
    pub checks_passed: PullRequestWatchWakeMode,
    #[serde(default)]
    pub human_remarks: PullRequestWatchWakeMode,
    #[serde(default = "watch_ignore")]
    pub bot_remarks: PullRequestWatchWakeMode,
    #[serde(default, deserialize_with = "watch_bot_logins")]
    #[schemars(length(max = 100))]
    pub allowed_bot_logins: Vec<String>,
    #[serde(default)]
    pub conflicts: PullRequestWatchWakeMode,
    #[serde(default = "watch_idle_default", deserialize_with = "watch_idle")]
    #[schemars(range(min = 1, max = 90))]
    pub conflict_max_idle_days: Option<u8>,
}
fn watch_ignore() -> PullRequestWatchWakeMode {
    PullRequestWatchWakeMode::Ignore
}
fn watch_idle_default() -> Option<u8> {
    Some(3)
}
fn watch_idle<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u8>, D::Error> {
    let value = Option::<u8>::deserialize(d)?;
    if value.is_some_and(|n| !(1..=90).contains(&n)) {
        return Err(serde::de::Error::custom(
            "watch idle days must be between 1 and 90",
        ));
    }
    Ok(value)
}
fn watch_bot_logins<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let values = Vec::<String>::deserialize(d)?;
    if values.len() > 100
        || values
            .iter()
            .any(|v| v.trim().is_empty() || v.trim().len() > 100 || v.chars().any(char::is_control))
    {
        return Err(serde::de::Error::custom("invalid watch bot allowlist"));
    }
    Ok(values.into_iter().map(|v| v.trim().to_owned()).collect())
}
impl Default for PullRequestWatchPolicy {
    fn default() -> Self {
        Self {
            checks_failed: PullRequestWatchWakeMode::React,
            checks_passed: PullRequestWatchWakeMode::React,
            human_remarks: PullRequestWatchWakeMode::React,
            bot_remarks: PullRequestWatchWakeMode::Ignore,
            allowed_bot_logins: Vec::new(),
            conflicts: PullRequestWatchWakeMode::React,
            conflict_max_idle_days: Some(3),
        }
    }
}

/// Connections on this network as `host_status` shows them (docs/design/pen-lan-off.md). Present only on a host
/// that drives Pen's switch; the UI shows the switch only then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LanConnectionsStatus {
    /// Pen listens on this network now (the setting, or an open Add a machine dialog).
    pub enabled: bool,
    /// The person's setting (`HostSettings.lanConnections`); absent until the first start after the update decides it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub setting: Option<bool>,
    /// The person's direct connections mode ([HostSettings::direct_mode_setting]): off, tailnet or lan; absent while
    /// undecided, off on Windows. `setting` is true exactly when this is lan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mode: Option<DirectMode>,
    /// True while an Add a machine dialog holds connections open (rule 4 B), whatever the setting says.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub leased: bool,
    /// Why it matters that the setting is on: `relayless` while this machine has no usable relay and other machines
    /// or phones reach it directly, so turning it off would disconnect them. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    /// True on Windows: relay only, the switch cannot turn on (rule 3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub relay_only: bool,
    /// Pen's listener state: "off", "failed" or its address; absent before Pen answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub direct: Option<String>,
    /// Why the listener failed, when `direct` is "failed".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub direct_error: Option<String>,
}

/// How other machines and phones may reach this one directly (Pen's op direct.set mode, contract "Direct listener"
/// v1.16): `off` is relay only; `tailnet` listens on this machine's Tailscale addresses only (no wildcard listener, no
/// LAN discovery, so no Local Network prompt); `lan` listens on every interface with LAN discovery, Tailscale included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DirectMode {
    Off,
    Tailnet,
    Lan,
}

impl DirectMode {
    /// The wire text: "off", "tailnet" or "lan".
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Tailnet => "tailnet",
            Self::Lan => "lan",
        }
    }

    /// The wire text read back; None for anything else (a newer mode reads as unknown).
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "tailnet" => Some(Self::Tailnet),
            "lan" => Some(Self::Lan),
            _ => None,
        }
    }

    /// The v1.12 switch's mode: on is lan, off (or a payload without it) is off.
    pub fn from_lan(on: bool) -> Self {
        if on { Self::Lan } else { Self::Off }
    }
}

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

/// The apps a person adds to, or takes out of, the list of apps agents may not see or use on phones.
/// Bundle or package identifiers in lowercase. Only a person changes it (`SETTINGS_ACCESS`
/// `protectedPhoneApps`); it is no part of any settings patch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhoneProtectedApps {
    /// Always protected, also while `blockSensitiveApps` is off.
    #[serde(default)]
    pub added: BTreeSet<String>,
    /// Built-in sensitive apps the person allows while `blockSensitiveApps` is on. Password
    /// managers, authenticators, wallets and sign-in prompts of the system can not be allowed. A
    /// device driven by the native iPhone helper keeps the helper's own whole list.
    #[serde(default)]
    pub excluded: BTreeSet<String>,
}

impl PhoneProtectedApps {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.excluded.is_empty()
    }
}

/// Policy settings for mobile and physical device automation (`Settings -> Devices`). Every guard
/// here is opt-in and defaults to `false`, so agent device control works hands-free by default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSettings {
    /// Opt-in guard that blocks sensitive banking, wallet, and password apps during device
    /// automation (default `false`).
    #[serde(default)]
    pub block_sensitive_apps: bool,
    /// Opt-in privacy curtain on Android `FLAG_SECURE` screens during Phone Use (default `false`).
    #[serde(default)]
    pub phone_secure_screen_curtain: bool,
    /// The person's own changes to the list of protected apps. Absent while there are none.
    #[serde(default, skip_serializing_if = "PhoneProtectedApps::is_empty")]
    #[ts(as = "Option<PhoneProtectedApps>", optional)]
    pub protected_apps: PhoneProtectedApps,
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

fn default_goat_bot_alerts() -> GoatBotAlerts {
    GoatBotAlerts::NeedsYou
}

fn default_true() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

fn default_artifact_storage_limit_gib() -> u32 {
    crate::ARTIFACT_DEFAULT_STORAGE_LIMIT_GIB
}

fn is_default_artifact_storage_limit(gib: &u32) -> bool {
    *gib == crate::ARTIFACT_DEFAULT_STORAGE_LIMIT_GIB
}

fn artifact_storage_limit_gib<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let gib = u32::deserialize(d)?;
    if (1..=crate::ARTIFACT_MAX_STORAGE_LIMIT_GIB).contains(&gib) {
        Ok(gib)
    } else {
        Err(serde::de::Error::custom(
            "the artifact storage limit is 1 to 1024 GiB",
        ))
    }
}

/// [artifact_storage_limit_gib] for a present key of `update_settings`.
pub(crate) fn present_artifact_storage_limit_gib<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<u32>, D::Error> {
    artifact_storage_limit_gib(d).map(Some)
}

/// The limits of project servers ([crate::ProjectServer]), each a whole number in its range.
pub(crate) mod project_server_limits {
    use serde::{Deserialize, Deserializer, de::Error};

    macro_rules! limit {
        ($read:ident, $default:ident, $is_default:ident, $present:ident, $range:expr, $value:expr) => {
            pub fn $default() -> u32 {
                $value
            }
            pub fn $is_default(value: &u32) -> bool {
                *value == $value
            }
            pub fn $read<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
                let value = u32::deserialize(d)?;
                match $range.contains(&value) {
                    true => Ok(value),
                    false => Err(D::Error::custom("a project server limit is out of range")),
                }
            }
            /// For a present key of `update_settings`.
            pub fn $present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
                $read(d).map(Some)
            }
        };
    }
    limit!(
        idle_minutes,
        default_idle_minutes,
        is_default_idle_minutes,
        present_idle_minutes,
        1..=1440,
        crate::PROJECT_SERVER_DEFAULT_IDLE_MINUTES
    );
    limit!(
        max_per_project,
        default_max_per_project,
        is_default_max_per_project,
        present_max_per_project,
        1..=6,
        crate::PROJECT_SERVER_DEFAULT_MAX_PER_PROJECT
    );
    limit!(
        max_global,
        default_max_global,
        is_default_max_global,
        present_max_global,
        1..=16,
        crate::PROJECT_SERVER_DEFAULT_MAX_GLOBAL
    );
    limit!(
        memory_cap_mib,
        default_memory_cap_mib,
        is_default_memory_cap_mib,
        present_memory_cap_mib,
        256..=6144,
        crate::PROJECT_SERVER_DEFAULT_MEMORY_CAP_MIB
    );
}

fn default_automatic_git_fetch_interval() -> u32 {
    DEFAULT_AUTOMATIC_GIT_FETCH_INTERVAL_MS
}

pub(crate) mod automatic_git_fetch_interval {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    pub(crate) fn clean(v: u32) -> Result<u32, &'static str> {
        if v > super::MAX_AUTOMATIC_GIT_FETCH_INTERVAL_MS {
            return Err("automatic git fetch interval exceeds 24 hours");
        }
        Ok(v)
    }

    pub fn serialize<S: Serializer>(v: &u32, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u32(clean(*v).map_err(ser::Error::custom)?)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        clean(u32::deserialize(d)?).map_err(de::Error::custom)
    }

    /// For an optional update field: absent stays absent, null is refused.
    pub fn deserialize_present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
        deserialize(d).map(Some)
    }
}

/// v1's default background model (settings.ts:1317-1330, model.ts:134,137 @916b5ccc1b2).
pub fn default_text_generation_model_selection() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-6-luna".into(),
        options: Some(vec![ProviderOptionSelection {
            id: "reasoningEffort".into(),
            value: ProviderOptionSelectionValue::Text("low".into()),
        }]),
    }
}

pub(crate) mod source_control_instructions {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &str, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(value.trim_matches(crate::serde_util::is_ecmascript_whitespace))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
        Ok(String::deserialize(deserializer)?
            .trim_matches(crate::serde_util::is_ecmascript_whitespace)
            .to_owned())
    }
    pub fn deserialize_present<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<String>, D::Error> {
        deserialize(deserializer).map(Some)
    }
}

pub(crate) mod title_instructions {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    /// Trims like v1 TrimmedString and applies the GOAT 2 bound.
    pub(crate) fn clean(v: &str) -> Result<String, &'static str> {
        let t = v.trim_matches(crate::serde_util::is_ecmascript_whitespace);
        if t.encode_utf16().count() > super::THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 {
            return Err("thread title instructions are too long");
        }
        Ok(t.to_owned())
    }
    pub fn serialize<S: Serializer>(v: &str, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&clean(v).map_err(ser::Error::custom)?)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        clean(&String::deserialize(d)?).map_err(de::Error::custom)
    }
    /// For an optional update field: absent stays absent, null is refused.
    pub fn deserialize_present<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<String>, D::Error> {
        deserialize(d).map(Some)
    }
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

// File-only compatibility for v1's null override. Decode through a typed struct so duplicate
// known fields still fail rather than being silently collapsed by an intermediate JSON map.
fn read_file_settings<'de, D: serde::Deserializer<'de>>(d: D) -> Result<HostSettings, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct FileSettings {
        #[serde(default = "default_goat_bot_alerts")]
        goat_bot_alerts: GoatBotAlerts,
        #[serde(default = "default_true")]
        new_worktrees_start_from_origin: bool,
        #[serde(default = "default_text_generation_model_selection")]
        text_generation_model_selection: ModelSelection,
        #[serde(default)]
        source_control_writing_style: SourceControlWritingStyle,
        #[serde(default)]
        github_account_choices: BTreeMap<String, String>,
        #[serde(default, deserialize_with = "source_control_instructions::deserialize")]
        source_control_custom_instructions: String,
        #[serde(default = "default_true")]
        follow_change_request_templates: bool,
        #[serde(default, deserialize_with = "title_instructions::deserialize")]
        thread_title_instructions: String,
        #[serde(default)]
        disabled_global_skills: Vec<String>,
        #[serde(default)]
        agent_tool_listing: AgentToolListing,
        #[serde(default)]
        enable_agent_theme_writes: bool,
        #[serde(default)]
        mcp_lazy_start_servers: Vec<String>,
        #[serde(default)]
        mcp_eager_servers: Vec<String>,
        #[serde(default)]
        disabled_built_in_skills: Vec<String>,
        #[serde(default)]
        mcp_servers: BTreeMap<String, McpServerConfig>,
        #[serde(default)]
        storage_cleanup: crate::storage_cleanup::StorageCleanupSettings,
        #[serde(default)]
        worktree_cleanup: Option<crate::storage_cleanup::WorktreeCleanup>,
        #[serde(
            default = "crate::snooze::default_snooze_presets",
            deserialize_with = "crate::snooze::list::deserialize"
        )]
        snooze_presets: Vec<crate::SnoozePreset>,
        #[serde(default)]
        snooze_limited_threads: bool,
        #[serde(default)]
        auto_resume_limited_threads: bool,
        #[serde(default = "default_true")]
        keep_awake_while_agents_work: bool,
        #[serde(default)]
        keep_awake_display: bool,
        #[serde(
            rename = "artifactStorageLimitGiB",
            default = "default_artifact_storage_limit_gib",
            deserialize_with = "artifact_storage_limit_gib"
        )]
        artifact_storage_limit_gib: u32,
        #[serde(
            default = "project_server_limits::default_idle_minutes",
            deserialize_with = "project_server_limits::idle_minutes"
        )]
        project_server_idle_minutes: u32,
        #[serde(
            default = "project_server_limits::default_max_per_project",
            deserialize_with = "project_server_limits::max_per_project"
        )]
        project_server_max_per_project: u32,
        #[serde(
            default = "project_server_limits::default_max_global",
            deserialize_with = "project_server_limits::max_global"
        )]
        project_server_max_global: u32,
        #[serde(
            rename = "projectServerMemoryCapMiB",
            default = "project_server_limits::default_memory_cap_mib",
            deserialize_with = "project_server_limits::memory_cap_mib"
        )]
        project_server_memory_cap_mib: u32,
        #[serde(default)]
        hub_standby_replication: bool,
        #[serde(default, deserialize_with = "hub_standby_machines::deserialize_file")]
        hub_standby_machines: Vec<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        lan_connections: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        direct_mode: Option<DirectMode>,
        /// Retired with the Go Pen node: read from an older settings.json and dropped at the next write.
        #[serde(default, rename = "penImpl")]
        _pen_impl: Option<serde::de::IgnoredAny>,
        #[serde(default = "default_true")]
        automatic_runtime_updates: bool,
        #[serde(default = "default_true")]
        automatic_server_updates: bool,
        #[serde(default, deserialize_with = "crate::update_window::deserialize_file")]
        automatic_update_window: Option<crate::AutomaticUpdateWindow>,
        #[serde(default = "default_true")]
        computer_use_enabled: bool,
        #[serde(default = "default_true")]
        enable_computer_screen_capture: bool,
        #[serde(default)]
        cua_strict_input_guards: bool,
        #[serde(default)]
        final_confirm: bool,
        #[serde(default)]
        vault_fence_enabled: bool,
        #[serde(default)]
        enforce_workspace_transfer_in_full_access: bool,
        #[serde(default = "default_true")]
        prompt_suggestions: bool,
        #[serde(
            default = "crate::execution_machine::default_execution_machine",
            deserialize_with = "crate::execution_machine::setting::deserialize_lenient"
        )]
        default_execution_machine: String,
        #[serde(default = "default_true")]
        enable_agent_browser_access: bool,
        #[serde(
            default,
            deserialize_with = "crate::blocked_browser_hosts::deserialize"
        )]
        blocked_browser_hosts: Vec<String>,
        #[serde(
            default,
            deserialize_with = "crate::browser_capture_redaction::deserialize_lenient"
        )]
        browser_capture_redaction: BrowserCaptureRedaction,
        #[serde(default = "default_true")]
        show_agent_cursor: bool,
        #[serde(default)]
        cursor_name_label: CursorNameLabel,
        #[serde(default = "default_true")]
        cursor_window_border: bool,
        #[serde(default = "default_true")]
        memory_enabled: bool,
        #[serde(default = "default_true")]
        memory_sync_enabled: bool,
        #[serde(default)]
        memory_episodic_retention: MemoryEpisodicRetention,
        #[serde(default = "default_true")]
        memory_dream_enabled: bool,
        #[serde(default)]
        memory_dream_require_l1_approval: bool,
        #[serde(default)]
        memory_dream_model: MemoryDreamModelConfig,
        #[serde(
            default,
            deserialize_with = "dream_authorized_providers::deserialize_file"
        )]
        memory_dream_authorized_providers: Vec<String>,
        #[serde(default = "default_true")]
        memory_semantic_enabled: bool,
        #[serde(
            default = "default_automatic_git_fetch_interval",
            deserialize_with = "automatic_git_fetch_interval::deserialize"
        )]
        automatic_git_fetch_interval: u32,
        #[serde(default = "default_true")]
        sidebar_auto_settle_on_merge: bool,
        #[serde(default)]
        sidebar_auto_settle_keep_pull_requests: bool,
        #[serde(default)]
        tailscale_proxy_routing: bool,
        #[serde(default)]
        cli_proxy_enabled: bool,
        #[serde(default)]
        cli_proxy_endpoint: Option<String>,
        #[serde(default, deserialize_with = "provider_order::deserialize_file")]
        provider_order: Vec<String>,
        #[serde(default, deserialize_with = "model_favorites::deserialize_file")]
        model_favorites: Vec<ModelFavorite>,
        #[serde(default)]
        remote_live_access: crate::RemoteLiveAccess,
        #[serde(default)]
        pull_request_watch_policy: PullRequestWatchPolicy,
        #[serde(default)]
        notifications: crate::HostNotificationSettings,
        #[serde(default)]
        proactive_bot: crate::ProactiveBotSettings,
        #[serde(
            default,
            deserialize_with = "crate::allowed_model_providers::deserialize"
        )]
        allowed_model_providers: Vec<String>,
        #[serde(default, deserialize_with = "crate::account_settings::defaults_file")]
        driver_default_accounts: BTreeMap<String, String>,
        #[serde(default, deserialize_with = "crate::account_settings::lists_file")]
        provider_account_order: BTreeMap<String, Vec<String>>,
        #[serde(default, deserialize_with = "crate::account_settings::lists_file")]
        paused_accounts: BTreeMap<String, Vec<String>>,
        #[serde(default = "default_true")]
        automatic_account_switching: bool,
        #[serde(default = "default_true")]
        exclude_api_keys_from_auto_switch: bool,
        #[serde(default)]
        codex_allow_extra_credits: bool,
        #[serde(default, deserialize_with = "crate::account_settings::policy_file")]
        running_session_switch_policy: Option<crate::RunningSessionSwitchPolicy>,
        #[serde(default, rename = "claudeOAuthUsageChecks")]
        claude_oauth_usage_checks: bool,
        #[serde(
            default,
            deserialize_with = "crate::public_webhook_base_url::deserialize_file"
        )]
        public_webhook_base_url: Option<String>,
    }
    let f = FileSettings::deserialize(d)?;
    Ok(HostSettings {
        goat_bot_alerts: f.goat_bot_alerts,
        new_worktrees_start_from_origin: f.new_worktrees_start_from_origin,
        text_generation_model_selection: f.text_generation_model_selection,
        pull_request_watch_policy: f.pull_request_watch_policy,
        pull_request_watch_policy_supported: false,
        source_control_writing_style: f.source_control_writing_style,
        github_account_choices: f.github_account_choices,
        source_control_custom_instructions: f.source_control_custom_instructions,
        follow_change_request_templates: f.follow_change_request_templates,
        thread_title_instructions: f.thread_title_instructions,
        disabled_global_skills: f.disabled_global_skills,
        agent_tool_listing: f.agent_tool_listing,
        enable_agent_theme_writes: f.enable_agent_theme_writes,
        mcp_lazy_start_servers: f.mcp_lazy_start_servers,
        mcp_eager_servers: f.mcp_eager_servers,
        disabled_built_in_skills: f.disabled_built_in_skills,
        mcp_servers: f.mcp_servers,
        storage_cleanup: f.storage_cleanup,
        worktree_cleanup: f.worktree_cleanup,
        snooze_presets: f.snooze_presets,
        snooze_limited_threads: f.snooze_limited_threads,
        auto_resume_limited_threads: f.auto_resume_limited_threads,
        keep_awake_while_agents_work: f.keep_awake_while_agents_work,
        keep_awake_display: f.keep_awake_display,
        artifact_storage_limit_gib: f.artifact_storage_limit_gib,
        project_server_idle_minutes: f.project_server_idle_minutes,
        project_server_max_per_project: f.project_server_max_per_project,
        project_server_max_global: f.project_server_max_global,
        project_server_memory_cap_mib: f.project_server_memory_cap_mib,
        hub_standby_replication: f.hub_standby_replication,
        hub_standby_machines: f.hub_standby_machines,
        lan_connections: f.lan_connections,
        direct_mode: f.direct_mode,
        automatic_runtime_updates: f.automatic_runtime_updates,
        automatic_server_updates: f.automatic_server_updates,
        automatic_update_window: f.automatic_update_window,
        computer_use_enabled: f.computer_use_enabled,
        enable_computer_screen_capture: f.enable_computer_screen_capture,
        cua_strict_input_guards: f.cua_strict_input_guards,
        final_confirm: f.final_confirm,
        vault_fence_enabled: f.vault_fence_enabled,
        enforce_workspace_transfer_in_full_access: f.enforce_workspace_transfer_in_full_access,
        prompt_suggestions: f.prompt_suggestions,
        default_execution_machine: f.default_execution_machine,
        enable_agent_browser_access: f.enable_agent_browser_access,
        blocked_browser_hosts: f.blocked_browser_hosts,
        browser_capture_redaction: f.browser_capture_redaction,
        show_agent_cursor: f.show_agent_cursor,
        cursor_name_label: f.cursor_name_label,
        cursor_window_border: f.cursor_window_border,
        memory_enabled: f.memory_enabled,
        memory_sync_enabled: f.memory_sync_enabled,
        memory_episodic_retention: f.memory_episodic_retention,
        memory_dream_enabled: f.memory_dream_enabled,
        memory_dream_require_l1_approval: f.memory_dream_require_l1_approval,
        memory_dream_model: f.memory_dream_model,
        memory_dream_authorized_providers: f.memory_dream_authorized_providers,
        memory_semantic_enabled: f.memory_semantic_enabled,
        automatic_git_fetch_interval: f.automatic_git_fetch_interval,
        sidebar_auto_settle_on_merge: f.sidebar_auto_settle_on_merge,
        sidebar_auto_settle_keep_pull_requests: f.sidebar_auto_settle_keep_pull_requests,
        tailscale_proxy_routing: f.tailscale_proxy_routing,
        cli_proxy_enabled: f.cli_proxy_enabled,
        cli_proxy_endpoint: f.cli_proxy_endpoint,
        provider_order: f.provider_order,
        model_favorites: f.model_favorites,
        remote_live_access: f.remote_live_access,
        notifications: f.notifications.loaded(),
        proactive_bot: f.proactive_bot.normalized(),
        allowed_model_providers: f.allowed_model_providers,
        driver_default_accounts: f.driver_default_accounts,
        provider_account_order: f.provider_account_order,
        paused_accounts: f.paused_accounts,
        automatic_account_switching: f.automatic_account_switching,
        exclude_api_keys_from_auto_switch: f.exclude_api_keys_from_auto_switch,
        codex_allow_extra_credits: f.codex_allow_extra_credits,
        running_session_switch_policy: f.running_session_switch_policy,
        claude_oauth_usage_checks: f.claude_oauth_usage_checks,
        public_webhook_base_url: f.public_webhook_base_url,
    })
}

/// [HostSettings::provider_order] as `update_settings` takes it (goat-si/goat#4257).
pub mod provider_order {
    use serde::{Deserialize, Deserializer, de};

    /// v1 `ProviderInstanceId` (contracts providerInstance.ts slug): a letter, then letters,
    /// digits, `_` or `-`, at most 64 characters.
    pub(crate) fn is_instance_id(id: &str) -> bool {
        let mut chars = id.chars();
        id.len() <= 64
            && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    }

    /// At most [super::MAX_PROVIDER_ORDER] provider instance ids, each listed once. The error
    /// names no id.
    pub fn clean(ids: Vec<String>) -> Result<Vec<String>, &'static str> {
        if ids.len() > super::MAX_PROVIDER_ORDER {
            return Err("provider order lists more than 128 providers");
        }
        let mut seen = std::collections::HashSet::new();
        for id in &ids {
            if !is_instance_id(id) {
                return Err("provider order holds an invalid provider instance id");
            }
            if !seen.insert(id.as_str()) {
                return Err("provider order lists a provider twice");
            }
        }
        Ok(ids)
    }

    /// For the `update_settings` field: absent stays absent, null is refused.
    pub fn deserialize_present<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Vec<String>>, D::Error> {
        clean(Vec::<String>::deserialize(d)?)
            .map(Some)
            .map_err(de::Error::custom)
    }

    /// The stored list as `clean` would take it: an invalid id or a repeat is dropped and the list is cut to
    /// [super::MAX_PROVIDER_ORDER], so a hand-edited settings.json still reads and never broadcasts a bad list.
    pub fn keep_valid(ids: Vec<String>) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut out: Vec<String> = Vec::new();
        for id in ids {
            if out.len() == super::MAX_PROVIDER_ORDER {
                break;
            }
            if is_instance_id(&id) && seen.insert(id.clone()) {
                out.push(id);
            }
        }
        out
    }

    /// For `settings.json`: see [keep_valid].
    pub(crate) fn deserialize_file<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<String>, D::Error> {
        Vec::<String>::deserialize(d).map(keep_valid)
    }
}

/// [HostSettings::hub_standby_machines]: at most 64 distinct machine node ids.
pub mod hub_standby_machines {
    use serde::{Deserialize, Deserializer, de};

    const MAX: usize = 64;

    fn valid(id: &str) -> bool {
        !id.is_empty()
            && id.trim() == id
            && id.chars().count() <= 256
            && !id.chars().any(char::is_control)
    }

    /// For `update_settings`: absent stays absent, null and invalid ids are refused.
    pub fn deserialize_present<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Vec<String>>, D::Error> {
        let mut ids = Vec::<String>::deserialize(d)?;
        if ids.len() > MAX || !ids.iter().all(|id| valid(id)) {
            return Err(de::Error::custom("invalid hubStandbyMachines"));
        }
        ids.sort();
        ids.dedup();
        Ok(Some(ids))
    }

    /// For `settings.json`: drops invalid and repeated ids so a hand-edited file still reads.
    pub(crate) fn deserialize_file<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<String>, D::Error> {
        let mut ids = Vec::<String>::deserialize(d)?;
        ids.retain(|id| valid(id));
        ids.sort();
        ids.dedup();
        ids.truncate(MAX);
        Ok(ids)
    }
}

/// [HostSettings::model_favorites] and the `update_settings.setModelFavorites` changes that edit it
/// (goat-si/goat#6330).
pub mod model_favorites {
    use serde::{Deserialize, Deserializer, de};

    use super::{
        MAX_MODEL_FAVORITE_MODEL_CHARS, MAX_MODEL_FAVORITES, ModelFavorite, ModelFavoriteChange,
    };

    /// A provider instance id and a model id a favorite may name. The model id is what v1's
    /// `TrimmedNonEmptyString` takes, bounded, without control characters.
    fn is_valid(provider: &str, model: &str) -> bool {
        super::provider_order::is_instance_id(provider)
            && !model.is_empty()
            && model.trim() == model
            && model.chars().count() <= MAX_MODEL_FAVORITE_MODEL_CHARS
            && !model.chars().any(char::is_control)
    }

    /// At most [MAX_MODEL_FAVORITES] changes, each naming a valid provider and model. The error
    /// names no model.
    pub fn clean_changes(
        changes: Vec<ModelFavoriteChange>,
    ) -> Result<Vec<ModelFavoriteChange>, &'static str> {
        if changes.len() > MAX_MODEL_FAVORITES {
            return Err("setModelFavorites lists more than 256 changes");
        }
        if changes.iter().any(|c| !is_valid(&c.provider, &c.model)) {
            return Err("setModelFavorites holds an invalid provider instance id or model id");
        }
        Ok(changes)
    }

    /// For the `update_settings` field: absent stays absent, null and invalid changes are refused.
    pub fn deserialize_present<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Vec<ModelFavoriteChange>>, D::Error> {
        clean_changes(Vec::<ModelFavoriteChange>::deserialize(d)?)
            .map(Some)
            .map_err(de::Error::custom)
    }

    /// The list after `changes`, in order, as v1 applies them: a star adds a model not yet listed at
    /// the end, an unstar removes it. Refuses a result over [MAX_MODEL_FAVORITES] and leaves
    /// `favorites` unchanged then.
    pub fn apply(
        favorites: &mut Vec<ModelFavorite>,
        changes: &[ModelFavoriteChange],
    ) -> Result<(), &'static str> {
        let mut next = favorites.clone();
        for change in changes {
            let listed = next
                .iter()
                .position(|f| f.provider == change.provider && f.model == change.model);
            match (change.favorite, listed) {
                (true, None) => next.push(ModelFavorite {
                    provider: change.provider.clone(),
                    model: change.model.clone(),
                }),
                (false, Some(at)) => {
                    next.remove(at);
                }
                (true, Some(_)) | (false, None) => {}
            }
        }
        if next.len() > MAX_MODEL_FAVORITES {
            return Err("A computer keeps at most 256 favorite models. Unstar one first.");
        }
        *favorites = next;
        Ok(())
    }

    /// The stored list with invalid entries and repeats dropped and cut to [MAX_MODEL_FAVORITES], so a
    /// hand-edited settings.json still reads and never broadcasts a bad list.
    pub fn keep_valid(favorites: Vec<ModelFavorite>) -> Vec<ModelFavorite> {
        let mut out: Vec<ModelFavorite> = Vec::new();
        for favorite in favorites {
            if out.len() == MAX_MODEL_FAVORITES {
                break;
            }
            if is_valid(&favorite.provider, &favorite.model)
                && !out
                    .iter()
                    .any(|f| f.provider == favorite.provider && f.model == favorite.model)
            {
                out.push(favorite);
            }
        }
        out
    }

    /// For `settings.json`: see [keep_valid]. An entry that is not a favorite object is dropped too.
    pub(crate) fn deserialize_file<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<ModelFavorite>, D::Error> {
        let entries = Vec::<serde_json::Value>::deserialize(d)?;
        Ok(keep_valid(
            entries
                .into_iter()
                .filter_map(|entry| serde_json::from_value(entry).ok())
                .collect(),
        ))
    }
}

/// [HostSettings::memory_dream_authorized_providers]: positive provider instance ids (`codex`),
/// per-provider opt-outs (`!codex`), or the wildcard opt-out-all marker (`!*`).
pub mod dream_authorized_providers {
    use serde::{Deserialize, Deserializer, de};

    fn is_instance_id(id: &str) -> bool {
        let mut chars = id.chars();
        id.len() <= 64
            && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    }

    pub fn is_valid_entry(entry: &str) -> bool {
        if entry == "!*" {
            return true;
        }
        if let Some(rest) = entry.strip_prefix('!') {
            return is_instance_id(rest);
        }
        is_instance_id(entry)
    }

    /// Validates and deduplicates at most [super::MAX_PROVIDER_ORDER] entries (`<id>`, `!<id>`, `!*`).
    pub fn clean(ids: Vec<String>) -> Result<Vec<String>, &'static str> {
        if ids.len() > super::MAX_PROVIDER_ORDER {
            return Err("dream authorized providers lists more than 128 entries");
        }
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::with_capacity(ids.len());
        for raw in ids {
            let trimmed = raw.trim();
            if !is_valid_entry(trimmed) {
                return Err("dream authorized providers holds an invalid provider entry");
            }
            if seen.insert(trimmed.to_owned()) {
                out.push(trimmed.to_owned());
            }
        }
        Ok(out)
    }

    /// For `ClientFrame::UpdateSettings`: absent stays absent, null is refused.
    pub fn deserialize_present_boxed<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Box<Vec<String>>>, D::Error> {
        clean(Vec::<String>::deserialize(d)?)
            .map(|v| Some(Box::new(v)))
            .map_err(de::Error::custom)
    }

    /// For `settings.json`: drops invalid/duplicate entries and caps length so hand-edited files load.
    pub fn keep_valid(ids: Vec<String>) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for raw in ids {
            if out.len() == super::MAX_PROVIDER_ORDER {
                break;
            }
            let trimmed = raw.trim();
            if is_valid_entry(trimmed) && seen.insert(trimmed.to_owned()) {
                out.push(trimmed.to_owned());
            }
        }
        out
    }

    pub(crate) fn deserialize_file<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<String>, D::Error> {
        Vec::<String>::deserialize(d).map(keep_valid)
    }
}

mod host_settings_file_version {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};
    pub fn serialize<S: Serializer>(v: &u32, s: S) -> Result<S::Ok, S::Error> {
        if *v != super::HOST_SETTINGS_FILE_VERSION {
            return Err(ser::Error::custom("unsupported settings.json version"));
        }
        s.serialize_u32(*v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        let v = u32::deserialize(d)?;
        if v != super::HOST_SETTINGS_FILE_VERSION {
            return Err(de::Error::custom(format!(
                "unsupported settings.json version {v}"
            )));
        }
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_file_keeps_only_valid_distinct_provider_order_ids() {
        let mut ids: Vec<String> = ["omo", "../etc", "omo", "", "pi"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        ids.extend((0..200).map(|i| format!("p{i}")));
        let file = serde_json::json!({ "version": 1, "settings": { "providerOrder": ids } });
        let read: HostSettingsFile = serde_json::from_value(file).expect("settings file reads");
        let order = read.settings.provider_order;
        assert_eq!(order.len(), MAX_PROVIDER_ORDER);
        assert_eq!(&order[..3], ["omo", "pi", "p0"]);
        assert!(provider_order::clean(order).is_ok());
    }

    fn favorite(provider: &str, model: &str) -> ModelFavorite {
        ModelFavorite {
            provider: provider.into(),
            model: model.into(),
        }
    }

    fn change(provider: &str, model: &str, favorite: bool) -> ModelFavoriteChange {
        ModelFavoriteChange {
            provider: provider.into(),
            model: model.into(),
            favorite,
        }
    }

    #[test]
    fn model_favorite_changes_apply_in_order_like_v1() {
        let mut list = vec![favorite("codex", "gpt-6-luna")];
        model_favorites::apply(
            &mut list,
            &[
                change("claudeAgent", "opus", true),
                change("codex", "gpt-6-luna", true),
                change("codex", "gpt-6-luna", false),
                change("grok", "never-starred", false),
                change("codex", "gpt-6-luna", true),
            ],
        )
        .expect("applies");
        assert_eq!(
            list,
            [
                favorite("claudeAgent", "opus"),
                favorite("codex", "gpt-6-luna")
            ]
        );

        let mut full: Vec<ModelFavorite> = (0..MAX_MODEL_FAVORITES)
            .map(|i| favorite("codex", &format!("m{i}")))
            .collect();
        let before = full.clone();
        assert!(model_favorites::apply(&mut full, &[change("codex", "more", true)]).is_err());
        assert_eq!(full, before, "a refused change leaves the list as it was");
        model_favorites::apply(
            &mut full,
            &[change("codex", "m0", false), change("codex", "more", true)],
        )
        .expect("room made in the same change");
        assert_eq!(full.last(), Some(&favorite("codex", "more")));
    }

    #[test]
    fn update_settings_refuses_null_and_malformed_model_favorite_changes() {
        let frame = |changes: serde_json::Value| {
            serde_json::from_value::<crate::ClientFrame>(serde_json::json!({
                "type": "update_settings",
                "reqId": "r1",
                "clientRequestId": "c1",
                "setModelFavorites": changes,
            }))
        };
        let ok = frame(
            serde_json::json!([{ "provider": "codex", "model": "gpt-6-luna", "favorite": true }]),
        )
        .expect("valid change decodes");
        let crate::ClientFrame::UpdateSettings {
            set_model_favorites,
            ..
        } = ok
        else {
            panic!("update_settings");
        };
        assert_eq!(
            set_model_favorites,
            Some(vec![change("codex", "gpt-6-luna", true)])
        );
        let too_many: Vec<_> = (0..=MAX_MODEL_FAVORITES)
            .map(|i| serde_json::json!({ "provider": "codex", "model": format!("m{i}"), "favorite": true }))
            .collect();
        for bad in [
            serde_json::json!(null),
            serde_json::json!([{ "provider": "../etc", "model": "m", "favorite": true }]),
            serde_json::json!([{ "provider": "codex", "model": " m", "favorite": true }]),
            serde_json::json!([{ "provider": "codex", "model": "", "favorite": true }]),
            serde_json::json!([{ "provider": "codex", "model": "a\u{7}b", "favorite": true }]),
            serde_json::json!([{ "provider": "codex", "model": "x".repeat(257), "favorite": true }]),
            serde_json::json!([{ "provider": "codex", "model": "m" }]),
            serde_json::Value::Array(too_many),
        ] {
            assert!(frame(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn settings_file_keeps_only_valid_distinct_model_favorites() {
        let mut entries = vec![
            serde_json::json!({ "provider": "codex", "model": "gpt-6-luna" }),
            serde_json::json!({ "provider": "codex", "model": "gpt-6-luna" }),
            serde_json::json!({ "provider": "../etc", "model": "m" }),
            serde_json::json!("not a favorite"),
            serde_json::json!({ "provider": "claudeAgent", "model": "opus" }),
        ];
        entries.extend(
            (0..300).map(|i| serde_json::json!({ "provider": "codex", "model": format!("m{i}") })),
        );
        let file = serde_json::json!({ "version": 1, "settings": { "modelFavorites": entries } });
        let read: HostSettingsFile = serde_json::from_value(file).expect("settings file reads");
        let list = read.settings.model_favorites;
        assert_eq!(list.len(), MAX_MODEL_FAVORITES);
        assert_eq!(
            &list[..3],
            [
                favorite("codex", "gpt-6-luna"),
                favorite("claudeAgent", "opus"),
                favorite("codex", "m0")
            ]
        );
        let empty: HostSettingsFile =
            serde_json::from_str(r#"{"version":1,"settings":{}}"#).expect("older file reads");
        assert!(empty.settings.model_favorites.is_empty());
        // Left out while empty, so the boot settings frame keeps its size.
        let written = serde_json::to_value(HostSettings::default()).expect("serializes");
        assert!(written.get("modelFavorites").is_none(), "{written}");
    }

    /// The switch between the Go and the Rust Pen node is gone. A file that still has its choice opens, and drops it.
    #[test]
    fn a_retired_pen_choice_is_read_and_dropped() {
        for choice in ["\"go\"", "\"rust\"", "null"] {
            let raw = format!(r#"{{"version":1,"settings":{{"penImpl":{choice}}}}}"#);
            let file: HostSettingsFile =
                serde_json::from_str(&raw).expect("an older settings.json");
            assert_eq!(file.settings, HostSettings::default(), "{choice}");
            let written = serde_json::to_string(&file).unwrap();
            assert!(!written.contains("penImpl"), "{written}");
        }
    }

    #[test]
    fn legacy_v1_settings_file_defaults_routing_fields() {
        let raw = r#"{"version":1,"settings":{}}"#;
        let file: HostSettingsFile = serde_json::from_str(raw).expect("parse legacy v1 settings");
        assert_eq!(file.version, HOST_SETTINGS_FILE_VERSION);
        assert!(!file.settings.tailscale_proxy_routing);
        assert!(!file.settings.cli_proxy_enabled);
        assert_eq!(file.settings.cli_proxy_endpoint, None);
    }

    #[test]
    fn routing_settings_round_trip_and_accept_null_endpoint() {
        let raw_null = r#"{"version":1,"settings":{"tailscaleProxyRouting":true,"cliProxyEnabled":false,"cliProxyEndpoint":null}}"#;
        let parsed: HostSettingsFile =
            serde_json::from_str(raw_null).expect("parse null cliProxyEndpoint");
        assert!(parsed.settings.tailscale_proxy_routing);
        assert!(!parsed.settings.cli_proxy_enabled);
        assert_eq!(parsed.settings.cli_proxy_endpoint, None);

        let mut file = HostSettingsFile {
            version: HOST_SETTINGS_FILE_VERSION,
            settings: HostSettings::default(),
        };
        file.settings.tailscale_proxy_routing = true;
        file.settings.cli_proxy_enabled = true;
        file.settings.cli_proxy_endpoint = Some("http://127.0.0.1:8317".to_owned());
        let json = serde_json::to_string(&file).expect("serialize settings");
        assert!(json.contains("\"tailscaleProxyRouting\":true"));
        assert!(json.contains("\"cliProxyEnabled\":true"));
        assert!(json.contains("\"cliProxyEndpoint\":\"http://127.0.0.1:8317\""));
        let back: HostSettingsFile = serde_json::from_str(&json).expect("round-trip settings");
        assert_eq!(back, file);
    }

    #[test]
    fn dream_authorized_providers_accepts_opt_out_and_wildcard_and_rejects_bad_entries() {
        let cleaned = dream_authorized_providers::clean(vec![
            " codex ".to_owned(),
            "!antigravity".to_owned(),
            "!*".to_owned(),
            "!antigravity".to_owned(),
        ])
        .expect("valid opt-out tokens pass");
        assert_eq!(cleaned, vec!["codex", "!antigravity", "!*"]);

        for bad in ["!", "!123", "!codex/bad", "bad space", "!*", "\n"] {
            if bad == "!*" {
                continue;
            }
            assert!(
                dream_authorized_providers::clean(vec![bad.to_owned()]).is_err(),
                "must reject invalid dream provider token: {bad:?}"
            );
        }

        let file = serde_json::json!({
            "version": 1,
            "settings": {
                "memoryDreamAuthorizedProviders": ["!codex", "!*", "bad token", "claudeAgent", "!codex"]
            }
        });
        let read: HostSettingsFile = serde_json::from_value(file).expect("settings file loads");
        assert_eq!(
            read.settings.memory_dream_authorized_providers,
            vec!["!codex", "!*", "claudeAgent"]
        );
    }
}
