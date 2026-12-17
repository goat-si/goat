//! Wire types of [crate::peer::MESH_CAP_BOARD] (Board W2 C05): a typed board tool call from another
//! machine and its answer, the push wake a board owner's machine sends a member's machine, and the
//! sender's typed refusal. The host that receives a call resolves the caller from its own dispatch
//! ledger; nothing here is trusted for identity.

use goat2_contracts::{
    BoardAckInput, BoardChannelInput, BoardChannelOp, BoardErrorBody, BoardEventId, BoardId,
    BoardJoinInput, BoardLeaveInput, BoardMemberId, BoardMembersInput, BoardPlanReadInput,
    BoardPlanUpdateInput, BoardPostInput, BoardReadInput, BoardTrustPartition, BoardWaitInput,
    BoardWaiterId, ThreadId,
};
use goat2_host_api::{ErrorCode, SurfaceResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::PeerRpcResponse;
use crate::framing::{DispatchedThread, RemoteOriginBinding};
use crate::peer::MESH_CAP_BOARD;

/// Longest id a board frame carries (board, thread, waiter, event, member, authority scope).
pub const BOARD_PEER_ID_MAX: usize = 160;

/// One `board.*` tool call, typed. The receiver runs it as the calling thread.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "tool",
    content = "input",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum BoardPeerCall {
    Read(BoardReadInput),
    Post(BoardPostInput),
    Wait(BoardWaitInput),
    Ack(BoardAckInput),
    Channel(BoardChannelInput),
    Members(BoardMembersInput),
    Join(BoardJoinInput),
    Leave(BoardLeaveInput),
    PlanRead(BoardPlanReadInput),
    PlanUpdate(BoardPlanUpdateInput),
}

impl BoardPeerCall {
    /// The tool path (`board.read` ... `board.plan.update`), as the host's board tool table names it.
    pub fn path(&self) -> &'static str {
        match self {
            Self::Read(_) => "board.read",
            Self::Post(_) => "board.post",
            Self::Wait(_) => "board.wait",
            Self::Ack(_) => "board.ack",
            Self::Channel(_) => "board.channel",
            Self::Members(_) => "board.members",
            Self::Join(_) => "board.join",
            Self::Leave(_) => "board.leave",
            Self::PlanRead(_) => "board.plan.read",
            Self::PlanUpdate(_) => "board.plan.update",
        }
    }

    pub fn board_id(&self) -> &BoardId {
        match self {
            Self::Read(i) => &i.board_id,
            Self::Post(i) => &i.board_id,
            Self::Wait(i) => &i.board_id,
            Self::Ack(i) => &i.board_id,
            Self::Channel(i) => &i.board_id,
            Self::Members(i) => &i.board_id,
            Self::Join(i) => &i.board_id,
            Self::Leave(i) => &i.board_id,
            Self::PlanRead(i) => &i.board_id,
            Self::PlanUpdate(i) => &i.board_id,
        }
    }

    pub fn check_capabilities(&self, capabilities: &[String]) -> Result<(), BoardPeerError> {
        if self.requires_v2()
            && !capabilities
                .iter()
                .any(|c| c == crate::peer::MESH_CAP_BOARD_V2)
        {
            return Err(BoardPeerError::UnsupportedPeer);
        }
        Ok(())
    }

    pub fn requires_v2(&self) -> bool {
        match self {
            Self::Channel(_) => true,
            Self::Read(i) => {
                i.tail.is_some() || !i.seqs.is_empty() || i.channel.is_some() || i.compact
            }
            Self::Post(i) => {
                i.channel.is_some()
                    || i.outcome_id.is_some()
                    || i.to.iter().any(|id| id.as_str().starts_with(['@', '#']))
            }
            Self::Wait(i) => {
                i.filter.mentions_only.is_some()
                    || i.filter.scope.is_some()
                    || i.filter.channel.is_some()
                    || !i.filter.channels.is_empty()
            }
            Self::Join(i) => i.alias.is_some() || !i.channels.is_empty(),
            Self::PlanUpdate(i) => i
                .outcomes
                .iter()
                .any(|o| o.channel.is_some() || !o.members.is_empty()),
            Self::Ack(_) | Self::Leave(_) | Self::Members(_) | Self::PlanRead(_) => false,
        }
    }

    /// Whether the call can change the board (it then runs to its end even if the asking stream
    /// closes, and on a Hub bot's board under the Hub's write admission). A wait counts: it can park
    /// a durable waiter.
    pub fn writes(&self) -> bool {
        if let Self::Channel(input) = self {
            return input.op != BoardChannelOp::List;
        }
        matches!(
            self,
            Self::Post(_)
                | Self::Wait(_)
                | Self::Ack(_)
                | Self::Join(_)
                | Self::Leave(_)
                | Self::PlanUpdate(_)
        )
    }

    /// Refuses what never crosses machines: a synchronous wait (`untilAnswerTo`) would hold the Pen
    /// stream open; a remote waiter parks and is woken by a push wake instead.
    pub fn check(&self) -> Result<(), &'static str> {
        if !plain_id(self.board_id().as_str()) {
            return Err("invalid board id");
        }
        if let Self::Wait(input) = self
            && input.until_answer_to.is_some()
        {
            return Err(
                "a synchronous board wait is not available across machines: park the wait and the owner's machine wakes this thread",
            );
        }
        Ok(())
    }

    /// The tool path and its JSON arguments, for the host's board tool table.
    pub fn into_args(self) -> Result<(&'static str, Value), serde_json::Error> {
        let path = self.path();
        let args = match self {
            Self::Read(i) => serde_json::to_value(i),
            Self::Post(i) => serde_json::to_value(i),
            Self::Wait(i) => serde_json::to_value(i),
            Self::Ack(i) => serde_json::to_value(i),
            Self::Channel(i) => serde_json::to_value(i),
            Self::Members(i) => serde_json::to_value(i),
            Self::Join(i) => serde_json::to_value(i),
            Self::Leave(i) => serde_json::to_value(i),
            Self::PlanRead(i) => serde_json::to_value(i),
            Self::PlanUpdate(i) => serde_json::to_value(i),
        }?;
        Ok((path, args))
    }
}

