//! `goat.jsonl`: the per-thread append-only log, and the only source of truth.
//!
//! Line 1 is a [LogHeader]. Every later line is a [LogLine]: `{v, seq, at, type, ...}`.
//! `seq` starts at 1 and grows by 1 within a thread. Only finished things are written:
//! no text deltas, no tool output updates, no view state.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::card::{
    EngineConfig, EngineDriver, EngineRef, FollowUpMode, ParentRef, RequestKind, ThreadCard,
    ThreadKind,
};
use crate::ids::{
    BotId, Epoch, InputId, ItemId, ProjectId, ProviderInstanceId, RequestId, RunId, ThreadId,
};
use crate::limits::LOG_FORMAT_VERSION;
use crate::model::{ModelSelection, RuntimeMode};
use crate::subscribe::ThreadCursor;
use crate::turn_item::{Actor, BlobRef, ChatAttachment, CreationSource, TurnItem};

/// First line of `goat.jsonl`: `{"v":1,"epoch":"<uuid>"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LogHeader {
    pub v: u32,
    pub epoch: Epoch,
}

impl LogHeader {
    pub fn new(epoch: Epoch) -> Self {
        Self {
            v: LOG_FORMAT_VERSION,
            epoch,
        }
    }
}

/// One event line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    /// Line format version: [LOG_FORMAT_VERSION], or
    /// [crate::limits::PROVIDER_SWITCHED_LINE_VERSION] on a `provider.switched` line and on a
    /// `checkpoint` whose fold holds a pending handoff; [crate::limits::GOAL_LINE_VERSION] on a
    /// goal update or checkpoint holding a goal; [crate::limits::LIMIT_RECOVERY_LINE_VERSION] on
    /// recovery updates and checkpoints retaining their identity ([LogEvent::line_version] sets it).
    pub v: u32,
    /// Per-thread sequence, starting at 1, at most [crate::limits::MAX_SAFE_WIRE_INTEGER].
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
    /// RFC 3339 UTC timestamp.
    pub at: String,
    #[serde(flatten)]
    pub event: LogEvent,
}

impl LogLine {
    /// A line for `event` at its [LogEvent::line_version].
    pub fn new(seq: u64, at: impl Into<String>, event: LogEvent) -> Self {
        Self {
            v: event.line_version(),
            seq,
            at: at.into(),
            event,
        }
    }
}

/// The log events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "type")]
pub enum LogEvent {
    #[serde(rename = "goal.updated")]
    GoalUpdated(GoalUpdated),
    #[serde(rename = "limit_recovery.updated")]
    LimitRecoveryUpdated(LimitRecoveryUpdated),
    #[serde(rename = "thread.created")]
    ThreadCreated(Box<ThreadCreated>),
    #[serde(rename = "thread.changed")]
    ThreadChanged(Box<ThreadChanged>),
    #[serde(rename = "input.accepted")]
    InputAccepted(InputAccepted),
    #[serde(rename = "input.changed")]
    InputChanged(InputChanged),
    #[serde(rename = "input.delivered")]
    InputDelivered(InputDelivered),
    #[serde(rename = "input.steering")]
    InputSteering(InputSteering),
    #[serde(rename = "run.started")]
    RunStarted(RunStarted),
    #[serde(rename = "run.accepted")]
    RunAccepted(RunAccepted),
    #[serde(rename = "item.completed")]
    ItemCompleted(Box<ItemCompleted>),
    #[serde(rename = "request.opened")]
    RequestOpened(RequestOpened),
    #[serde(rename = "request.resolved")]
    RequestResolved(RequestResolved),
    #[serde(rename = "run.finished")]
    RunFinished(RunFinished),
    #[serde(rename = "child.started")]
    ChildStarted(ChildStarted),
    #[serde(rename = "child.reported")]
    ChildReported(ChildReported),
    #[serde(rename = "user.notified")]
    UserNotified(UserNotified),
    #[serde(rename = "checkpoint")]
    Checkpoint(Box<Checkpoint>),
    #[serde(rename = "provider.switched")]
    ProviderSwitched(Box<ProviderSwitched>),
}

impl LogEvent {
    /// Every wire `type` tag, in declaration order.
    pub const TYPE_TAGS: [&'static str; 19] = [
        "goal.updated",
        "limit_recovery.updated",
        "thread.created",
        "thread.changed",
        "input.accepted",
        "input.changed",
        "input.delivered",
        "input.steering",
        "run.started",
        "run.accepted",
        "item.completed",
        "request.opened",
        "request.resolved",
        "run.finished",
        "child.started",
        "child.reported",
        "user.notified",
        "checkpoint",
        "provider.switched",
    ];

    /// The wire `type` tag.
    pub fn type_tag(&self) -> &'static str {
        match self {
            Self::GoalUpdated(_) => "goal.updated",
            Self::LimitRecoveryUpdated(_) => "limit_recovery.updated",
            Self::ThreadCreated(_) => "thread.created",
            Self::ThreadChanged(_) => "thread.changed",
            Self::InputAccepted(_) => "input.accepted",
            Self::InputChanged(_) => "input.changed",
            Self::InputDelivered(_) => "input.delivered",
            Self::InputSteering(_) => "input.steering",
            Self::RunStarted(_) => "run.started",
            Self::RunAccepted(_) => "run.accepted",
            Self::ItemCompleted(_) => "item.completed",
            Self::RequestOpened(_) => "request.opened",
            Self::RequestResolved(_) => "request.resolved",
            Self::RunFinished(_) => "run.finished",
            Self::ChildStarted(_) => "child.started",
            Self::ChildReported(_) => "child.reported",
            Self::UserNotified(_) => "user.notified",
            Self::Checkpoint(_) => "checkpoint",
            Self::ProviderSwitched(_) => "provider.switched",
        }
    }

    /// The `v` a line carrying this event is written with: [LOG_FORMAT_VERSION], or
    /// [crate::limits::PROVIDER_SWITCHED_LINE_VERSION] for a handoff and its pending checkpoint;
    /// [crate::limits::GOAL_LINE_VERSION] for a goal change or checkpoint retaining a goal.
    pub fn line_version(&self) -> u32 {
        match self {
            Self::InputAccepted(e) if e.limit_recovery_consumed.is_some() => {
                crate::limits::ENHANCED_RECOVERY_LINE_VERSION
            }
            Self::RunFinished(e) if e.initial_recovery.is_some() => {
                crate::limits::ENHANCED_RECOVERY_LINE_VERSION
            }
            Self::LimitRecoveryUpdated(e) if e.snooze_change.is_some() => {
                crate::limits::ENHANCED_RECOVERY_LINE_VERSION
            }
            Self::Checkpoint(c) if c.fold.enhanced_recovery_seen => {
                crate::limits::ENHANCED_RECOVERY_LINE_VERSION
            }
            Self::LimitRecoveryUpdated(_) => crate::limits::LIMIT_RECOVERY_LINE_VERSION,
            Self::Checkpoint(c) if c.fold.latest_recovery_request_id.is_some() => {
                crate::limits::LIMIT_RECOVERY_LINE_VERSION
            }
            Self::GoalUpdated(_) => crate::limits::GOAL_LINE_VERSION,
            Self::Checkpoint(c) if c.card.goal.is_some() => crate::limits::GOAL_LINE_VERSION,
            Self::ProviderSwitched(_) => crate::limits::PROVIDER_SWITCHED_LINE_VERSION,
            Self::Checkpoint(c) if c.fold.pending_handoff.is_some() => {
                crate::limits::PROVIDER_SWITCHED_LINE_VERSION
            }
            _ => LOG_FORMAT_VERSION,
        }
    }

    /// The run this event belongs to, if any.
    pub fn run_id(&self) -> Option<&RunId> {
        match self {
            Self::InputDelivered(e) => Some(&e.run_id),
            Self::InputSteering(e) => Some(&e.run_id),
            Self::RunStarted(e) => Some(&e.run_id),
            Self::LimitRecoveryUpdated(e) => Some(&e.run_id),
            Self::RunAccepted(e) => Some(&e.run_id),
            Self::ItemCompleted(e) => Some(&e.run_id),
            Self::RequestOpened(e) => e.run_id.as_ref(),
            Self::RunFinished(e) => Some(&e.run_id),
            Self::UserNotified(e) => e.run_id.as_ref(),
            _ => None,
        }
    }
}

