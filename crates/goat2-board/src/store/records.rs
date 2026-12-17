//! Journal record and snapshot shapes. board.jsonl is authoritative; state.json and plan.json are derived
//! and rebuilt from it.

use std::collections::HashMap;

use goat2_contracts::{
    BoardDeliveryReceipt, BoardEpoch, BoardEvent, BoardEventId, BoardMemberId, BoardPlan,
    BoardTrustPartition, BoardWaiterId, BoardWaiterView, ThreadId,
};
use serde::{Deserialize, Serialize};

use crate::broadcast::BroadcastGuard;
use crate::loop_guard::LoopGuard;
use crate::state::BoardState;
use crate::wake::BoardEffectiveWakePolicy;

/// Current record and snapshot format.
pub const FORMAT_VERSION: u64 = 1;
/// The snapshot version once a board holds a person resolution ([RecordBody::PersonResolved]). A store
/// that predates it refuses the snapshot (a future format: read-only) instead of skipping the record
/// during recovery and then stopping its journal scans there, which would hide every later event.
pub const SNAPSHOT_PERSON_RESOLVED_VERSION: u64 = 2;
/// A snapshot is written after this many committed records.
pub const SNAPSHOT_EVERY: u64 = 256;
/// One sparse seq -> byte offset entry every this many events.
pub const OFFSET_STRIDE: u64 = 64;

/// One journal line after the header.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub v: u64,
    pub pos: u64,
    /// Alias releases need a replayable clock even when no event was posted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_at_ms: Option<u64>,
    #[serde(flatten)]
    pub body: RecordBody,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RecordBody {
    Channel {
        delta: ChannelDelta,
    },
    /// A board event. Membership changes and the tombstone are host-written system events.
    Event {
        seq: u64,
        at_ms: u64,
        principal_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload_hash: Option<String>,
        /// True when v2 committed a non-owner `done` event that latches auto-mute; absent in v1
        /// journals so legacy snapshots and legacy journal tails recover to identical mute state.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        auto_mute: bool,
        event: Box<BoardEvent>,
    },
    /// A delivery moved forward.
    Receipt {
        receipt: BoardDeliveryReceipt,
    },
    /// The person resolved an event (`board.ack` from the person), shown as the owner membership's
    /// resolved receipt. Indexed apart from deliveries ([crate::state::EventIndex::person_resolved]) so
    /// it never adds a recipient, a pending delivery or an `untilAnswerTo` target. Its own kind: a build
    /// that predates it fails to decode the record and opens the board read-only, never replays it
    /// as a member's delivery receipt.
    PersonResolved {
        receipt: BoardDeliveryReceipt,
    },
    /// A waiter parked.
    WaiterParked {
        waiter: BoardWaiterView,
    },
    /// A waiter ended (ready, expired, left, restart).
    WaiterClosed {
        waiter_id: BoardWaiterId,
        reason: String,
    },
    /// The plan's new revision, in full.
    Plan {
        plan: BoardPlan,
    },
    /// The board's effective wake policy changed (no `thread_key`), or one member thread's policy was
    /// pinned (an explicit request to be woken by that thread's results pins `always`).
    WakePolicy {
        policy: BoardEffectiveWakePolicy,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_key: Option<ThreadId>,
    },
}

/// What a client request id already produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdempotencyEntry {
    pub payload_hash: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unwoken: Vec<BoardMemberId>,
    pub event_id: BoardEventId,
    pub seq: u64,
    pub at_ms: u64,
}

/// state.json: everything derived from the journal up to [Snapshot::applied_pos].
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub v: u64,
    pub journal_id: String,
    pub epoch: BoardEpoch,
    pub applied_pos: u64,
    pub applied_offset: u64,
    pub retained_from_seq: u64,
    pub partition: BoardTrustPartition,
    pub wake: BoardEffectiveWakePolicy,
    pub owner_member: Option<BoardMemberId>,
    pub state: BoardState,
    pub plan: BoardPlan,
    pub thread_generations: HashMap<ThreadId, u64>,
    pub idempotency: Vec<(String, String, IdempotencyEntry)>,
    pub loop_guard: LoopGuard,
    pub broadcast: BroadcastGuard,
    pub offsets: Vec<(u64, u64)>,
    pub last_event_at: Option<String>,
    /// Member threads whose results follow their own policy (see [RecordBody::WakePolicy]).
    #[serde(default)]
    pub thread_wake: HashMap<ThreadId, BoardEffectiveWakePolicy>,
}

/// plan.json: the current plan, for readers that do not open the journal.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanFile {
    pub v: u64,
    pub plan: BoardPlan,
}

/// Channel and member changes replay in journal order, independently of event sequence.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum ChannelDelta {
    Create {
        channel: goat2_contracts::BoardChannel,
    },
    Archive {
        name: String,
    },
    Subscribe {
        name: String,
        member_id: BoardMemberId,
    },
    Unsubscribe {
        name: String,
        member_id: BoardMemberId,
    },
    SetAlias {
        member_id: BoardMemberId,
        alias: Option<String>,
    },
    SetMuted {
        member_id: BoardMemberId,
        muted: bool,
    },
    SetHostName {
        member_id: BoardMemberId,
        host_name: Option<String>,
    },
}