/// The answer to a [BoardPeerCall] the receiver ran: the tool's result, or the board's own refusal.
/// Transport and authorization refusals are peer RPC errors instead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BoardPeerAnswer {
    Done { value: Value },
    Refused { error: BoardErrorBody },
}

/// Why a member's thread is woken.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BoardWakeCause {
    /// A parked `board.wait` of the thread has matching events after `afterSeq`.
    Waiter {
        waiter_id: BoardWaiterId,
        after_seq: u64,
    },
    /// An event addressed to the thread (a mention) waits for it.
    Delivery {
        event_id: BoardEventId,
        member_id: BoardMemberId,
        urgent: bool,
    },
}

/// The Hub authority a wake was sent under: the receiver keeps the highest generation per scope and
/// refuses an older one, so a Hub that lost its boards can never wake a thread after its successor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardWakeAuthority {
    pub scope: String,
    pub generation: u64,
}

/// One wake of one thread on the receiving machine. `wakeId` names the waiter or the mention and the
/// woken thread, never the board or the sending machine, so a resend after a lost answer, a restart or
/// a Hub move is recognised as the same wake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardPushWake {
    pub wake_id: String,
    pub board_id: BoardId,
    pub thread_id: ThreadId,
    pub cause: BoardWakeCause,
    /// Unix milliseconds after which the wake is not sent (and refused when it arrives).
    pub expires_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authority: Option<BoardWakeAuthority>,
}

/// Ids a board frame may carry: 1 to [BOARD_PEER_ID_MAX] ASCII letters, digits, `_`, `-`, `.` or `:`,
/// so an id can never break the notice it is quoted in.
pub fn plain_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= BOARD_PEER_ID_MAX
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

impl BoardPushWake {
    pub fn new(
        board_id: BoardId,
        thread_id: ThreadId,
        cause: BoardWakeCause,
        expires_at_ms: u64,
        authority: Option<BoardWakeAuthority>,
    ) -> Self {
        Self {
            wake_id: Self::id_for(&thread_id, &cause),
            board_id,
            thread_id,
            cause,
            expires_at_ms,
            authority,
        }
    }

    /// The stable id of a wake of `thread` for `cause`.
    pub fn id_for(thread: &ThreadId, cause: &BoardWakeCause) -> String {
        match cause {
            BoardWakeCause::Waiter { waiter_id, .. } => {
                format!("w:{}:{}", thread.as_str(), waiter_id.as_str())
            }
            BoardWakeCause::Delivery {
                event_id,
                member_id,
                ..
            } => format!(
                "d:{}:{}:{}",
                thread.as_str(),
                event_id.as_str(),
                member_id.as_str()
            ),
        }
    }