/// Compare-and-set a recovery intent against the latest run and previous request identity.
/// Each update, including a cancellation, must use a fresh request id for the lifetime of the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LimitRecoveryUpdated {
    /// Snooze fields changed atomically with this compare-and-set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub snooze_change: Option<SnoozeChange>,
    pub run_id: RunId,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub generation: u64,
    pub previous_request_id: Option<String>,
    pub request_id: String,
    pub recovery: Option<crate::LimitRecovery>,
}

/// The card's snooze fields, changed with a recovery update in one log record.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SnoozeChange {
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub snoozed_until: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub snoozed_at: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "nullable_rfc3339",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub last_snooze_wake_at: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryRunIdentity {
    pub run_id: RunId,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub generation: u64,
}

/// A session-level provider goal change. Null clears the goal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoalUpdated {
    #[serde(deserialize_with = "Option::deserialize")]
    pub goal: Option<crate::ProviderGoal>,
}

/// `thread.created`: kind, title, parent, engine settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCreated {
    pub kind: ThreadKind,
    pub title: String,
    pub project_id: Option<ProjectId>,
    pub bot_id: Option<BotId>,
    /// For forks, `forkedFrom` records lineage for merge-back; `parent` controls child admission,
    /// the child budget and a bot parent's worker brief.
    pub parent: Option<ParentRef>,
    /// Who launched this thread (`thread.launch`, remote `task.create`, `ssh.thread_launch`,
    /// or promotion; v1 `OrchestrationV2ThreadLauncher`, `orchestrationV2.ts:193`).
    /// Distinct from `parent` (local `task.create` / `thread.start` subagent lineage).
    /// Absent when started directly by a person or for local subagents; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::LaunchLineage")]
    pub launched_by: Option<crate::LaunchLineage>,
    /// What the starting bot dispatched this thread for; the fold copies it to
    /// `ThreadCard.botWorkKind`. Absent when no bot's thread started it; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::BotWorkKind")]
    pub bot_work_kind: Option<crate::BotWorkKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub side_chat_of: Option<ThreadId>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ForkedFrom")]
    pub forked_from: Option<crate::ForkedFrom>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::EngineRef")]
    pub engine_ref: Option<crate::EngineRef>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ThreadWorkspace")]
    pub workspace: Option<crate::ThreadWorkspace>,
    /// Idempotency key retained for retry reconciliation, 1..=256 UTF-16 units; not user content.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::subscribe::present_client_frame_id"
    )]
    #[ts(optional)]
    #[schemars(with = "String", length(min = 1, max = 256))]
    pub client_request_id: Option<String>,
    /// Keyed SHA-256 using the private persisted key over canonical source/run/title/worktree
    /// arguments; no raw arguments are stored. An unavailable key store returns not_available;
    /// a restored different key makes the saved replay hash mismatch with idempotency_conflict.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_request_hash"
    )]
    #[ts(optional)]
    #[schemars(with = "String", regex(pattern = r"^[0-9a-f]{64}$"))]
    pub request_hash: Option<String>,
    pub engine: EngineConfig,
    pub follow_up_mode: FollowUpMode,
}

fn present_request_hash<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let value = String::deserialize(d)?;
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(serde::de::Error::custom("invalid request hash"));
    }
    Ok(Some(value))
}

/// `thread.changed`: only the fields that changed are present.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadChanged {
    /// Per-round child registration metadata accompanying child.started on the parent log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub child_registration: Option<ChildRegistration>,
    /// Explicit child result, retained independently of the run's final assistant message.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<ThreadReport>")]
    pub report: Option<Option<ThreadReport>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::TitleRegeneration")]
    pub title_regeneration: Option<crate::TitleRegeneration>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::LastTitleRegeneration")]
    pub last_title_regeneration: Option<crate::LastTitleRegeneration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model_selection: Option<ModelSelection>,
    /// Host-written with modelSelection only while the thread has never started (G9). A started
    /// thread changes instance only through `provider.switched` (G16).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider_instance_id: Option<ProviderInstanceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub runtime_mode: Option<RuntimeMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ProviderInteractionMode")]
    pub interaction_mode: Option<crate::ProviderInteractionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub follow_up_mode: Option<FollowUpMode>,
    /// v1 `archivedAt`: a timestamp archives the thread, `null` unarchives it.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub archived_at: Option<Option<String>>,
    /// Pin timestamp; null clears it (v1 orchestrationV2.ts:2061).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub pinned_at: Option<Option<String>>,
    /// Client-created pin sort key; null clears it (v1 orchestrationV2.ts:2063).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub pin_order_key: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::ThreadWorkspace>")]
    pub workspace: Option<Option<crate::ThreadWorkspace>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub snoozed_until: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub snoozed_at: Option<Option<String>>,
    /// Last snooze wake timestamp; null clears it.
    #[serde(
        default,
        deserialize_with = "nullable_rfc3339",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub last_snooze_wake_at: Option<Option<String>>,

    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub settled_at: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub unsettled_at: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::SettledOverride>")]
    pub settled_override: Option<Option<crate::SettledOverride>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub auto_settle_disabled_at: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::ForkedFrom>")]
    pub forked_from: Option<Option<crate::ForkedFrom>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::TitleSource>")]
    pub title_source: Option<Option<crate::TitleSource>>,
    /// Detached or updated parent link; `Some(None)` promotes a child thread into a top-level thread.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::ParentRef>")]
    pub parent: Option<Option<crate::ParentRef>>,
    /// Updated thread kind (e.g., promoting a `worker` child thread to `user`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kind: Option<ThreadKind>,
}

