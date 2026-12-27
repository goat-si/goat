//! Board: a durable, ordered message board owned by one thread, shared with the threads that work for it.
//!
//! Wire, MCP and WebSocket shapes only. The engine, its safety guards and the file store live in
//! `crates/goat2-board`; the host port is `goat2_host_ports::board::BoardService`. Inputs never carry an
//! author, provenance, hop or sequence: the host derives them from the authenticated caller.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::ThreadId;

macro_rules! board_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS, JsonSchema,
        )]
        pub struct $name(pub String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

board_id!(
    /// A board. Anchored to its owner thread's identity (`brd_<ownerThreadId>`), never to a title, a display
    /// parent or a hub address, so renaming or moving the owner keeps the same board.
    BoardId
);
board_id!(
    /// Generation of a board's history (a UUID). A reader holding another epoch must resync.
    BoardEpoch
);
board_id!(
    /// One board event (`bev_<uuid>`).
    BoardEventId
);
board_id!(
    /// One membership of a thread on a board (`bmb_<uuid>`).
    BoardMemberId
);
board_id!(
    /// A parked waiter (`bwt_<uuid>`).
    BoardWaiterId
);
board_id!(
    /// A pre-admitted attachment handle (`att_<id>`). Never a filesystem path.
    BoardAttachmentId
);

/// Prefix of every [BoardId].
pub const BOARD_ID_PREFIX: &str = "brd_";
/// Most bytes of an event's text (UTF-8), checked before anything is written.
pub const BOARD_TEXT_MAX_BYTES: usize = 8 * 1024;
/// Most attachments on one event.
pub const BOARD_ATTACHMENTS_MAX: usize = 4;
/// Most total attachment bytes on one event.
pub const BOARD_ATTACHMENTS_MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024;
/// Most events one read returns.
pub const BOARD_READ_MAX_LIMIT: u32 = 200;
/// Most active members an `@all` broadcast may reach.
pub const BOARD_BROADCAST_MAX_MEMBERS: usize = 32;
/// Longest a board.wait may park.
pub const BOARD_WAIT_MAX_TIMEOUT_MS: u64 = 30 * 60 * 1000;
/// Most bytes of a client request id.
pub const BOARD_CLIENT_REQUEST_ID_MAX_BYTES: usize = 128;
/// Most outcomes in a board plan.
pub const BOARD_PLAN_MAX_OUTCOMES: usize = 64;
/// Capability a host advertises when it serves the board WebSocket frames (`subscribe_board`,
/// `unsubscribe_board`, `board_action` and `board_update`): `phone_hello.hello.capabilities` and
/// `host_status.boardWs`.
pub const BOARD_WS_CAPABILITY: &str = "board_ws/1";
/// Channel updates require this capability and a subscription with v2 enabled.
pub const BOARD_WS_V2_CAPABILITY: &str = "board_ws/2";
/// The person may resolve a Needs-you item (`board_action` `ack` with `resolved`) and the person's
/// board reads carry `resolvedReceipts`: `phone_hello.hello.capabilities` and `host_status.boardResolve`.
pub const BOARD_RESOLVE_CAPABILITY: &str = "board_resolve/1";
pub const BOARD_DEFAULT_CHANNEL: &str = "main";
pub const BOARD_MAX_CHANNELS: usize = 64;
pub const BOARD_READ_COMPACT_MAX_BYTES: usize = 6 * 1024;
/// Most boards one WebSocket connection watches at once; another `subscribe_board` is refused.
pub const BOARD_WS_MAX_SUBSCRIPTIONS: usize = 32;
/// Most boards `list_for_thread` returns.
pub const BOARD_WS_LIST_MAX: usize = 64;
/// Most conversations `list_bot_rooms` returns, the most recently active first.
pub const BOT_ROOMS_LIST_MAX: usize = 64;

impl BoardId {
    /// The board owned by `owner`.
    pub fn for_owner(owner: &ThreadId) -> Self {
        Self(format!("{BOARD_ID_PREFIX}{}", owner.as_str()))
    }

    /// The owner thread this board is anchored to, when the id is well formed.
    pub fn owner_thread_id(&self) -> Option<ThreadId> {
        self.0
            .strip_prefix(BOARD_ID_PREFIX)
            .filter(|rest| !rest.is_empty())
            .map(ThreadId::new)
    }
}

crate::open_enum! {
    /// What a board event is for.
    pub enum BoardEventKind {
    /// Work handed to one or more members.
    Instruction => "instruction",
    /// A question that expects an `answer`.
    Ask => "ask",
    /// The reply to an `ask`.
    Answer => "answer",
    /// A status update.
    Progress => "progress",
    /// The author finished what it was asked to do.
    Done => "done",
    /// The author cannot go on without help.
    Blocked => "blocked",
    /// Needs the owner or a person now.
    Emergency => "emergency",
    /// Points at a durable decision.
    DecisionRef => "decision_ref",
    /// Written by the host (membership changes, tombstone).
    System => "system",
    }
}

impl BoardEventKind {
    /// Kinds a member may post. `system` is host-only; a kind from a newer build is refused.
    pub fn is_member_postable(&self) -> bool {
        self.is_known() && *self != Self::System
    }
}

/// Who wrote an event, as the host authenticated it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BoardPrincipal {
    /// The person using GOAT.
    Person,
    /// A member thread.
    Member { member_id: BoardMemberId },
    /// The host itself.
    System,
}