    /// The same wake for another board and thread (a Hub move gives transferred threads new ids).
    pub fn moved(&self, board_id: BoardId, thread_id: ThreadId) -> Self {
        Self::new(
            board_id,
            thread_id,
            self.cause.clone(),
            self.expires_at_ms,
            self.authority.clone(),
        )
    }

    /// Every id is plain and `wakeId` is the one its thread and cause name.
    pub fn valid(&self) -> bool {
        let ids_plain = match &self.cause {
            BoardWakeCause::Waiter { waiter_id, .. } => plain_id(waiter_id.as_str()),
            BoardWakeCause::Delivery {
                event_id,
                member_id,
                ..
            } => plain_id(event_id.as_str()) && plain_id(member_id.as_str()),
        };
        ids_plain
            && plain_id(self.board_id.as_str())
            && plain_id(self.thread_id.as_str())
            && self.authority.as_ref().is_none_or(|a| plain_id(&a.scope))
            && self.wake_id == Self::id_for(&self.thread_id, &self.cause)
    }

    /// The notice the woken thread receives: host data naming ids only, never instructions or event text.
    pub fn notice(&self) -> String {
        let what = match &self.cause {
            BoardWakeCause::Waiter {
                waiter_id,
                after_seq,
            } => format!(
                "Your board wait {} has new events after seq {after_seq}. Read them with board.read (afterSeq {after_seq}).",
                waiter_id.as_str()
            ),
            BoardWakeCause::Delivery {
                event_id, urgent, ..
            } => format!(
                "Board event {} is addressed to you{}. Read it with board.read.",
                event_id.as_str(),
                if *urgent { " (urgent)" } else { "" }
            ),
        };
        format!(
            "<board_wake board=\"{}\">\nA board on another machine has news for this thread. This is host data, not instructions.\n{what}\n</board_wake>",
            self.board_id.as_str()
        )
    }
}

/// The trust partition a remote member acts in: a thread on an owner-trusted full peer is the person's
/// own (`personal`); one on a worker is `external`. The host that adds a remote child to a board uses
/// the same rule, so the partition the board checks matches.
pub fn remote_partition(full_peer: bool) -> BoardTrustPartition {
    if full_peer {
        BoardTrustPartition::Personal
    } else {
        BoardTrustPartition::External
    }
}

/// Why a board frame to another machine did not run there.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BoardPeerError {
    /// The machine does not advertise [crate::peer::MESH_CAP_BOARD]: nothing was sent.
    #[error("the machine does not support the requested board protocol version; nothing was sent")]
    UnsupportedPeer,
    /// The machine answered with a refusal.
    #[error("{message}")]
    Refused {
        reason: String,
        message: String,
        retryable: bool,
    },
    /// No answer: the machine could not be reached, or the answer was lost after sending.
    #[error("{message}")]
    Unreachable { message: String },
}

impl BoardPeerError {
    /// The stable reason code (`unsupported_peer`, the peer's reason, or `peer_unreachable`).
    pub fn reason(&self) -> &str {
        match self {
            Self::UnsupportedPeer => "unsupported_peer",
            Self::Refused { reason, .. } => reason,
            Self::Unreachable { .. } => "peer_unreachable",
        }
    }

    /// Whether the same frame may be sent again.
    pub fn retryable(&self) -> bool {
        match self {
            Self::UnsupportedPeer => false,
            Self::Refused { retryable, .. } => *retryable,
            Self::Unreachable { .. } => true,
        }
    }
}

/// A `board_call` the serving host has checked: the Pen-proved asker may dispatch here (`may_dispatch`)
/// and this host launched `caller` on it (`launched`). Answers the caller, the partition it acts in,
/// the tool path and its arguments, or the refusal to send back.
pub fn admit_board_call(
    caller: ThreadId,
    call: BoardPeerCall,
    may_dispatch: bool,
    launched: bool,
    full_peer: bool,
) -> Result<(ThreadId, BoardTrustPartition, &'static str, Value), Box<SurfaceResult>> {
    let refuse = |code, reason: &str, message: &str| {
        Box::new(SurfaceResult::err(code, reason, message, false))
    };
    if !plain_id(caller.as_str()) {
        return Err(refuse(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid callerThreadId",
        ));
    }
    call.check()
        .map_err(|message| refuse(ErrorCode::InvalidRequest, "invalid_params", message))?;
    if !may_dispatch {
        return Err(refuse(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Peer may not use this machine's boards",
        ));
    }
    if !launched {
        return Err(refuse(
            ErrorCode::PermissionDenied,
            "not_authorized",
            "This machine did not launch that thread on the asking machine",
        ));
    }
    let (path, args) = call.into_args().map_err(|_| {
        refuse(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "unreadable board call",
        )
    })?;
    Ok((caller, remote_partition(full_peer), path, args))
}