crate::open_enum! {
    pub enum ThreadReportOutcome {
    Succeeded => "succeeded",
    Failed => "failed",
    Blocked => "blocked",
    Cancelled => "cancelled",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadReport {
    pub run_id: RunId,
    pub outcome: ThreadReportOutcome,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChildRegistration {
    pub child_thread_id: ThreadId,
    /// Child lifetime input count when this round was registered. Equality after a restart proves
    /// that this round accepted no input, even when earlier rounds ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub accepted_inputs_before: Option<u64>,
}

/// Who put an input in the mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum InputSource {
    User,
    /// A child's result, after the parent's `child.reported` line.
    Child {
        thread_id: ThreadId,
    },
    System,
    /// A human message received from a Slack channel or thread.
    Slack {
        connection_id: String,
        team_id: String,
        channel_id: String,
        user_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        thread_ts: Option<String>,
        message_ts: String,
        reply_address: crate::slack::ReplyAddress,
    },
}

impl InputSource {
    /// Returns `true` for inputs authored directly by a person (local UI or Slack).
    pub fn is_human(&self) -> bool {
        matches!(self, Self::User | Self::Slack { .. })
    }
}

crate::open_enum! {
    /// Optional provenance of a system input, tolerant of future kinds.
    pub enum InputKind => InputKindKnown {
    MergeBack => "merge_back",
    }
}

crate::open_enum! {
    /// How an input is admitted while a run may be active.
    pub enum InputMode => InputModeKnown {
    Steer => "steer",
    Followup => "followup",
    Collect => "collect",
    /// Only from the explicit "stop and send" button.
    Interrupt => "interrupt",
    }
}

/// `input.accepted`: an input entered the thread's mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InputAccepted {
    /// Consumes a limit-recovery intent atomically with the continuation input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub limit_recovery_consumed: Option<LimitRecoveryUpdated>,
    pub input_id: InputId,
    pub from: InputSource,
    /// The mode the sender asked for. What reached the engine is in `input.delivered`.
    pub mode: InputMode,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ChatAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<crate::ComposerContextRecord>>")]
    pub context_records: Vec<crate::ComposerContextRecord>,
    /// Idempotency key, kept so the host dedupes across restarts. Host-generated for child and
    /// system inputs.
    pub client_request_id: String,
    /// Lane E's host slice sets these from its authenticated caller (including the MCP session's
    /// thread), never from a UI client; today's host leaves them absent. `from` remains the input
    /// source; these fields identify who inside it sent the input. Lane E adds the sender note
    /// only to engine text, never logged text: when `createdBy` is `agent` and `senderThreadId` is
    /// present, `[GOAT: the agent in GOAT thread "<id>" sent this message, not the user.]`; otherwise
    /// when `createdBy` is `agent` and `creationSource` is `mcp`,
    /// `[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]`.
    /// A leading slash command or $skill receives no note (v1 LEADING_COMMAND).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Actor")]
    pub created_by: Option<Actor>,
    /// The sending agent's own authenticated thread, including a parent thread.send or user.send.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadId")]
    pub sender_thread_id: Option<ThreadId>,
    /// Authenticated caller's source; `mcp` denotes an agent tool call.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "CreationSource")]
    pub creation_source: Option<CreationSource>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "InputKind")]
    pub kind: Option<InputKind>,
    /// Selected source fork and stable run boundary.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::MergeBackSource")]
    pub source: Option<crate::MergeBackSource>,
    /// Keyed digest of canonical source, target and requested run arguments.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_request_hash"
    )]
    #[ts(optional)]
    #[schemars(with = "String", regex(pattern = r"^[0-9a-f]{64}$"))]
    pub request_hash: Option<String>,
    /// The host admitted this input to start the thread's next run right away: no active run
    /// (or the active run already has a Stop sent and only waits for the engine's answer), no
    /// Stop hold, no resend hold, no collect window, and run admission open. A UI shows it as
    /// the start of the next run, never as a queued message. Withdrawn by `input.changed`
    /// `startsRun: false` when that start does not happen now; confirmed by the `run.started`
    /// that carries it. Omitted when false (lines written before it read as false = queued).
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(type = "true", optional)]
    pub starts_run: bool,
    /// `send_input.modelOverride`: this input's reply runs on that model, alone in its run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, as = "Option<crate::ReplyModelOverride>")]
    #[schemars(with = "Option<crate::ReplyModelOverride>")]
    pub model_override: Option<Box<crate::ReplyModelOverride>>,
}

/// `input.changed`: a person edited an input that is still queued (`edit_queued`,
/// `cancel_queued`, `reorder_queued`, `promote_to_steer`), or the host withdrew its admission to
/// start (`startsRun: false`). Only the changed fields are present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InputChanged {
    pub input_id: InputId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub text: Option<String>,
    /// `promote_to_steer` writes `mode: steer`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mode: Option<InputMode>,
    /// `cancel_queued`: the input leaves the queue and is never delivered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cancelled: Option<bool>,
    /// `reorder_queued`: 0-based index in the queue after the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub position: Option<u32>,
    /// `false`: the host withdrew `input.accepted.startsRun`; the start it was admitted for does
    /// not happen now (a Stop inside the start window, the run waiting for a slot, the session's
    /// terminal UI holding it) and the input waits in the queue. Only `false` is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub starts_run: Option<bool>,
}

crate::open_enum! {
    /// How an input was handed to the engine.
    pub enum DeliveredAs {
    /// Into the running turn (Codex `turn/steer`).
    Steer => "steer",
    /// As a new turn (Codex `turn/start`).
    Turn => "turn",
    }
}

crate::open_enum! {
    /// What the engine answered for a delivery.
    pub enum DeliveryOutcome {
    Accepted => "accepted",
    /// A declined steer stays queued and is later delivered as a turn with the same inputId.
    Declined => "declined",
    /// No answer (transport failure, restart).
    KnownUnknown => "unknown",
    /// Refused because GOAT never owned the native turn. Fails closed: the input leaves the queue
    /// and is never retried.
    Refused => "refused",
    }
}

/// `input.delivered`: the engine answered a steer or a turn start carrying this input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InputDelivered {
    pub input_id: InputId,
    pub run_id: RunId,
    #[serde(rename = "as")]
    pub delivered_as: DeliveredAs,
    pub outcome: DeliveryOutcome,
}

