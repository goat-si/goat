//! When a board event wakes the owner's model. Kept inside the board store; the parent link's wire
//! wake policy is not changed.

use goat2_contracts::{
    BOARD_CLIENT_REQUEST_ID_MAX_BYTES, BOARD_TEXT_MAX_BYTES, BoardEvent, BoardEventKind, BoardId,
    BoardMemberId, BoardPostInput, BoardWaiterView, ChildResultStatus, ParentWakePolicy, ThreadId,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::delivery::DeliveryIntent;

/// Starts the text of every board wake input. Host-written: with an input from the host (source
/// `system`, no author, created by the server) it marks the input as an automatic board wake, also
/// after a restart, when only the queued entry is left.
pub const BOARD_WAKE_TEXT_PREFIX: &str = "[board wake] ";
/// Starts the request id of every board wake input.
pub const BOARD_WAKE_REQUEST_PREFIX: &str = "board-wake:";

/// Internal policy; the parent policy wire format is unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardEffectiveWakePolicy {
    BoardOnly,
    EscalationOnly,
    Always,
}
impl BoardEffectiveWakePolicy {
    pub fn from_parent(policy: &ParentWakePolicy) -> Self {
        match policy {
            ParentWakePolicy::EscalationOnly => Self::EscalationOnly,
            ParentWakePolicy::Always | ParentWakePolicy::Unknown(_) => Self::Always,
        }
    }
    pub fn wakes_owner(&self, event: &BoardEvent, owner_member: &BoardMemberId) -> bool {
        let addressed = event.broadcast || event.to.contains(owner_member);
        let emergency = event.kind == BoardEventKind::Emergency;
        let escalation = emergency || event.kind == BoardEventKind::Blocked || event.urgent;
        match self {
            Self::BoardOnly => emergency,
            Self::EscalationOnly => escalation || (addressed && event.kind == BoardEventKind::Ask),
            Self::Always => escalation || addressed,
        }
    }
    /// Whether a child's or launched thread's result with `status` is posted to the owner's board
    /// instead of waking the owner: only under `board_only`, and only a routine one. A failure or an
    /// outcome the host could not tell still wakes the owner (a result is never dropped because it
    /// was not understood).
    pub fn routes_child_result(&self, status: &ChildResultStatus) -> bool {
        *self == Self::BoardOnly && !ParentWakePolicy::EscalationOnly.wakes_parent_for(status)
    }
}

/// Whether an event may steer a running turn of its recipient (the emergency fast path): an
/// `emergency`, or a typed `urgent` flag on a `blocked` or `ask`. Urgency is never read from
/// the text.
pub fn fast_path(event: &BoardEvent) -> bool {
    event.kind == BoardEventKind::Emergency
        || (event.urgent && matches!(event.kind, BoardEventKind::Blocked | BoardEventKind::Ask))
}

/// The post that records a routed child result on the owner's board. It names no recipient, so it
/// queues no delivery and wakes nobody; the owner reads it from the board. `key` is the result's
/// wake key, so a retry after a crash is answered from the board's idempotency record.
pub fn child_result_post(
    board_id: &BoardId,
    status: &ChildResultStatus,
    summary: &str,
    key: &str,
) -> BoardPostInput {
    let label = serde_json::to_value(status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let client_request_id = if key.len() <= BOARD_CLIENT_REQUEST_ID_MAX_BYTES {
        key.to_owned()
    } else {
        format!("child:{:x}", Sha256::digest(key.as_bytes()))
    };
    BoardPostInput {
        board_id: board_id.clone(),
        kind: if *status == ChildResultStatus::Completed {
            BoardEventKind::Done
        } else {
            BoardEventKind::Progress
        },
        text: goat2_contracts::text::clamp_bytes(
            &format!("{label}: {summary}"),
            BOARD_TEXT_MAX_BYTES,
        ),
        to: Vec::new(),
        broadcast: false,
        reply_to: None,
        urgent: false,
        attachment_ids: Vec::new(),
        client_request_id,
    }
}

/// A child's or launched thread's result, as the host offers it to its owner's board
/// ([crate::store::FileBoardStore::child_result_route]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildResult {
    pub owner: ThreadId,
    pub child: ThreadId,
    pub status: ChildResultStatus,
    pub summary: String,
    /// The child's run; none for a result found at restart.
    pub run: Option<String>,
}

