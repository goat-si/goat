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
    /// `goal.updated` or a checkpoint holding a goal ([LogEvent::line_version] sets it).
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
    #[serde(rename = "input.steer_read")]
    InputSteerRead(InputSteerRead),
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
    #[serde(rename = "session.cleared")]
    SessionCleared(SessionCleared),
    #[serde(rename = "branch.switched")]
    BranchSwitched(Box<crate::BranchSwitched>),
    #[serde(rename = "google_workspace.data")]
    GoogleWorkspaceData(GoogleWorkspaceData),
    #[serde(rename = "bot_exchange.changed")]
    BotExchangeChanged(Box<crate::BotExchangeChanged>),
}

impl LogEvent {
    /// Every wire `type` tag, in declaration order.
    pub const TYPE_TAGS: [&'static str; 23] = [
        "goal.updated",
        "thread.created",
        "thread.changed",
        "input.accepted",
        "input.changed",
        "input.delivered",
        "input.steering",
        "input.steer_read",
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
        "session.cleared",
        "branch.switched",
        "google_workspace.data",
        "bot_exchange.changed",
    ];

    /// The wire `type` tag.
    pub fn type_tag(&self) -> &'static str {
        match self {
            Self::GoalUpdated(_) => "goal.updated",
            Self::ThreadCreated(_) => "thread.created",
            Self::ThreadChanged(_) => "thread.changed",
            Self::InputAccepted(_) => "input.accepted",
            Self::InputChanged(_) => "input.changed",
            Self::InputDelivered(_) => "input.delivered",
            Self::InputSteering(_) => "input.steering",
            Self::InputSteerRead(_) => "input.steer_read",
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
            Self::SessionCleared(_) => "session.cleared",
            Self::BranchSwitched(_) => "branch.switched",
            Self::GoogleWorkspaceData(_) => "google_workspace.data",
            Self::BotExchangeChanged(_) => "bot_exchange.changed",
        }
    }

    /// The `v` a line carrying this event is written with: highest active fence wins
    /// (`BRANCH_LINE_VERSION` > `SESSION_CLEARED_LINE_VERSION` > `GOAL_LINE_VERSION` >
    /// `PROVIDER_SWITCHED_LINE_VERSION` > `LOG_FORMAT_VERSION`).
    pub fn line_version(&self) -> u32 {
        match self {
            Self::BranchSwitched(_) => crate::limits::BRANCH_LINE_VERSION,
            Self::Checkpoint(c) if c.fold.branch_state.is_some() => {
                crate::limits::BRANCH_LINE_VERSION
            }
            Self::SessionCleared(_) => crate::limits::SESSION_CLEARED_LINE_VERSION,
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
            Self::InputSteerRead(e) => Some(&e.run_id),
            Self::RunStarted(e) => Some(&e.run_id),
            Self::RunAccepted(e) => Some(&e.run_id),
            Self::ItemCompleted(e) => Some(&e.run_id),
            Self::RequestOpened(e) => e.run_id.as_ref(),
            Self::RunFinished(e) => Some(&e.run_id),
            Self::UserNotified(e) => e.run_id.as_ref(),
            _ => None,
        }
    }
}

mod input_events;
mod run_events;
mod thread_events;
pub use input_events::*;
pub use run_events::*;
use thread_events::present_request_hash;
pub use thread_events::*;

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
    /// Google Workspace connectors whose data this thread holds, sorted. Empty means none; absent
    /// means unknown (the thread is older than this field), so the host looks through its log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub google_workspace_connectors: Option<Vec<String>>,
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
    /// The run `lastRunOutcome` belongs to: the newest turn that finished, whatever its outcome,
    /// restart settlement included. Absent-only; null is invalid; checkpoints and card files
    /// written before this field read as absent, which means unknown.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "RunId")]
    pub last_settled_turn_id: Option<RunId>,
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
    /// O(1) active-branch and pending-carryover fold state. Absent on linear threads; null is
    /// invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::BranchFoldState")]
    pub branch_state: Option<crate::BranchFoldState>,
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
    /// The message this input quotes. The host gives the model its whole text at delivery; `text` stays what the
    /// person wrote. Absent on inputs without a quote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, as = "Option<crate::QuotedMessage>")]
    #[schemars(with = "Option<crate::QuotedMessage>")]
    pub quoted_message: Option<Box<crate::QuotedMessage>>,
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
    /// The main bot's own proactive briefing or nudge.
    Proactive => "proactive",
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