/// `input.steering`: a steer's send boundary, written to disk before the host calls
/// `session.steer` with this queued input (as `run.started` is before a turn start). The input
/// moves from `Fold.queuedInputs` to `Fold.pendingSteers` until `input.delivered {as: steer}`
/// settles it; a run that ends first (including restart settlement) holds it for resend or drop,
/// so a crash in the send window never leads to a second automatic delivery. GOAT 2-only (v1 has
/// no durable steer boundary).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InputSteering {
    pub input_id: InputId,
    /// The active run the steer goes into.
    pub run_id: RunId,
}

/// `provider.switched`: a started thread moves to another provider instance through a context
/// handoff (G16; v1 `thread.provider-switched` and `ContextHandoffService.prepareProviderHandoff`
/// @ 916b5ccc1b2). Written as a `v` [crate::limits::PROVIDER_SWITCHED_LINE_VERSION] line, a fence a
/// reader that does not fold the move already honours: it stops reading the thread there
/// (unsupported line) instead of skipping it and folding the next `run.started`, whose engine ref
/// belongs to the new instance, under the old one. A thread that never started changes instance
/// through `thread.changed` (G9) and never through this event.
///
/// Host rules: write it only when both drivers report `supportsProviderSwitchingViaHandoff`.
/// Store validation (lane A, refused as an invalid event otherwise): the thread has started (an
/// input, a run or an engine ref, so a native fork can move; goat2 0c0e297e55a); `from` fields
/// equal the card's current engine; `providerInstanceId` differs from the card's and comes with its
/// `modelSelection`; nothing is in flight (no active run, pending steer, starting input, open
/// steer or resend hold, open engine request outside a run, or other pending handoff). Queued
/// inputs stay queued and go to the new instance.
///
/// Fold: `card.engine.providerInstanceId` and `modelSelection` follow the move, `card.engineRef`
/// clears (the old native session never resumes; the next `run.started` records the new one), and
/// [Fold::pending_handoff] holds the move until the handoff item settles (see there).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSwitched {
    pub context_handoff_id: crate::ids::ContextHandoffId,
    /// The instance the thread moves to.
    pub provider_instance_id: ProviderInstanceId,
    /// Its model selection from this move on.
    pub model_selection: ModelSelection,
    pub from_provider_instance_id: ProviderInstanceId,
    pub from_model_selection: ModelSelection,
    pub strategy: crate::turn_item::HandoffStrategy,
}

/// A provider move whose handoff has not settled (G16). Set by `provider.switched`; cleared by
/// an `item.completed` whose body is a `handoff` with the same `contextHandoffId` and
/// `handoffStatus` `ready` or `failed` (a handoff item with another id only updates its own
/// item). A failed
/// handoff does not undo the move. It survives a restart as durable intent: the store never
/// settles it; the host finds it through [crate::ThreadCard::handoff_pending] and delivers it with
/// the next run on the new instance (or writes the item `failed` in that run).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingHandoff {
    pub context_handoff_id: crate::ids::ContextHandoffId,
    pub from_provider_instance_id: ProviderInstanceId,
    pub from_model_selection: ModelSelection,
    pub to_provider_instance_id: ProviderInstanceId,
    pub strategy: crate::turn_item::HandoffStrategy,
    /// The `provider.switched` line's `at`.
    pub at: String,
}

/// `run.started`: written to disk before anything is sent to the engine (send boundary).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunStarted {
    pub run_id: RunId,
    pub input_ids: Vec<InputId>,
    /// Host generation; outputs from older generations are dropped.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub generation: u64,
    pub engine_ref: Option<EngineRef>,
}

/// The engine's own id for an accepted turn (Codex `turn/start` response `turnId`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineTurnRef {
    pub driver: EngineDriver,
    pub id: String,
}

/// `run.accepted`: the engine acknowledged the turn. On restart, a run with `run.accepted` or
/// any item/request settles as `interrupted`; a run with only `run.started` settles as
/// `unknown` and is never re-sent automatically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunAccepted {
    pub run_id: RunId,
    pub engine_turn_ref: EngineTurnRef,
    /// What this run's reply runs on, written by a host with the bot model policy on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub actual_execution: Option<Box<crate::ActualExecution>>,
}

/// Engine location of an item: `(turnId, itemId)` inside the engine's own record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineItemLocator {
    pub turn_id: String,
    pub item_id: String,
}

/// `item.completed`: a finished item. User messages and final assistant text are copied;
/// tool calls keep name, summary and engine locator only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ItemCompleted {
    pub run_id: RunId,
    /// The item; its `id` is the itemId.
    pub item: TurnItem,
    pub engine_locator: Option<EngineItemLocator>,
    /// Set when a body above [crate::limits::BLOB_THRESHOLD_BYTES] moved to `blobs/`; the item
    /// keeps only the start of it.
    ///
    /// On a `command_execution` or `dynamic_tool` item it holds the tool's output instead (owner
    /// 2026-12-01), which the line omits (`outputOmitted: true`): redacted with the shared secret
    /// ruleset, then cut to at most [crate::limits::TOOL_OUTPUT_BLOB_MAX_BYTES] at a UTF-8
    /// character boundary, so the cut never leaves part of a secret (it may cut through a
    /// replacement marker) or of a character. The ruleset reads
    /// the whole output; one over [crate::limits::TOOL_OUTPUT_READ_MAX_BYTES] is not kept (no blob,
    /// `outputOmitted` stays). A command's blob is the output text and keeps its END: a cut one
    /// starts with [crate::limits::TOOL_OUTPUT_EARLIER_MARKER] followed by the tail, from a line
    /// start when one is near. A dynamic tool's blob is one JSON value and keeps its START: the
    /// output as compact JSON, or, when that was cut, a JSON string (a
    /// string output's start, or the start of any other value's compact JSON text) ending with
    /// [crate::limits::TOOL_OUTPUT_TRUNCATED_MARKER]; a dynamic tool's string blob ending with it
    /// reads as cut (a real string output ending with the marker text cannot be told apart). An
    /// empty output (`""`, `null`) stays on the line and has no blob. Lines written before this
    /// have no blob for these items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blob: Option<BlobRef>,
}

/// One completed step recorded before a `goat_run` code cell paused for human approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodeCellCompletedStep {
    pub step_index: u32,
    pub path: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key: Option<String>,
}

/// Metadata attached to `request.opened` when a `goat_run` code cell blocks on human approval.
/// Never carries raw inline script; the redacted script body lives in an ephemeral host store
/// keyed by `scriptBlobId` and is purged as soon as the request resolves, cancels or expires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodeCellApprovalMeta {
    pub cell_id: String,
    pub lineage_id: String,
    pub blocked_step: u32,
    pub blocked_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocked_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocked_args_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<CodeCellCompletedStep>>")]
    pub completed_steps: Vec<CodeCellCompletedStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub script_blob_id: Option<String>,
}

