//! Canonical types, versioned snapshot envelopes, and closed-schema input records for the
//! unified per-environment Settings Suite store (`MIG-05` + `PAR-12`).

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// Version of the Settings Suite canonical snapshot and wire-builder JSON envelopes.
pub const SETTINGS_SUITE_SCHEMA_VERSION: i32 = 1;

/// Maximum environments retained concurrently in a [`super::SettingsSuiteStore`].
pub const MAX_ENVIRONMENTS: usize = 64;

/// Maximum UTF-8 bytes accepted for a single hydration or patch JSON payload (`2 MiB`).
pub const MAX_PAYLOAD_JSON_BYTES: usize = 2 * 1024 * 1024;

/// Minimum allowed `awayAfterSecs` in host notification preferences (`goat2-contracts`).
pub const MIN_AWAY_AFTER_SECS: i32 = 5;
/// Maximum allowed `awayAfterSecs` in host notification preferences (`goat2-contracts`).
pub const MAX_AWAY_AFTER_SECS: i32 = 3600;
/// Default `awayAfterSecs` matching `HostNotificationSettings::default()`.
pub const DEFAULT_AWAY_AFTER_SECS: i32 = 60;

/// Maximum allowed `heldEscalationSecs` in host notification preferences (`goat2-contracts`).
pub const MAX_HELD_ESCALATION_SECS: i32 = 300;
/// Default `heldEscalationSecs` matching `HostNotificationSettings::default()`.
pub const DEFAULT_HELD_ESCALATION_SECS: i32 = 30;

/// Typed errors returned by Settings Suite hydration, merge, and closed-schema frame builders.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SettingsSuiteDomainError {
    #[error("invalid field `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("invalid JSON payload: {reason}")]
    InvalidJson { reason: String },
    #[error("capacity exceeded for `{resource}` (limit: {limit})")]
    CapacityExceeded { resource: String, limit: i32 },
    #[error("serialization failed: {reason}")]
    SerializationFailed { reason: String },
}

impl SettingsSuiteDomainError {
    pub(crate) fn invalid(field: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::InvalidInput {
            field: field.into(),
            reason: reason.into(),
        }
    }
}

/// Settings Suite projection sections managed per `environment_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsSection {
    ProviderAccounts,
    Skills,
    McpServers,
    ScheduledTasks,
    Webhooks,
    AppEvents,
    ComputerUse,
    Notifications,
    BotNotes,
    FleetUpdate,
    Appearance,
    Proactive,
}

impl SettingsSection {
    pub const ALL: [SettingsSection; 12] = [
        Self::ProviderAccounts,
        Self::Skills,
        Self::McpServers,
        Self::ScheduledTasks,
        Self::Webhooks,
        Self::AppEvents,
        Self::ComputerUse,
        Self::Notifications,
        Self::BotNotes,
        Self::FleetUpdate,
        Self::Appearance,
        Self::Proactive,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProviderAccounts => "provider_accounts",
            Self::Skills => "skills",
            Self::McpServers => "mcp_servers",
            Self::ScheduledTasks => "scheduled_tasks",
            Self::Webhooks => "webhooks",
            Self::AppEvents => "app_events",
            Self::ComputerUse => "computer_use",
            Self::Notifications => "notifications",
            Self::BotNotes => "bot_notes",
            Self::FleetUpdate => "fleet_update",
            Self::Appearance => "appearance",
            Self::Proactive => "proactive",
        }
    }
}

/// Canonical `HostNotificationSettings.turnCompleteMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnCompleteNotificationMode {
    Off,
    #[default]
    Unfocused,
    LongOnly,
    Always,
}

/// Canonical `HostNotificationSettings.agentScope`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentNotificationScope {
    AllAgents,
    OwnedAgentsOnly,
}

/// Canonical `QuietHoursSettings` with forward-compatible sibling key retention.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuietHoursState {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_quiet_start")]
    pub start: String,
    #[serde(default = "default_quiet_end")]
    pub end: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

fn default_quiet_start() -> String {
    "22:00".to_owned()
}

fn default_quiet_end() -> String {
    "08:00".to_owned()
}

impl Default for QuietHoursState {
    fn default() -> Self {
        Self {
            enabled: false,
            start: default_quiet_start(),
            end: default_quiet_end(),
            timezone: None,
            extra: BTreeMap::new(),
        }
    }
}