impl ChildResult {
    pub fn new(
        owner: &ThreadId,
        child: &ThreadId,
        status: &ChildResultStatus,
        summary: &str,
        run: Option<&str>,
    ) -> Self {
        Self {
            owner: owner.clone(),
            child: child.clone(),
            status: status.clone(),
            summary: summary.to_owned(),
            run: run.map(str::to_owned),
        }
    }

    /// A launched thread's completed run end.
    pub fn completed(owner: &ThreadId, child: &ThreadId, summary: &str, run: Option<&str>) -> Self {
        Self::new(owner, child, &ChildResultStatus::Completed, summary, run)
    }

    /// The result's wake key (the parent's wake input uses the same one).
    pub fn key(&self) -> String {
        format!(
            "child:{}:{}",
            self.child,
            self.run.as_deref().unwrap_or("restart")
        )
    }
}

/// What confirms a board wake once its input is durably in the recipient's log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WakeConfirm {
    /// A delivery: `mark_accepted`.
    Delivery(DeliveryIntent),
    /// A parked `board.wait`: `close_waiter`.
    Waiter(BoardWaiterView),
    /// No match before the deadline. Close only after the timeout input was accepted.
    Timeout(BoardWaiterView),
}

/// One wake the host owes a thread for a board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardWake {
    pub board_id: BoardId,
    pub thread: ThreadId,
    /// The input's request id: one per delivery or waiter, so a repeated hand-off is one input.
    pub request_id: String,
    pub text: String,
    /// The emergency fast path ([fast_path]) applies.
    pub urgent: bool,
    pub confirm: WakeConfirm,
}

impl BoardWake {
    pub fn delivery(board_id: &BoardId, delivery: &DeliveryIntent) -> Self {
        Self {
            board_id: board_id.clone(),
            thread: delivery.thread_key.clone(),
            request_id: format!(
                "{BOARD_WAKE_REQUEST_PREFIX}{board_id}:{}:{}",
                delivery.event_id, delivery.member_id
            ),
            text: format!(
                "{BOARD_WAKE_TEXT_PREFIX}Board {board_id} has event {} for you. Read it with board.read.",
                delivery.event_id
            ),
            urgent: delivery.urgent,
            confirm: WakeConfirm::Delivery(delivery.clone()),
        }
    }

    pub fn waiter(board_id: &BoardId, waiter: &BoardWaiterView, thread: &ThreadId) -> Self {
        Self {
            board_id: board_id.clone(),
            thread: thread.clone(),
            request_id: format!(
                "{BOARD_WAKE_REQUEST_PREFIX}{board_id}:waiter:{}",
                waiter.waiter_id
            ),
            text: format!(
                "{BOARD_WAKE_TEXT_PREFIX}Your board.wait on board {board_id} has a matching event after seq {}. Read it with board.read.",
                waiter.after_seq
            ),
            urgent: false,
            confirm: WakeConfirm::Waiter(waiter.clone()),
        }
    }
    pub(crate) fn timeout(board: &BoardId, waiter: &BoardWaiterView, thread: &ThreadId) -> Self {
        Self {
            text: format!(
                "{BOARD_WAKE_TEXT_PREFIX}Your board.wait on board {board} timed out after seq {}. Read it with board.read.",
                waiter.after_seq
            ),
            confirm: WakeConfirm::Timeout(waiter.clone()),
            ..Self::waiter(board, waiter, thread)
        }
    }
}

impl crate::store::PostOutcome {
    /// Every parked wait, including an answer-specific one, returns before its wake.
    pub fn wakes(&self, board_id: &BoardId) -> Vec<BoardWake> {
        let deliveries = self
            .deliveries
            .iter()
            .map(|delivery| BoardWake::delivery(board_id, delivery));
        let waiters = self
            .woken
            .iter()
            .map(|(waiter, thread)| BoardWake::waiter(board_id, waiter, thread));
        deliveries.chain(waiters).collect()
    }
}