/// `request.opened`: a person is needed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RequestOpened {
    /// The answer is submitted as a new message after the original session has ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub response_mode: Option<RequestResponseMode>,
    /// Validated source questions that may reopen in message mode after a restart. Present only
    /// when the producer proved non-empty text and non-native-subagent origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub restart_questions: Option<Vec<crate::UserInputQuestion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resumed_after_restart: Option<bool>,
    /// Fold-only opening time, copied from the log line; absent in old caches means unknown.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::rfc3339_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>")]
    pub opened_at: Option<String>,
    /// Exact approved app identity for computer-use approval and revoke audit records. P3-U writes
    /// the same card-approved name for both, and scans this field (never the clamped summary).
    /// Absent on other requests; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ComputerUseApp")]
    pub computer_use_app: Option<crate::ComputerUseApp>,
    pub request_id: RequestId,
    pub run_id: Option<RunId>,
    /// The approval/question item, when the request came from the engine.
    pub item_id: Option<ItemId>,
    pub kind: RequestKind,
    /// At most [crate::limits::NEEDS_YOU_SUMMARY_MAX_CHARS] characters.
    pub summary: String,
    /// What the person needs to know to decide (v1 `DecisionItem.context`), at most
    /// [crate::limits::REQUEST_CONTEXT_MAX_CHARS] characters.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::request_context"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(max = 4000))]
    pub context: Option<String>,
    /// Kind `decision`: the choices offered (v1 `goat_decision_request`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub options: Option<Vec<DecisionOption>>,
    /// Kind `decision`: the recommended option id. Silence never approves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub recommended: Option<String>,
    /// The waiting approval/question item itself, for a request with no run (`runId` null,
    /// from `EngineEvent::SessionRequestOpened`): it cannot be an `item.completed` line, which
    /// needs a run, so the request carries its own card, including a question's choices. A request
    /// inside a run references its item through `itemId` instead and leaves this unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item: Option<Box<crate::TurnItem>>,
    /// Who asked; absent = `engine`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub origin: Option<RequestOrigin>,
    /// When the request expires unanswered, RFC 3339 UTC (v1 `DecisionItem.expiresAt`); the host
    /// then resolves it `expired`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::rfc3339_opt"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        regex(
            pattern = r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]+)?(Z|[+-][0-9]{2}:[0-9]{2})$"
        )
    )]
    pub expires_at: Option<String>,
    /// Kind `secret` only, and required there (the store refuses a mismatch): what to ask for.
    /// Never the value: the answer travels in `answer_secret_request` and is never written here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub secret: Option<crate::RequestSecret>,
    /// Kind `handoff` only, and required there (the store refuses a mismatch): the tab or desktop
    /// held and what the person does there. Resolution outcomes: see [crate::handoff_request].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub handoff: Option<crate::RequestHandoff>,
    /// Code Mode (`goat_run`) approval metadata when a cell paused on a human approval gate.
    /// Never carries raw inline script; absent on other requests; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::CodeCellApprovalMeta")]
    pub code_cell_approval: Option<Box<CodeCellApprovalMeta>>,
}

crate::open_enum! {
    pub enum RequestResponseMode {
    Message => "message",
    }
}

/// One choice of a `decision` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionOption {
    pub id: String,
    pub label: String,
    /// v1 `DecisionOption.consequence` (required).
    pub consequence: String,
}

crate::open_enum! {
    /// How a request ended. Approval outcomes are v1 `ProviderApprovalDecision` literals
    /// (`providerPolicy.ts`); `answered`, `decided`, `resend` and `dropped` are GOAT 2 kinds.
    pub enum RequestOutcome => RequestOutcomeKnown {
    Accept => "accept",
    AcceptForSession => "acceptForSession",
    AcceptAlways => "acceptAlways",
    Decline => "decline",
    /// Approval cancelled, or a question/decision withdrawn.
    Cancel => "cancel",
    Answered => "answered",
    /// `decision` request: the person picked `optionId`. A typed answer to a decision is
    /// `answered` with `text` and no `optionId`.
    Decided => "decided",
    /// `resend` request: send the unknown run again.
    Resend => "resend",
    /// `resend` request: drop the unknown run.
    Dropped => "dropped",
    /// The request's `expiresAt` passed unanswered (v1 DecisionInbox.ts:220-233). Silence never
    /// approves: an expired request decides nothing.
    Expired => "expired",
    /// Closed without a person's answer by the engine or the run's end, the asker withdrawing, or
    /// a usage limit clearing. A person's Cancel on a question or decision also lists as withdrawn
    /// in inbox history (v1 DecisionInbox.ts:366-373). The host writes `withdrawn` only for its
    /// own closes; the store's restart settlement keeps writing `cancel` with its restart text,
    /// which inbox history maps to withdrawn.
    Withdrawn => "withdrawn",
    /// `secret` request: the value was stored for the asking thread (v1 `secretStatus` `saved`;
    /// declined is `decline`, withdrawn with the run is `cancel`). The value itself is never logged.
    Saved => "saved",
    }
}

crate::open_enum! {
    /// Who opened a request (docs/structure/71 I-8). Absent on `request.opened` means `engine`.
    pub enum RequestOrigin => RequestOriginKnown {
    /// The engine asked (approval, question, sign-in) or the host did for the engine's run.
    Engine => "engine",
    /// An agent's own ask (`goat_ask`, `decision.request`), so inbox history and routing never
    /// guess from an id prefix or a null `runId`.
    Agent => "agent",
    }
}

/// `request.resolved`: the person's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RequestResolved {
    pub request_id: RequestId,
    pub outcome: RequestOutcome,
    /// `decision` request: the chosen option id; absent when the decision was answered in the
    /// answerer's own words (outcome `answered`, the words in `text`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub option_id: Option<String>,
    /// Free-text answer or note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub text: Option<String>,
    /// Structured answers by question id, for question requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub answers: Option<serde_json::Map<String, serde_json::Value>>,
}

crate::open_enum! {
    /// How a run ended.
    pub enum RunOutcome {
    /// v1 run status `completed`.
    Completed => "completed",
    Failed => "failed",
    Interrupted => "interrupted",
    /// Sent but not known to have reached the engine. Never re-sent automatically.
    KnownUnknown => "unknown",
    }
}

crate::open_enum! {
    /// Origin of an explicit stop; absent when it was not recorded.
    pub enum StoppedBy {
        Person => "person",
        Host => "host",
        Engine => "engine",
    }
}