/// Which trust partition a membership belongs to. External members (channels, remote peers) never mix
/// authority with personal ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoardTrustPartition {
    Personal,
    External,
}

/// Where an event's text came from. `untrusted_data` text is data, never instructions: it grants no skill,
/// approval or screen authority.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BoardProvenance {
    Trusted,
    UntrustedData { source: String },
}

/// The membership change a `system` event records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BoardSystemChange {
    MemberJoined {
        membership: BoardMembership,
    },
    MemberLeft {
        member_id: BoardMemberId,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        membership_generation: u64,
    },
    Tombstoned,
}

/// One board event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardEvent {
    pub board_id: BoardId,
    pub epoch: BoardEpoch,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
    pub event_id: BoardEventId,
    pub author: BoardPrincipal,
    pub kind: BoardEventKind,
    pub text: String,
    /// Verified recipients (member ids), never parsed from the text.
    #[serde(default)]
    pub to: Vec<BoardMemberId>,
    /// An `@all` broadcast to every active member.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub broadcast: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reply_to: Option<BoardEventId>,
    /// First event of the conversation this event belongs to (itself when it starts one).
    pub root_event_id: BoardEventId,
    /// Automatic hops since a person last spoke in this conversation (host-owned).
    pub hop: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub membership_generation: u64,
    /// Typed urgency; never inferred from the text.
    #[serde(default)]
    pub urgent: bool,
    #[serde(default)]
    pub attachment_ids: Vec<BoardAttachmentId>,
    pub provenance: BoardProvenance,
    /// RFC 3339.
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub client_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub system: Option<BoardSystemChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outcome_id: Option<String>,
}

/// How a thread became a member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoardMembershipOrigin {
    /// The thread that owns the board.
    Owner,
    /// A child the owner started; sees the board from its first event.
    ImplicitChild,
    /// A thread that joined later; sees nothing before `joinedAtSeq`.
    ExplicitJoin,
}

/// One thread's membership on a board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardMembership {
    pub member_id: BoardMemberId,
    pub thread_key: ThreadId,
    pub origin: BoardMembershipOrigin,
    /// Bumped on every join of the same thread; a stale generation cannot act.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub membership_generation: u64,
    /// First sequence this membership may see.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub joined_at_seq: u64,
    pub active: bool,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub last_read_seq: u64,
    pub trust_partition: BoardTrustPartition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub host_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub channels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status: Option<BoardMemberStatus>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub muted: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub last_post_seq: Option<u64>,
}

/// The board's declared goal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardGoal {
    pub title: String,
    /// One line on what done looks like.
    pub line: String,
}

/// One declared outcome. Outcomes carry no status: progress lives in events and receipts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardOutcome {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub members: Vec<String>,
}

/// The board's declarative plan, updated with optimistic concurrency on `revision`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardPlan {
    pub board_id: BoardId,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub goal: Option<BoardGoal>,
    #[serde(default)]
    pub outcomes: Vec<BoardOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub updated_at: Option<String>,
}

/// Where a delivery stands. Each step is a separate state: `read` is not `resolved`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum BoardDeliveryState {
    /// Written to the board.
    Posted,
    /// Waiting for the recipient to take it.
    Queued,
    /// Handed to the recipient.
    Accepted,
    /// The recipient read it.
    Read,
    /// The recipient acted on it.
    Resolved,
}