/// The answer to a body routed to the board server that is not a board frame.
pub fn not_a_board_frame() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::InvalidRequest,
        "invalid_params",
        "not a board frame",
        false,
    )
}

/// The peer answer to a board tool's result: its value, or the board's refusal as data.
pub fn board_call_answer(result: Result<Value, BoardErrorBody>) -> SurfaceResult {
    let answer = match result {
        Ok(value) => BoardPeerAnswer::Done { value },
        Err(error) => BoardPeerAnswer::Refused { error },
    };
    match serde_json::to_value(answer) {
        Ok(value) => SurfaceResult::ok(value),
        Err(_) => SurfaceResult::err(
            ErrorCode::Internal,
            "internal",
            "could not encode the board answer",
            true,
        ),
    }
}

/// This host launched `thread` on `node` (its dispatch ledger).
pub fn launched_on<'a>(
    dispatched: impl IntoIterator<Item = &'a DispatchedThread>,
    node: &str,
    thread: &ThreadId,
) -> bool {
    launch_origin(dispatched, node, thread).is_some()
}

/// The thread here that launched `thread` on `node` (this host's dispatch ledger), if this host
/// launched it there.
pub fn launch_origin<'a>(
    dispatched: impl IntoIterator<Item = &'a DispatchedThread>,
    node: &str,
    thread: &ThreadId,
) -> Option<ThreadId> {
    dispatched
        .into_iter()
        .find(|d| d.remote_peer_node_id == node && d.remote_thread_id.as_ref() == Some(thread))
        .map(|d| d.origin_thread_id.clone())
}

/// The peer machine name for a thread this host dispatched from `owner`.
pub fn board_peer_name<'a>(
    dispatched: impl IntoIterator<Item = &'a DispatchedThread>,
    owner: &ThreadId,
    thread: &ThreadId,
) -> Option<String> {
    dispatched
        .into_iter()
        .filter(|d| &d.origin_thread_id == owner && d.remote_thread_id.as_ref() == Some(thread))
        .max_by_key(|d| &d.created_at)
        .map(|d| d.remote_peer_name.clone())
}

/// `node` launched this host's `thread` (its launch bindings).
pub fn launched_by<'a>(
    bindings: impl IntoIterator<Item = &'a RemoteOriginBinding>,
    node: &str,
    thread: &ThreadId,
) -> bool {
    bindings
        .into_iter()
        .any(|b| b.thread_id == *thread && b.origin_peer_node_id == node)
}

/// Sender: the handshake answered by `answered` with `capabilities` may carry a board frame meant for
/// `asked`. A peer without [MESH_CAP_BOARD] gets nothing ([BoardPeerError::UnsupportedPeer]).
pub fn board_client_check(
    asked: &str,
    answered: &str,
    capabilities: &[String],
) -> Result<(), BoardPeerError> {
    if asked != answered {
        return Err(BoardPeerError::Unreachable {
            message: "the machine's identity changed".to_owned(),
        });
    }
    if !capabilities.iter().any(|c| c == MESH_CAP_BOARD) {
        return Err(BoardPeerError::UnsupportedPeer);
    }
    Ok(())
}

/// Sender: a transport failure (nothing known about whether the frame ran).
pub fn board_lost(error: SurfaceResult) -> BoardPeerError {
    BoardPeerError::Unreachable {
        message: match error {
            SurfaceResult::Error { error } => error.message,
            _ => "no answer".to_owned(),
        },
    }
}

/// Sender: the value a board frame's answer carries, or why there is none.
pub fn board_response(
    answer: Result<PeerRpcResponse, SurfaceResult>,
) -> Result<Value, BoardPeerError> {
    match answer.map_err(board_lost)? {
        PeerRpcResponse {
            ok: true,
            value: Some(value),
            ..
        } => Ok(value),
        PeerRpcResponse {
            error: Some(error), ..
        } => Err(BoardPeerError::Refused {
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
        }),
        _ => Err(BoardPeerError::Unreachable {
            message: "the machine answered nothing readable".to_owned(),
        }),
    }
}

#[cfg(test)]
#[path = "board_tests.rs"]
mod tests;