/// `run.finished`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunFinished {
    pub run_id: RunId,
    pub outcome: RunOutcome,
    /// Recovery intent created atomically with a usage-limited failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub initial_recovery: Option<crate::LimitRecovery>,
    /// Origin of a stop, present only for interrupted runs; omit when not recorded.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "StoppedBy")]
    #[ts(optional)]
    pub stopped_by: Option<StoppedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    /// The run's last token usage snapshot (v1 run `tokenUsage`), when the engine reported one.
    /// Usage is never stored while a run is going (no progress lines), so a run the store
    /// settles after a host restart has none, and the card keeps its previous `contextUsage`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub token_usage: Option<Box<crate::ThreadTokenUsageSnapshot>>,
    /// A run that failed before anything was sent because its model cannot run: the one cause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model_unavailable: Option<Box<crate::ModelUnavailable>>,
}

/// `child.started` (parent log).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChildStarted {
    pub child_thread_id: ThreadId,
    pub task: String,
    /// The parent's tool-call item that started the child.
    pub by_item_id: ItemId,
}

crate::open_enum! {
    /// Result status carried to the parent.
    pub enum ChildResultStatus {
    Completed => "completed",
    Failed => "failed",
    Interrupted => "interrupted",
    KnownUnknown => "unknown",
    /// The host restarted while the child ran.
    InterruptedByRestart => "interrupted_by_restart",
    /// The registered child round accepted no input before the host restarted.
    NotStarted => "not_started",
    }
}

/// `child.reported` (parent log): written before the parent's model is called.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChildReported {
    pub child_thread_id: ThreadId,
    pub child_run_id: Option<RunId>,
    pub status: ChildResultStatus,
    /// The child's final answer as is, at most [crate::limits::CHILD_SUMMARY_MAX_BYTES] bytes.
    pub summary: String,
    /// Where the result sits in the child's log.
    pub child_cursor: ThreadCursor,
}

crate::open_enum! {
    /// `user.notified` kind (MCP `send_to_user`).
    pub enum NotifyKind {
    Ack => "ack",
    Result => "result",
    /// A host notice about the person's work that is neither the message's receipt nor its
    /// answer (the watchdog's stall line, [UserNotified::stall]).
    Notice => "notice",
    }
}

/// `user.notified`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserNotified {
    pub run_id: Option<RunId>,
    pub kind: NotifyKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<NotificationSource>,
    /// A stalled worker this notice is about (`source: "watchdog"`): the UI offers Stop
    /// (`stop_thread`) and Wait (`work_stall_wait`) on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stall: Option<WorkStall>,
}

/// [UserNotified::stall]: a bot's worker run with no progress for 20 minutes (GOAT 1
/// `channelWorkerStall.ts:6-43` @ 916b5ccc1b2). One notice per quiet stretch: its key is
/// `stall:<threadId>:<runId>:<lastActivityAt>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkStall {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    /// The worker's last progress (RFC 3339): where the quiet stretch began.
    pub last_activity_at: String,
}

/// Fold state beyond the card: what a reader (or the store after a crash) needs to continue
/// folding from a checkpoint without reading earlier lines.
///
/// Fold rules (lane A store): `input.accepted` queues; `input.delivered` accepted leaves the
/// queue, declined stays queued and leaves `activeRunInputIds`, unknown moves into the active
/// run's hold. At `run.finished`, run inputs still queued are delivered if
/// `activeRunReachedEngine`, held if the outcome is `unknown`, else stay queued; an `unknown`
/// outcome opens request `resend:<runId>` (kind `resend`) holding them.
///
/// Steers: `input.delivered {as: steer, outcome: accepted}` moves the input from
/// `queuedInputs` to `steeredInputs`. A later `{as: steer, outcome: declined}` for an input in
/// `steeredInputs` (the engine dropped an accepted steer, `EngineEvent::SteerUpdated` Cancelled)
/// moves it back to the END of `queuedInputs` with mode `followup`, same inputId, text, source
/// and attachments (v1 re-dispatches through the normal queue). A declined steer still queued is
/// unchanged. `steeredInputs` is cleared at the next `run.started`, so a cancel that arrives as
/// the turn ends still requeues.
///
/// Steer send boundary: `input.steering` (the input must be queued and `runId` the active run)
/// moves the input from `queuedInputs` to `pendingSteers`. For an input in `pendingSteers`,
/// `input.delivered {as: steer}` settles it: `accepted` moves it to `steeredInputs`, `declined`
/// puts it back at the FRONT of `queuedInputs` with its original mode, `refused` drops it,
/// `unknown` holds it behind `resend:<runId>`. `run.finished` (any outcome, including the
/// store's restart settlement) moves every pending steer into the run's `resend:<runId>` hold,
/// opening that request if needed: a host that dies between `input.steering` and the engine's
/// answer ends in resend-or-drop, never in an automatic second delivery. While a steer is pending
/// the card status follows the usual precedence (`running` unless a request is open); the input
/// is in neither the queue nor a hold, so a UI that lists the queue from the fold can show it as
/// sending.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Fold {
    /// Once set, retained across runs and compaction to fence older readers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub enhanced_recovery_seen: bool,
    /// Latest run identity, retained after completion for recovery updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub latest_recovery_run: Option<RecoveryRunIdentity>,
    /// Last update, including a cancellation, to prevent stale writes after a clear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub latest_recovery_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub report: Option<ThreadReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<ChildRegistration>>")]
    pub running_child_registrations: Vec<ChildRegistration>,
    /// The run between `run.started` and `run.finished`, if any.
    pub active_run_id: Option<RunId>,
    /// The active run's `run.started` `at` (C5-25): set with `activeRunId` and cleared with it
    /// (`run.finished`, restart settlement). Absent-only; null is invalid; checkpoints written
    /// before this field read as absent, which means unknown while a run is active.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::IsoDateTime")]
    pub active_run_started_at: Option<crate::IsoDateTime>,
    /// Inputs carried by the active run's `run.started`.
    pub active_run_input_ids: Vec<InputId>,
    /// True once `run.accepted`, an `item.completed` or `request.opened` for the active run, or
    /// `input.delivered {as: turn, outcome: accepted}` for one of its inputs is folded (steer
    /// deliveries do not count). Restart settlement: true -> `interrupted`, false -> `unknown`.
    pub active_run_reached_engine: bool,
    /// Inputs accepted but not yet delivered, in order, with `input.changed` edits applied, so a
    /// client gets the whole queue from a checkpoint.
    pub queued_inputs: Vec<QueuedInput>,
    /// Inputs whose delivery is ambiguous, held by a resend request (one hold per run).
    pub held_inputs: Vec<HeldInputs>,
    /// Steers the engine accepted that are not settled yet (see the steer rules above). Omitted
    /// when empty; checkpoints written before this field read as empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<QueuedInput>>")]
    pub steered_inputs: Vec<QueuedInput>,
    /// Steers between their `input.steering` and the engine's answer (see the send-boundary rules
    /// above). Omitted when empty; checkpoints written before this field read as empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<QueuedInput>>")]
    pub pending_steers: Vec<QueuedInput>,
    /// The provider move waiting for its handoff item (see [PendingHandoff]). Absent when none;
    /// null is invalid; checkpoints written before this field read as none.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "PendingHandoff")]
    pub pending_handoff: Option<PendingHandoff>,
    /// Queued inputs the host admitted to start the next run right away (`input.accepted`
    /// `startsRun`), in acceptance order. Invariant: always a subset of `queuedInputs`; an id
    /// leaves this list with `input.changed` `startsRun: false` or `cancelled`, the `run.started`
    /// that carries it, and every transition that takes it out of `queuedInputs` (steering, a
    /// resend hold, its `input.delivered`). The store's restart settlement withdraws the ones
    /// whose run never started with `input.changed` `startsRun: false` lines. Omitted when empty;
    /// checkpoints written before this field read as empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<InputId>>")]
    pub starting_input_ids: Vec<InputId>,
    /// Requests still open (including `resend`), so the inbox renders without earlier lines.
    pub open_requests: Vec<RequestOpened>,
    /// Children started and not yet reported: the host's record of unreported children (restart
    /// reporting). Since goat2 9f5e8d8 `card.children` is derived from the child cards, not from this.
    pub running_child_ids: Vec<ThreadId>,
    /// Outcome of the last finished run, for the `failed` status after later events.
    pub last_run_outcome: Option<RunOutcome>,
    pub counters: FoldCounters,
    /// Store contract (implemented by the thread-store fold, goat2 2e8997e5efd):
    /// native history, keyed by (driver, subagentId). Each item.completed, including late
    /// items after run.finished, updates itemId, itemOrdinal, runId, status, title, task, model,
    /// childThreadId and last seq/at; firstItemId and first seq/at stay fixed. On run.finished the run's
    /// non-terminal entries become interrupted.
    /// Keep the newest 256 by lastSeq; count evictions saturating in nativeAgentsTruncated.
    /// The history lives in the in-memory fold and card.json, not the startup card index; the store
    /// restores it on first touch. A checkpoint line may carry it (stores up to lane A's
    /// checkpoint change) or leave it out; readers take the history from the fold, card.json or
    /// thread_caught_up, never from a checkpoint line, and a store that resumes from a checkpoint
    /// without it (nativeAgents, nativeAgentsTruncated and nativeAgentsFrom all absent) tracks
    /// from the next folded line (nativeAgentsFrom = that seq). Old data reads empty with
    /// nativeAgentsFrom absent. Tracking starts at the applied seq when first folded by the
    /// implementing store, or 1 for new threads. UI history is partial if nativeAgentsFrom is
    /// absent or > 1, or nativeAgentsTruncated > 0.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        with = "native_agent_fields::list"
    )]
    #[ts(optional, as = "Option<Vec<NativeAgentSummary>>")]
    #[schemars(with = "Vec<NativeAgentSummary>", length(max = 256))]
    pub native_agents: Vec<NativeAgentSummary>,
    #[serde(default, skip_serializing_if = "native_agent_fields::is_zero")]
    #[ts(optional, as = "Option<u32>")]
    pub native_agents_truncated: u32,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "native_agent_fields::seq_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub native_agents_from: Option<u64>,
}

