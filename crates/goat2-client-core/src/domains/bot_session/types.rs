//! Domain types for `MIG-08` (`domains::bot_session`).
//!
//! All numeric counts, timestamps, and schema versions use signed `i32`/`i64` to align cleanly
//! with the UniFFI ABI Diet rule (zero `u64`/`u32` on new FFI boundaries).

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::rooms::BotMachineSummary;
use super::roster_layout::BotActivity;
use crate::mobile_ui_contracts::ResolvedBotColor;

/// Versioned JSON envelope schema version for `BotSessionStoreHandle`.
pub const BOT_SESSION_SCHEMA_VERSION: i32 = 1;

/// Domain-level errors for `bot_session` ingestion, projection, and closed-schema frame building.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotSessionDomainError {
    #[error("invalid input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("invalid json payload: {reason}")]
    InvalidJson { reason: String },
    #[error("unsupported schema version: {version}")]
    UnsupportedSchemaVersion { version: i32 },
    #[error("bot not found: environment={environment_id} bot={bot_id}")]
    BotNotFound {
        environment_id: String,
        bot_id: String,
    },
    #[error("cannot close the bot's primary session thread `{thread_id}`")]
    CannotCloseSessionThread { thread_id: String },
    #[error("invalid state: {reason}")]
    InvalidState { reason: String },
}

/// Visual face descriptor for a bot, normalized with `mobile_ui_contracts`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotFaceSummary {
    #[serde(default)]
    pub shape: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default)]
    pub goat: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_crop: Option<String>,
}

/// Parsed model selection attached to a bot profile or chat tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotModelSelection {
    pub instance_id: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

/// One chat tab of a bot (either its primary session thread or an extra tab).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotChatTabRecord {
    pub tab_id: String,
    pub thread_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<String>,
    #[serde(default)]
    pub is_session: bool,
}

/// Full live bot profile parsed from `bot_changed` or `list_bots`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotProfileRecord {
    pub bot_id: String,
    pub environment_id: String,
    pub name: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub is_main: bool,
    #[serde(default)]
    pub is_archived: bool,
    pub session_thread_id: String,
    #[serde(default)]
    pub face: BotFaceSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<BotModelSelection>,
    #[serde(default)]
    pub chat_tabs: Vec<BotChatTabRecord>,
    #[serde(default)]
    pub is_remote_hub: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport_environment_id: Option<String>,
}

impl BotProfileRecord {
    /// The session thread, then every open chat tab, each thread once.
    pub(super) fn open_thread_ids(&self) -> impl Iterator<Item = &str> {
        let mut seen = std::collections::BTreeSet::new();
        let tabs = self
            .chat_tabs
            .iter()
            .filter(|tab| tab.closed_at.is_none())
            .map(|tab| tab.thread_id.as_str());
        std::iter::once(self.session_thread_id.as_str())
            .chain(tabs)
            .filter(move |thread_id| !thread_id.is_empty() && seen.insert(*thread_id))
    }
}

/// Persisted cold-start hot-shell bot summary used while hosts are connecting or before `cards_caught_up`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedHotShellBot {
    #[serde(alias = "id")]
    pub bot_id: String,
    pub environment_id: String,
    pub name: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub is_main: bool,
    #[serde(default)]
    pub session_thread_id: String,
    #[serde(default)]
    pub face: BotFaceSummary,
    /// Missing in rosters saved by an older version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_at_ms: Option<i64>,
}

/// Connection & capability state for one host environment tracked by the roster state machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostRosterConnectionState {
    pub environment_id: String,
    #[serde(default)]
    pub machine_label: String,
    #[serde(default)]
    pub is_online: bool,
    #[serde(default)]
    pub auth_expired: bool,
    #[serde(default)]
    pub can_operate: bool,
    #[serde(default)]
    pub can_manage_routines: bool,
    #[serde(default)]
    pub is_remote_hub: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool_owner_node_id: Option<String>,
}

