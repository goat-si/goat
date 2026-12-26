//! Board WebSocket action/update types and Board v2 channel/roster types.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{
    BoardAckInput, BoardAckResult, BoardDeliveryReceipt, BoardErrorBody, BoardEvent, BoardEventId,
    BoardId, BoardJoinInput, BoardJoinResult, BoardLeaveInput, BoardLeaveResult, BoardMemberId,
    BoardMembersInput, BoardMembersResult, BoardMembership, BoardPlan, BoardPlanReadInput,
    BoardPlanReadResult, BoardPlanUpdateInput, BoardPlanUpdateResult, BoardPostInput,
    BoardPostResult, BoardReadInput, BoardReadResult, BoardSummary,
};
use crate::ids::{BotId, ThreadId};

/// A board action a client sends over the WebSocket. Same rules as the MCP tool of the same name.
///
/// The WebSocket caller is the person (a desktop window or a paired phone), never a thread: `join`
/// and `leave` act for the calling thread, so they are refused there. `ack` from the person resolves
/// an item that needs the person (`state: resolved` only, [crate::BOARD_RESOLVE_CAPABILITY]).
/// `join_thread` is the person's explicit hand-off of one thread onto a board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BoardWsAction {
    Channel {
        input: BoardChannelInput,
    },
    Post {
        input: BoardPostInput,
    },
    Ack {
        input: BoardAckInput,
    },
    Join {
        input: BoardJoinInput,
    },
    Leave {
        input: BoardLeaveInput,
    },
    PlanUpdate {
        input: BoardPlanUpdateInput,
    },
    /// `board.read` as the person: every event, members' pre-join history included.
    Read {
        input: BoardReadInput,
    },
    Members {
        input: BoardMembersInput,
    },
    PlanRead {
        input: BoardPlanReadInput,
    },
    /// The board's summary, or none when the owner never created one (nothing is created).
    Summary {
        board_id: BoardId,
    },
    /// The boards a thread owns or is an active member of.
    ListForThread {
        thread_id: ThreadId,
    },
    /// The conversations two or more of this host's bots share, for the Bot Home list on every
    /// client. Reads only.
    ListBotRooms {},
    /// The person enrols `threadId` on the board as an explicit member: it sees only what is posted
    /// from its join on (`joinedAtSeq = highWater + 1`). Both threads must exist on this host and share
    /// a trust partition; the owner's board is created when it has none yet. Moving a thread under
    /// another never enrols it by itself.
    JoinThread {
        board_id: BoardId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        alias: Option<String>,
        thread_id: ThreadId,
    },
    /// Board roster status, unread counts, and deterministic 0-token stall diagnosis.
    Status {
        board_id: BoardId,
    },
    /// Explicit operator/CLI wake doorbell for the board owner or a named member.
    Wake {
        input: BoardWakeInput,
    },
}

impl BoardWsAction {
    /// The board the action names, when it names one.
    pub fn board_id(&self) -> Option<&BoardId> {
        match self {
            Self::Channel { input } => Some(&input.board_id),
            Self::Post { input } => Some(&input.board_id),
            Self::Ack { input } => Some(&input.board_id),
            Self::Join { input } => Some(&input.board_id),
            Self::Leave { input } => Some(&input.board_id),
            Self::PlanUpdate { input } => Some(&input.board_id),
            Self::Read { input } => Some(&input.board_id),
            Self::Members { input } => Some(&input.board_id),
            Self::PlanRead { input } => Some(&input.board_id),
            Self::Summary { board_id }
            | Self::JoinThread { board_id, .. }
            | Self::Status { board_id } => Some(board_id),
            Self::Wake { input } => Some(&input.board_id),
            Self::ListForThread { .. } | Self::ListBotRooms {} => None,
        }
    }

    /// Whether the action changes a board (a paired phone needs its operate scope for it).
    pub fn is_mutation(&self) -> bool {
        if let Self::Channel { input } = self {
            return input.op != BoardChannelOp::List;
        }
        matches!(
            self,
            Self::Post { .. }
                | Self::Ack { .. }
                | Self::Join { .. }
                | Self::Leave { .. }
                | Self::PlanUpdate { .. }
                | Self::JoinThread { .. }
                | Self::Wake { .. }
        )
    }
}

/// One board a thread belongs to, as `list_for_thread` returns it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardThreadBoard {
    pub summary: BoardSummary,
    pub membership: BoardMembership,
}

/// Answer to `list_for_thread`: the thread's own board first, then the boards it joined, by board id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardThreadBoards {
    pub thread_id: ThreadId,
    pub boards: Vec<BoardThreadBoard>,
    /// More than [super::BOARD_WS_LIST_MAX] boards matched; the rest were left out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub truncated: bool,
}

/// One conversation several bots share, as `list_bot_rooms` returns it. It holds no title, preview or
/// read state: the owner thread`s card already carries them (`title`, `latestAnswerExcerpt`,
/// `updatedAt`, `unread`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotRoom {
    pub board_id: BoardId,
    pub owner_thread_id: ThreadId,
    /// Two or more different bots with an active membership. The owner thread`s bot comes first
    /// when it has one, then the others in the order they joined.
    pub bot_ids: Vec<BotId>,
    /// RFC 3339 time of the board`s last event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_event_at: Option<String>,
}

/// Answer to `list_bot_rooms`: the most recently active conversation first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotRooms {
    pub rooms: Vec<BotRoom>,
    /// More than [super::BOT_ROOMS_LIST_MAX] conversations matched and the oldest were left out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub truncated: bool,
}