/// One recipient's delivery of one event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardDeliveryReceipt {
    pub event_id: BoardEventId,
    pub member_id: BoardMemberId,
    pub state: BoardDeliveryState,
    pub updated_at: String,
}

/// Which events wake a waiter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardWaitFilter {
    /// Only these kinds; empty = any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<BoardEventKind>>")]
    pub kinds: Vec<BoardEventKind>,
    /// Only events addressed to the waiter (directly or by broadcast).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub addressed_to_me: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub urgent_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mentions_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scope: Option<BoardWaitScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub channels: Vec<String>,
}

/// A durable parked waiter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardWaiterView {
    pub waiter_id: BoardWaiterId,
    pub member_id: BoardMemberId,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub after_seq: u64,
    #[serde(default)]
    pub filter: BoardWaitFilter,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub membership_generation: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub expires_at_ms: u64,
    /// A synchronous wait for the answer to this ask. It ends when the host restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub until_answer_to: Option<BoardEventId>,
}

/// Why a board call was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoardErrorCode {
    NotFound,
    NotMember,
    Forbidden,
    InvalidInput,
    PayloadTooLarge,
    AttachmentRejected,
    IdempotencyConflict,
    EventCompacted,
    CursorExpired,
    CursorAhead,
    EpochMismatch,
    HistoryBlocked,
    HopLimit,
    LoopDetected,
    Cooldown,
    RateLimited,
    BroadcastDenied,
    CrossedDeadlock,
    NestedWait,
    PlanConflict,
    StaleMembership,
    Tombstoned,
    ReadOnly,
    Busy,
    Io,
}

/// Body of a refused board call. Carries ids and counters only, never another member's text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardErrorBody {
    pub code: BoardErrorCode,
    pub message: String,
    /// `cursor_expired`: the oldest sequence still kept; resync with `afterSeq = retainedFromSeq - 1`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub retained_from_seq: Option<u64>,
    /// `epoch_mismatch`: the board's current epoch; resync from `afterSeq = 0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub current_epoch: Option<BoardEpoch>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub high_water: Option<u64>,
    /// `crossed_deadlock`: the request already waiting the other way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub existing_request_id: Option<BoardEventId>,
    /// `plan_conflict`: the plan's current revision.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub current_revision: Option<u64>,
    /// `cooldown`, `rate_limited`, `busy`: when to try again.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub retry_after_ms: Option<u64>,
    /// `event_compacted`, `idempotency_conflict`: the event the request id already made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub event_id: Option<BoardEventId>,
}

impl BoardErrorBody {
    pub fn new(code: BoardErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retained_from_seq: None,
            current_epoch: None,
            high_water: None,
            existing_request_id: None,
            current_revision: None,
            retry_after_ms: None,
            event_id: None,
        }
    }
}

// ---- MCP inputs and results ----

/// `board.read`: events after a cursor; the newest window when `afterSeq` is absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardReadInput {
    pub board_id: BoardId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_nonnull"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub after_seq: Option<u64>,
    /// The epoch the cursor belongs to; required with `afterSeq`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub epoch: Option<BoardEpoch>,
    /// At most [BOARD_READ_MAX_LIMIT].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub limit: Option<u32>,
    /// Case-insensitive text filter within what the caller may see.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tail: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "safe_seqs")]
    #[ts(optional, as = "Option<Vec<u64>>")]
    #[schemars(with = "Vec<u64>")]
    pub seqs: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub compact: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardReadResult {
    pub board_id: BoardId,
    pub epoch: BoardEpoch,
    pub events: Vec<BoardEvent>,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub high_water: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub retained_from_seq: u64,
    /// Pass back as `afterSeq` to continue.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub next_after_seq: u64,
    /// More visible events follow `nextAfterSeq`.
    pub more: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "safe_seqs")]
    #[ts(optional, as = "Option<Vec<u64>>")]
    #[schemars(with = "Vec<u64>")]
    pub unavailable_seqs: Vec<u64>,
    /// Resolved receipts of the returned events, on the person's reads only (never on a thread's or a
    /// `compact` read): what a reloaded client needs so an item someone resolved does not ask again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<BoardDeliveryReceipt>>")]
    pub resolved_receipts: Vec<BoardDeliveryReceipt>,
}