/// Lightweight thread card summary tracked from `card_changed` / `card_removed` frames.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCardSummary {
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub is_archived: bool,
    #[serde(default)]
    pub is_running: bool,
    #[serde(default)]
    pub needs_attention: bool,
    /// True when `needsYou.kind == "usage_limit"` (excluded from `owned_asks` per `card.rs:265-272`).
    #[serde(default)]
    pub is_usage_limit: bool,
    /// Open requests, or 1 for a thread with something new to read.
    #[serde(default)]
    pub unread_count: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_run_started_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_answer: Option<String>,
    /// When the chat last had a message or a run. None before the first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at_ms: Option<i64>,
}

/// Projected bot row in the reconciled cold-start/live roster.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRosterEntryProjection {
    /// The id pins and hidden bots are saved under: the bot id, or <environmentId>::<botId> while two machines of the
    /// roster have a bot with the same id.
    #[serde(default)]
    pub key: String,
    pub bot_id: String,
    pub environment_id: String,
    pub machine_label: String,
    pub name: String,
    pub purpose: String,
    pub is_main: bool,
    pub session_thread_id: String,
    pub face: BotFaceSummary,
    /// face.color as every client draws it.
    #[serde(default)]
    pub color: ResolvedBotColor,
    pub from_cache: bool,
    pub is_online: bool,
    /// The one state to show: offline, idle, working or needs you.
    #[serde(default)]
    pub activity: BotActivity,
    /// Unread marks of the session and the open chat tabs.
    #[serde(default)]
    pub unread_count: i32,
    #[serde(default)]
    pub session_archived: bool,
    pub waiting: bool,
    pub working: bool,
    pub owned_asks: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_answer: Option<String>,
    /// The newest activity in the session and the open chat tabs. A bot nobody wrote to yet has the time it was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<BotModelSelection>,
}

/// Reconciled roster snapshot for either `__all__` or an explicit `environment_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRosterSnapshot {
    pub schema_version: i32,
    pub scope_key: String,
    pub is_bots_syncing: bool,
    pub entries: Vec<BotRosterEntryProjection>,
    pub ready_environments: Vec<String>,
    pub syncing_environments: Vec<String>,
    pub cached_fallback_environments: Vec<String>,
    /// Online and all machines of the scope, for the n/n line.
    #[serde(default)]
    pub machines: BotMachineSummary,
}

/// Summary returned when ingesting a host WebSocket frame into `BotSessionStore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotFrameIngestOutcome {
    pub schema_version: i32,
    pub environment_id: String,
    pub frame_type: String,
    pub handled: bool,
    pub bots_snapshot_ready: bool,
    pub live_bot_count: i32,
    pub is_bots_syncing: bool,
}

/// Projected chat tabs and active thread resolution for a bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotChatTabsProjection {
    pub bot_id: String,
    pub environment_id: String,
    pub session_thread_id: String,
    pub active_thread_id: String,
    pub active_tab_id: String,
    pub open_tabs: Vec<BotChatTabRecord>,
    pub can_reopen_closed: bool,
    pub closed_tab_count: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub most_recent_closed_thread_id: Option<String>,
}

/// Normalized schedule variant for a bot routine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RoutineScheduleKind {
    Interval {
        #[serde(rename = "everyMs")]
        every_ms: i64,
    },
    FixedTime {
        #[serde(rename = "timeOfDay")]
        time_of_day: String,
        #[serde(default)]
        weekdays: Vec<i32>,
    },
    Webhook,
    AppEvent {
        provider: String,
        #[serde(rename = "connectionId")]
        connection_id: String,
        #[serde(rename = "eventType")]
        event_type: String,
    },
}

/// Normalized origin of a routine execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineRunOrigin {
    Schedule,
    Manual,
    Event,
}

/// Visual tone for routine run status badges (matches RN `scheduledTaskRun.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineRunTone {
    Success,
    Error,
    Warning,
    Info,
    Outline,
}