/// Canonical per-environment Notification Preferences state.
///
/// Matches `goat2_contracts::HostNotificationSettings` defaults while retaining any unknown
/// sibling keys in `extra` so partial patches never wipe sibling or newer-host preferences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationPreferencesState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_scope: Option<AgentNotificationScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet_hours: Option<QuietHoursState>,
    #[serde(default)]
    pub turn_complete_mode: TurnCompleteNotificationMode,
    /// When the computer's alerts come to the phone. None for a host from before this member, which goes by
    /// [Self::phone_only_when_away] alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_delivery: Option<goat2_contracts::PhoneDelivery>,
    /// The mirror of [Self::phone_delivery].
    #[serde(default)]
    pub phone_only_when_away: bool,
    #[serde(default = "default_away_after_secs")]
    pub away_after_secs: i32,
    #[serde(default = "default_held_escalation_secs")]
    pub held_escalation_secs: i32,
    #[serde(default = "default_true")]
    pub mute_exempt_needs_you: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goat_bot_alerts: Option<String>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

fn default_true() -> bool {
    true
}

fn default_away_after_secs() -> i32 {
    DEFAULT_AWAY_AFTER_SECS
}

fn default_held_escalation_secs() -> i32 {
    DEFAULT_HELD_ESCALATION_SECS
}

impl Default for NotificationPreferencesState {
    fn default() -> Self {
        Self {
            agent_scope: None,
            quiet_hours: None,
            turn_complete_mode: TurnCompleteNotificationMode::Unfocused,
            phone_delivery: None,
            phone_only_when_away: false,
            away_after_secs: DEFAULT_AWAY_AFTER_SECS,
            held_escalation_secs: DEFAULT_HELD_ESCALATION_SECS,
            mute_exempt_needs_you: true,
            goat_bot_alerts: None,
            extra: BTreeMap::new(),
        }
    }
}

/// Provider accounts & per-instance auth status projected per environment.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAccountsDomainState {
    pub hydrated: bool,
    /// Provider accounts keyed by `instanceId` (or `id`).
    pub accounts: BTreeMap<String, Value>,
    /// Auth states (`ProviderAuthState`) keyed by `instanceId`.
    pub auth_states: BTreeMap<String, Value>,
}

/// Global and project-scoped skills inventory projected per environment.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillsDomainState {
    pub hydrated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_skills_dir: Option<String>,
    pub global_skills: Vec<Value>,
    /// Project/workspace skill lists keyed by project/workspace scope key.
    pub project_skills: BTreeMap<String, Vec<Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_built_in_skills: Vec<String>,
}

/// MCP servers projected per environment keyed by server `name`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServersDomainState {
    pub hydrated: bool,
    pub servers: BTreeMap<String, Value>,
}

/// Scheduled tasks / routines projected per environment keyed by `id`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTasksDomainState {
    pub hydrated: bool,
    pub tasks: BTreeMap<String, Value>,
}

/// Webhook delivery history and non-secret rotation metadata keyed by `scheduledTaskId`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookDomainState {
    pub hydrated: bool,
    /// Delivery history keyed by `scheduledTaskId` (each list newest-first).
    pub deliveries_by_task: BTreeMap<String, Vec<Value>>,
    /// Redacted rotation metadata keyed by `scheduledTaskId` (one-time secrets are stripped).
    pub rotation_meta_by_task: BTreeMap<String, Value>,
}

/// App events catalog & per-task delivery attempts projected per environment.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppEventsDomainState {
    pub hydrated: bool,
    pub catalog: Vec<Value>,
    pub attempts_by_task: BTreeMap<String, Vec<Value>>,
}

/// Computer Use permissions, emergency control state, and per-thread allowed apps.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUseDomainState {
    pub hydrated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_state: Option<Value>,
    /// Allowed apps (`ComputerUseApps`) keyed by `threadId`.
    pub allowed_apps_by_thread: BTreeMap<String, Vec<Value>>,
}

/// One bot's notes snapshot (`ChannelListBotNotesResult`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotNotesEntryState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub notes: Vec<Value>,
    pub truncated: bool,
}

/// Bot notes projected per environment keyed by `botId`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotNotesDomainState {
    pub hydrated: bool,
    pub by_bot: BTreeMap<String, BotNotesEntryState>,
}

/// Fleet update status projected per environment (`FleetUpdateCheckResult` / apply status).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetUpdateDomainState {
    pub hydrated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
    pub checking_more: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_check: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_apply: Option<Value>,
}

/// Appearance snapshot projected per environment (`ClientAppearanceSettings`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceDomainState {
    pub hydrated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<Value>,
}

/// Proactive bot status & action result snapshot projected per environment.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveDomainState {
    pub hydrated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_result: Option<Value>,
}

/// Complete versioned canonical snapshot for one environment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentSettingsSnapshot {
    pub schema_version: i32,
    pub environment_id: String,
    pub revision: i64,
    pub provider_accounts: ProviderAccountsDomainState,
    pub skills: SkillsDomainState,
    pub mcp_servers: McpServersDomainState,
    pub scheduled_tasks: ScheduledTasksDomainState,
    pub webhooks: WebhookDomainState,
    pub app_events: AppEventsDomainState,
    pub computer_use: ComputerUseDomainState,
    pub notifications: NotificationPreferencesState,
    pub bot_notes: BotNotesDomainState,
    pub fleet_update: FleetUpdateDomainState,
    pub appearance: AppearanceDomainState,
    pub proactive: ProactiveDomainState,
}