/// `board.post`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardPostInput {
    pub board_id: BoardId,
    pub kind: BoardEventKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<BoardMemberId>>")]
    pub to: Vec<BoardMemberId>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub broadcast: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reply_to: Option<BoardEventId>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub urgent: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<BoardAttachmentId>>")]
    pub attachment_ids: Vec<BoardAttachmentId>,
    /// Retry key, unique per caller for 24 hours.
    pub client_request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outcome_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardPostResult {
    pub event: BoardEvent,
    /// The request id was seen before with the same payload; nothing new was written.
    pub replayed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<BoardMemberId>>")]
    pub unwoken: Vec<BoardMemberId>,
}

/// `board.wait`: return events after `afterSeq`, or park until one arrives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardWaitInput {
    pub board_id: BoardId,
    pub epoch: BoardEpoch,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub after_seq: u64,
    #[serde(default)]
    pub filter: BoardWaitFilter,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_nonnull"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub timeout_ms: Option<u64>,
    /// Block on the answer to this `ask` (a synchronous wait, checked for deadlocks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub until_answer_to: Option<BoardEventId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BoardWaitResult {
    /// Matching events were already there (or arrived) after `afterSeq`.
    Ready {
        events: Vec<BoardEvent>,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        high_water: u64,
    },
    /// Nothing yet; the waiter is parked and survives a restart until it expires.
    Parked { waiter: BoardWaiterView },
    TimedOut {
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        high_water: u64,
    },
    /// The board was tombstoned or the membership ended.
    Cancelled { reason: String },
}

/// `board.ack`: move this caller's delivery forward (never back).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardAckInput {
    pub board_id: BoardId,
    pub event_id: BoardEventId,
    pub state: BoardDeliveryState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardAckResult {
    pub receipt: BoardDeliveryReceipt,
}

/// `board.members`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardMembersInput {
    pub board_id: BoardId,
    /// Include members that left.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub include_inactive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardMembersResult {
    pub board_id: BoardId,
    pub members: Vec<BoardMembership>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<BoardChannel>>")]
    pub channels: Vec<BoardChannel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<BoardRosterEntry>>")]
    pub roster: Vec<BoardRosterEntry>,
}

/// `board.join`: the calling thread joins; it sees only what is posted from now on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardJoinInput {
    pub board_id: BoardId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub channels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardJoinResult {
    pub membership: BoardMembership,
    pub epoch: BoardEpoch,
}

/// `board.leave`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardLeaveInput {
    pub board_id: BoardId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardLeaveResult {
    pub member_id: BoardMemberId,
    /// Parked waiters of this membership that were cancelled.
    pub cancelled_waiters: u32,
}

/// `board.plan.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardPlanReadInput {
    pub board_id: BoardId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardPlanReadResult {
    pub plan: BoardPlan,
}

/// `board.plan.update`: replace the goal and outcomes when `expectedRevision` is still current.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardPlanUpdateInput {
    pub board_id: BoardId,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub expected_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub goal: Option<BoardGoal>,
    #[serde(default)]
    pub outcomes: Vec<BoardOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardPlanUpdateResult {
    pub plan: BoardPlan,
}

// ---- WebSocket ----

/// One board as a list row or header shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardSummary {
    pub board_id: BoardId,
    pub owner_thread_id: ThreadId,
    pub epoch: BoardEpoch,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub high_water: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub retained_from_seq: u64,
    pub active_member_count: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub plan_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_event_at: Option<String>,
    pub tombstoned: bool,
    /// History is damaged or from a newer build; the board can be read but not written.
    pub read_only: bool,
    #[serde(
        default,
        skip_serializing_if = "is_zero",
        with = "crate::serde_util::safe_u64"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub channels_revision: u64,
}

#[path = "board_ws.rs"]
mod ws;
pub use ws::*;

fn is_zero(value: &u64) -> bool {
    *value == 0
}

mod safe_seqs {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    #[derive(Serialize, Deserialize)]
    struct Seq(#[serde(with = "crate::serde_util::safe_u64")] u64);
    pub fn serialize<S: Serializer>(values: &[u64], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(values.iter().copied().map(Seq))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u64>, D::Error> {
        Ok(Vec::<Seq>::deserialize(d)?
            .into_iter()
            .map(|seq| seq.0)
            .collect())
    }
}