/// One projected execution record for a routine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineRunRecord {
    pub firing_id: String,
    pub status: String,
    pub status_label: String,
    pub tone: RoutineRunTone,
    pub quiet: bool,
    pub dispatch_failed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<RoutineRunOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_text: Option<String>,
    /// Why this run failed. `reply_text` repeats it when the run has no reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Projected routine row for GoatBotFull Home/Routines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoutineProjection {
    pub scheduled_task_id: String,
    pub environment_id: String,
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_thread_id: Option<String>,
    pub title: String,
    pub prompt: String,
    pub enabled: bool,
    pub fresh_session: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine_mode: Option<String>,
    pub is_work_trigger: bool,
    pub schedule: RoutineScheduleKind,
    pub schedule_label: String,
    pub notification_policy: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<String>,
    pub last_run_status: String,
    /// Why the last run failed. The host clears it when the next run starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run: Option<RoutineRunRecord>,
    pub recent_runs: Vec<RoutineRunRecord>,
    pub recent_runs_incomplete: bool,
    pub run_count: i64,
    pub can_operate: bool,
    pub can_run_now: bool,
    pub can_manage_trigger: bool,
}

/// Kind of pending approval card shown in GoatBotFull chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalRequestKind {
    Command,
    FileRead,
    FileChange,
    McpElicitation,
    Permission,
}

impl ApprovalRequestKind {
    /// Canonical RN title (`PendingApprovalCard.tsx:80-86`).
    pub fn title(self) -> &'static str {
        match self {
            Self::Command => "Run a command",
            Self::FileRead => "Read a file",
            Self::FileChange => "Change files",
            Self::McpElicitation => "App access",
            Self::Permission => "App permission",
        }
    }
}

/// Wire approval decision literals matching `goat2_contracts::RequestOutcome`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalDecision {
    Accept,
    AcceptForSession,
    AcceptAlways,
    Decline,
    Cancel,
    Decided,
    Answered,
}

impl ApprovalDecision {
    pub fn wire_value(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::AcceptForSession => "acceptForSession",
            Self::AcceptAlways => "acceptAlways",
            Self::Decline => "decline",
            Self::Cancel => "cancel",
            Self::Decided => "decided",
            Self::Answered => "answered",
        }
    }
}

/// Whether an approval card can be answered live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalResponseCapability {
    Live,
    NotResumable,
}

/// Why an approval still prompted under full-access runtime mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FullAccessOverride {
    AskRule,
    SafetyCheck,
}

/// Selectable option button on a pending approval card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalOption {
    pub decision: ApprovalDecision,
    pub label: String,
    pub is_primary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// Projected pending approval card for a bot thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotApprovalCard {
    pub request_id: String,
    pub thread_id: String,
    pub thread_title: String,
    pub request_kind: ApprovalRequestKind,
    pub kind_title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub options: Vec<ApprovalOption>,
    pub response_capability: ApprovalResponseCapability,
    pub can_operate: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_access_override: Option<FullAccessOverride>,
}

/// Where a person's message to a bot stands on the bot's computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotMessageDeliveryState {
    /// The computer has the message and keeps it waiting behind the bot's current turn.
    Queued,
    /// The message went into a turn, or starts one right away.
    Sent,
    /// It may not have reached the bot. An open resend request asks the person.
    Unconfirmed,
    /// The bot's engine refused it. It is never sent again by itself.
    Refused,
}

/// The delivery state of one message a person sent to a bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotMessageDelivery {
    pub input_id: String,
    /// The sender's own key of the message, to match it with an outbox entry. Unknown for a message
    /// first seen in a checkpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
    pub state: BotMessageDeliveryState,
}

/// Complete GoatBotFull session projection for a bot (tabs, active thread, routines, approvals).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSessionProjection {
    pub schema_version: i32,
    pub bot_id: String,
    pub environment_id: String,
    pub transport_environment_id: String,
    pub is_remote_hub: bool,
    pub bot_name: String,
    pub is_main: bool,
    pub is_online: bool,
    pub can_operate: bool,
    pub can_manage_routines: bool,
    pub tabs: BotChatTabsProjection,
    pub routines: Vec<BotRoutineProjection>,
    pub approvals: Vec<BotApprovalCard>,
    pub pending_approval_count: i32,
    pub is_bots_syncing: bool,
    /// Messages of the active chat a person sent, oldest first, as far as its lines are loaded. A
    /// message that is not listed was not seen yet, or left the queue in lines still missing here.
    #[serde(default)]
    pub message_deliveries: Vec<BotMessageDelivery>,
}