/// Answer to a `board_action` (`commandResult.value.boardAction`), tagged like the action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BoardWsActionResult {
    Channel {
        result: Box<BoardChannelResult>,
    },
    Post {
        result: Box<BoardPostResult>,
    },
    Ack {
        result: Box<BoardAckResult>,
    },
    Join {
        result: Box<BoardJoinResult>,
    },
    Leave {
        result: Box<BoardLeaveResult>,
    },
    PlanUpdate {
        result: Box<BoardPlanUpdateResult>,
    },
    Read {
        result: Box<BoardReadResult>,
    },
    Members {
        result: Box<BoardMembersResult>,
    },
    PlanRead {
        result: Box<BoardPlanReadResult>,
    },
    Summary {
        board_id: BoardId,
        /// Absent when the owner never created a board.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        summary: Option<Box<BoardSummary>>,
    },
    ListForThread {
        result: Box<BoardThreadBoards>,
    },
    ListBotRooms {
        result: Box<BotRooms>,
    },
    JoinThread {
        result: Box<BoardJoinResult>,
    },
    Status {
        result: Box<BoardStatusResult>,
    },
    Wake {
        result: Box<BoardWakeResult>,
    },
}

/// Answer to `subscribe_board` (`commandResult.value.boardSubscription`). `board_update` frames for
/// the board follow it, each after `afterSeq`; a failed subscribe answers a `command_result` error whose
/// `reason` is the board error code and whose `details` is the [BoardErrorBody].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardSubscription {
    pub board_id: BoardId,
    /// Absent when the owner has not created the board yet (nothing is created); updates start once it
    /// exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<BoardSummary>,
    /// Events after this sequence (and the given epoch) arrive as `board_update` frames: the
    /// subscribe's `afterSeq`, or the board's high water when none was given.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub after_seq: u64,
}

/// A change the host pushes to clients watching a board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BoardUpdate {
    Channels {
        board_id: BoardId,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        revision: u64,
        channels: Vec<BoardChannel>,
    },
    Event {
        event: Box<BoardEvent>,
    },
    Member {
        membership: BoardMembership,
    },
    Receipt {
        board_id: BoardId,
        receipt: BoardDeliveryReceipt,
    },
    Plan {
        plan: BoardPlan,
    },
    Summary {
        summary: BoardSummary,
    },
    /// The live view lost its place (history compacted past it, or the board's epoch changed). No
    /// more updates follow on this subscription: read again and subscribe with a new cursor.
    Resync {
        board_id: BoardId,
        error: BoardErrorBody,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoardMemberStatus {
    Working,
    Waiting,
    Done,
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoardWaitScope {
    Doorbell,
    Mentions,
    Authority,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoardChannelOp {
    Create,
    Subscribe,
    Unsubscribe,
    List,
    Archive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardChannel {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub topic: Option<String>,
    pub archived: bool,
    pub subscribers: Vec<BoardMemberId>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardChannelInput {
    pub board_id: BoardId,
    pub op: BoardChannelOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub topic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub member_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub include_archived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardChannelResult {
    pub board_id: BoardId,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub channels_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub channel: Option<BoardChannel>,
    pub channels: Vec<BoardChannel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardRosterEntry {
    pub member_id: BoardMemberId,
    pub thread_key: ThreadId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub host_name: Option<String>,
    pub status: BoardMemberStatus,
    pub muted: bool,
    pub channels: Vec<String>,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub last_read_seq: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub last_post_seq: Option<u64>,
    pub active: bool,
}

/// Deterministic stall class detected by the host-native 0-token board watchdog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoardStallClass {
    /// Unaddressed result (`done`/`blocked`/`ask`) posted after the owner's `lastReadSeq`.
    UnaddressedResult,
    /// Owner went idle with unread actionable posts (`emergency`/`blocked`/`urgent`/addressed).
    OwnerUnreadActionable,
    /// Addressed `@member` `instruction` or `ask` where the idle member's `lastPostSeq < event.seq`.
    UnansweredAddressed,
    /// All active members are idle/waiting with parked waiters or unfinished plan outcomes.
    MutualWaitDeadlock,
}

/// Deterministic stall diagnosis reported by `board status` and the 0-token host stall monitor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardStallStatus {
    pub stalled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub class: Option<BoardStallClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_member_id: Option<BoardMemberId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_alias: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub event_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub event_id: Option<BoardEventId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    pub alerts_sent: u32,
    pub dormant: bool,
}

/// One roster row in `BoardStatusResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardStatusMember {
    pub member_id: BoardMemberId,
    pub thread_key: ThreadId,
    pub is_owner: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub host_name: Option<String>,
    pub state: BoardMemberStatus,
    pub muted: bool,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub read_seq: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub last_post_seq: Option<u64>,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub unread_count: u64,
    pub active: bool,
}

/// Answer to `BoardWsAction::Status` (`goat2 board status <board-id>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardStatusResult {
    pub board_id: BoardId,
    pub summary: BoardSummary,
    pub roster: Vec<BoardStatusMember>,
    pub stall: BoardStallStatus,
}

/// Input to `BoardWsAction::Wake` (`goat2 board wake <board-id>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardWakeInput {
    pub board_id: BoardId,
    /// Optional member id, `@alias`, `@owner`, or thread id; defaults to the board owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub member: Option<String>,
    /// When true, delivers the wake with urgent/steer priority.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub urgent: bool,
}

/// Answer to `BoardWsAction::Wake`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardWakeResult {
    pub board_id: BoardId,
    pub member_id: BoardMemberId,
    pub thread_key: ThreadId,
    pub urgent: bool,
    pub delivered: bool,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub input_id: Option<String>,
}