impl EnvironmentSettingsSnapshot {
    pub fn empty(environment_id: String) -> Self {
        Self {
            schema_version: SETTINGS_SUITE_SCHEMA_VERSION,
            environment_id,
            revision: 0,
            provider_accounts: ProviderAccountsDomainState::default(),
            skills: SkillsDomainState::default(),
            mcp_servers: McpServersDomainState::default(),
            scheduled_tasks: ScheduledTasksDomainState::default(),
            webhooks: WebhookDomainState::default(),
            app_events: AppEventsDomainState::default(),
            computer_use: ComputerUseDomainState::default(),
            notifications: NotificationPreferencesState::default(),
            bot_notes: BotNotesDomainState::default(),
            fleet_update: FleetUpdateDomainState::default(),
            appearance: AppearanceDomainState::default(),
            proactive: ProactiveDomainState::default(),
        }
    }
}

/// Versioned canonical JSON envelope for a single projected section.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsSectionEnvelope {
    pub schema_version: i32,
    pub environment_id: String,
    pub section: SettingsSection,
    pub revision: i64,
    pub data: Value,
}

/// Closed-schema remote machine target (`goat2_contracts::MachineRef`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireMachineRefInput {
    pub node_id: String,
    pub name: String,
}

/// Closed-schema mirror of `goat2_contracts::ProactiveSourceKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveSourceKindInput {
    Threads,
    Github,
    Slack,
    Discord,
}

/// Closed-schema mirror of `goat2_contracts::ProactiveAction` for `proactive_action` frames.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ProactiveActionInput {
    GetStatus,
    ListBriefings {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    RunNow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        force_include_recent: Option<bool>,
    },
    DismissBriefing {
        briefing_id: String,
    },
    MarkBriefingRead {
        briefing_id: String,
    },
    SnoozeItem {
        cause_key: String,
        until_ms: i64,
    },
    MuteSource {
        kind: ProactiveSourceKindInput,
        source_id: String,
        muted: bool,
    },
    PrepareDraftSend {
        draft_id: String,
    },
    SendDraft {
        draft_id: String,
        approval_nonce: String,
        expected_channel_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_thread_ts: Option<String>,
        text: String,
        approved_text_sha256: String,
    },
    DiscardDraft {
        draft_id: String,
    },
    UpdateDiscordToken {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
    ListAudit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
}

impl fmt::Debug for ProactiveActionInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GetStatus => write!(f, "GetStatus"),
            Self::ListBriefings { limit } => f
                .debug_struct("ListBriefings")
                .field("limit", limit)
                .finish(),
            Self::RunNow {
                force_include_recent,
            } => f
                .debug_struct("RunNow")
                .field("force_include_recent", force_include_recent)
                .finish(),
            Self::DismissBriefing { briefing_id } => f
                .debug_struct("DismissBriefing")
                .field("briefing_id", briefing_id)
                .finish(),
            Self::MarkBriefingRead { briefing_id } => f
                .debug_struct("MarkBriefingRead")
                .field("briefing_id", briefing_id)
                .finish(),
            Self::SnoozeItem {
                cause_key,
                until_ms,
            } => f
                .debug_struct("SnoozeItem")
                .field("cause_key", cause_key)
                .field("until_ms", until_ms)
                .finish(),
            Self::MuteSource {
                kind,
                source_id,
                muted,
            } => f
                .debug_struct("MuteSource")
                .field("kind", kind)
                .field("source_id", source_id)
                .field("muted", muted)
                .finish(),
            Self::PrepareDraftSend { draft_id } => f
                .debug_struct("PrepareDraftSend")
                .field("draft_id", draft_id)
                .finish(),
            Self::SendDraft {
                draft_id,
                expected_channel_id,
                expected_thread_ts,
                approved_text_sha256,
                ..
            } => f
                .debug_struct("SendDraft")
                .field("draft_id", draft_id)
                .field("expected_channel_id", expected_channel_id)
                .field("expected_thread_ts", expected_thread_ts)
                .field("approved_text_sha256", approved_text_sha256)
                .finish_non_exhaustive(),
            Self::DiscardDraft { draft_id } => f
                .debug_struct("DiscardDraft")
                .field("draft_id", draft_id)
                .finish(),
            Self::UpdateDiscordToken { token } => f
                .debug_struct("UpdateDiscordToken")
                .field("token", &token.as_ref().map(|_| "[REDACTED]"))
                .finish(),
            Self::ListAudit { limit } => f.debug_struct("ListAudit").field("limit", limit).finish(),
        }
    }
}