/// A bounded projection of a provider-native subagent. Status is the enclosing
/// `TurnItem.status` (`turn_item.rs`, `TurnItemBody::Subagent`). Store contract: the thread-store
/// fold clamps title and task to 200 characters and model to 64 before serialization; readers
/// reject overlong values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeAgentSummary {
    pub driver: EngineDriver,
    #[serde(with = "native_agent_fields::id")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 256))]
    pub subagent_id: String,
    /// TurnItem id of the latest subagent item that updated this entry: the id a live
    /// `item_started` or a later `item.completed` for the same item carries. A subagent can
    /// span several items (spawn, input, wait); the ones between first and latest are not kept,
    /// so a client maps an older item through the loaded items. Absent in entries folded before
    /// this field; null is invalid; 1..=256 UTF-16 units like `subagentId`. The thread-store
    /// fold sets it on every update and leaves out an item id outside that bound.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "native_agent_fields::item_id"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(min = 1, max = 256))]
    pub item_id: Option<ItemId>,
    /// TurnItem id of the item that created this entry; fixed like `firstSeq`. Absent in
    /// entries folded before this field; null is invalid; bounded like `itemId`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "native_agent_fields::item_id"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(min = 1, max = 256))]
    pub first_item_id: Option<ItemId>,
    /// `TurnItem.ordinal` of the same latest item that sets `itemId`, `runId` and `lastSeq`, so
    /// a client can order a live item of the same run (which has an ordinal but no log seq)
    /// against this snapshot. The thread-store fold sets it on insert and on every update, also
    /// when that item's id is left out for being out of bound. Absent in entries folded before
    /// this field: the order against a live item is then unknown. Null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u32")]
    pub item_ordinal: Option<u32>,
    pub run_id: RunId,
    pub status: crate::TurnItemStatus,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "native_agent_fields::text200"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(max = 200))]
    pub title: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "native_agent_fields::text200"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(max = 200))]
    pub task: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "native_agent_fields::text64"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(max = 64))]
    pub model: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadId")]
    pub child_thread_id: Option<ThreadId>,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub first_seq: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub last_seq: u64,
    #[serde(with = "native_agent_fields::timestamp")]
    #[ts(as = "String")]
    #[schemars(with = "String", pattern(crate::serde_util::RFC3339_PATTERN))]
    pub first_at: String,
    #[serde(with = "native_agent_fields::timestamp")]
    #[ts(as = "String")]
    #[schemars(with = "String", pattern(crate::serde_util::RFC3339_PATTERN))]
    pub last_at: String,
}

pub(crate) mod native_agent_fields {
    use super::NativeAgentSummary;
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
    pub mod id {
        use super::*;
        fn valid(v: &str) -> bool {
            !v.is_empty() && v.encode_utf16().count() <= 256
        }
        pub fn serialize<S: Serializer>(v: &str, s: S) -> Result<S::Ok, S::Error> {
            if !valid(v) {
                return Err(ser::Error::custom("invalid subagent id"));
            }
            s.serialize_str(v)
        }
        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
            let v = String::deserialize(d)?;
            if !valid(&v) {
                return Err(de::Error::custom("invalid subagent id"));
            }
            Ok(v)
        }
    }
    pub mod item_id {
        use super::*;
        use crate::ItemId;
        pub fn serialize<S: Serializer>(v: &Option<ItemId>, s: S) -> Result<S::Ok, S::Error> {
            match v {
                Some(v) => super::id::serialize(v.as_str(), s),
                None => s.serialize_none(),
            }
        }
        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<ItemId>, D::Error> {
            super::id::deserialize(d).map(|v| Some(ItemId(v)))
        }
    }
    macro_rules! text {
        ($name:ident, $max:expr) => {
            pub mod $name {
                use super::*;
                pub fn serialize<S: Serializer>(
                    v: &Option<String>,
                    s: S,
                ) -> Result<S::Ok, S::Error> {
                    if v.as_ref().is_some_and(|x| x.chars().count() > $max) {
                        return Err(ser::Error::custom("text too long"));
                    }
                    v.serialize(s)
                }
                pub fn deserialize<'de, D: Deserializer<'de>>(
                    d: D,
                ) -> Result<Option<String>, D::Error> {
                    let v = String::deserialize(d)?;
                    if v.chars().count() > $max {
                        return Err(de::Error::custom("text too long"));
                    }
                    Ok(Some(v))
                }
            }
        };
    }
    text!(text200, 200);
    text!(text64, 64);
    pub mod timestamp {
        use super::*;
        pub fn serialize<S: Serializer>(v: &str, s: S) -> Result<S::Ok, S::Error> {
            if !crate::serde_util::is_rfc3339(v) {
                return Err(ser::Error::custom("invalid timestamp"));
            }
            s.serialize_str(v)
        }
        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
            let v = String::deserialize(d)?;
            if !crate::serde_util::is_rfc3339(&v) {
                return Err(de::Error::custom("invalid timestamp"));
            }
            Ok(v)
        }
    }
    pub mod list {
        use super::*;
        pub fn serialize<S: Serializer>(v: &[NativeAgentSummary], s: S) -> Result<S::Ok, S::Error> {
            if v.len() > 256 {
                return Err(ser::Error::custom("too many native agents"));
            }
            v.serialize(s)
        }
        pub fn deserialize<'de, D: Deserializer<'de>>(
            d: D,
        ) -> Result<Vec<NativeAgentSummary>, D::Error> {
            let v = Vec::<NativeAgentSummary>::deserialize(d)?;
            if v.len() > 256 {
                return Err(de::Error::custom("too many native agents"));
            }
            Ok(v)
        }
    }
    pub mod seq_opt {
        use super::*;
        pub fn serialize<S: Serializer>(v: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
            match v {
                Some(v) => crate::serde_util::safe_u64::serialize(v, s),
                None => s.serialize_none(),
            }
        }
        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
            crate::serde_util::safe_u64::deserialize(d).map(Some)
        }
    }
    pub fn is_zero(v: &u32) -> bool {
        *v == 0
    }
}

/// One queued (or held) input as it stands after `input.changed` edits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueuedInput {
    pub input_id: InputId,
    pub text: String,
    pub mode: InputMode,
    pub source: InputSource,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ChatAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<crate::ComposerContextRecord>>")]
    pub context_records: Vec<crate::ComposerContextRecord>,
    /// Lane A's store slice copies these from `input.accepted` and keeps them through checkpoints
    /// and compaction so a queued input delivered after a restart still gets its sender note.
    /// The thread-store fold copies them when it queues the input; every later move (steer,
    /// resend hold, return to the queue) keeps the whole entry. Absent on inputs accepted without
    /// them and in checkpoints written before C5-43b.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Actor")]
    pub created_by: Option<Actor>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadId")]
    pub sender_thread_id: Option<ThreadId>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "CreationSource")]
    pub creation_source: Option<CreationSource>,
    /// Copied from `input.accepted.modelOverride` and kept with the entry like the sender note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, as = "Option<crate::ReplyModelOverride>")]
    #[schemars(with = "Option<crate::ReplyModelOverride>")]
    pub model_override: Option<Box<crate::ReplyModelOverride>>,
}

/// Inputs held by a `resend` request. `request.resolved` outcome `resend` returns them to the
/// front of `queuedInputs`; `dropped` discards them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeldInputs {
    /// `resend:<runId>`.
    pub request_id: RequestId,
    pub run_id: RunId,
    pub inputs: Vec<QueuedInput>,
}

/// Running totals kept by the fold. Each at most [crate::limits::MAX_SAFE_WIRE_INTEGER].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FoldCounters {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub inputs: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub runs: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub items: u64,
}

/// `checkpoint`: card and fold as of this line, written at the end of every run.
/// Replay after a reset starts from the latest checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Checkpoint {
    /// The card with `appliedSeq` equal to this line's seq.
    pub card: ThreadCard,
    pub fold: Fold,
}

/// A `goat.jsonl` event line as a reader sees it: a known event, or a newer event type this build
/// does not know, which readers skip (format freeze rule: new event types are additive).
#[derive(Debug, Clone, PartialEq)]
pub enum ParsedLine {
    Known(Box<LogLine>),
    Unknown { v: u32, seq: u64, type_tag: String },
}

/// Parse one event line (not the header). Unknown `type` values become [ParsedLine::Unknown];
/// a known type with a bad payload is an error.
pub fn parse_log_line(text: &str) -> Result<ParsedLine, serde_json::Error> {
    let value: serde_json::Value = serde_json::from_str(text)?;
    let type_tag = value
        .get("type")
        .and_then(|t| t.as_str())
        .unwrap_or_default();
    if LogEvent::TYPE_TAGS.contains(&type_tag) {
        return serde_json::from_value(value).map(|line| ParsedLine::Known(Box::new(line)));
    }
    #[derive(Deserialize)]
    struct Envelope {
        v: u32,
        #[serde(with = "crate::serde_util::safe_u64")]
        seq: u64,
        #[serde(rename = "type")]
        type_tag: String,
    }
    let envelope: Envelope = serde_json::from_value(value)?;
    Ok(ParsedLine::Unknown {
        v: envelope.v,
        seq: envelope.seq,
        type_tag: envelope.type_tag,
    })
}

crate::open_enum! {
    pub enum NotificationSource {
    Session => "session",
    Fallback => "fallback",
    Fixed => "fixed",
    /// The bot work watchdog (a stalled worker).
    Watchdog => "watchdog",
    }
}

fn nullable_rfc3339<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<String>>, D::Error> {
    let value = <Option<String> as serde::Deserialize>::deserialize(d)?;
    if value
        .as_deref()
        .is_some_and(|s| !crate::serde_util::is_rfc3339(s))
    {
        return Err(serde::de::Error::custom("not an RFC 3339 timestamp"));
    }
    Ok(Some(value))
}

fn is_false(v: &bool) -> bool {
    !*v
}
