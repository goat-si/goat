//! When a board event wakes the owner's model. Kept inside the board store; the parent link's wire
//! wake policy is not changed.

use goat2_contracts::{
    BOARD_CLIENT_REQUEST_ID_MAX_BYTES, BOARD_DEFAULT_CHANNEL, BOARD_TEXT_MAX_BYTES, BoardEvent,
    BoardEventId, BoardEventKind, BoardId, BoardMemberId, BoardPostInput, BoardPrincipal,
    BoardWaitScope, BoardWaiterView, ChildResultStatus, ParentWakePolicy, ThreadId,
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
/// Starts a delivery wake's text after [BOARD_WAKE_TEXT_PREFIX] ([BoardWake::delivery]); the wake
/// of a wait ([BoardWake::waiter], [BoardWake::timeout]) starts otherwise.
const DELIVERY_TEXT: &str = "Board ";

/// The board a delivery wake's text names, read from the queued entry alone (also after a restart).
fn delivery_board(text: &str) -> Option<&str> {
    let rest = (text.strip_prefix(BOARD_WAKE_TEXT_PREFIX)?).strip_prefix(DELIVERY_TEXT)?;
    let board = rest.split_whitespace().next()?;
    board
        .starts_with(goat2_contracts::BOARD_ID_PREFIX)
        .then_some(board)
}

/// Whether a delivery wake with this text may join a delivery wake still queued for the same board:
/// one board.read reads every new event of the board, so the board keeps one such row. The wake of a
/// wait (matched or timed out) tells that wait's own outcome, so it keeps its own row.
pub fn wake_joins(queued: &str, text: &str) -> bool {
    delivery_board(queued).is_some_and(|board| delivery_board(text) == Some(board))
}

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
    /// The policy a board gets when it is created: `board_only`, so routine posts and routine child
    /// results stay on the board. An `escalation_only` parent link of the thread that creates it
    /// keeps `escalation_only`. Pins ([crate::store::FileBoardStore::pin_wake]) still wake. A board a
    /// sidebar-placed thread creates by `board.join` has no such link and is `board_only`; the `board.post`
    /// guide tells agents what still wakes its owner ([Self::queues_addressed_owner], [Self::wakes_owner]).
    pub fn for_new_board(parent: Option<&ParentWakePolicy>) -> Self {
        match parent {
            Some(ParentWakePolicy::EscalationOnly) => Self::EscalationOnly,
            _ => Self::BoardOnly,
        }
    }
    /// Whether a post naming the owner in `to` (or a broadcast) is queued to wake it: always,
    /// except a routine one on a `board_only` board, which the owner reads from the board.
    /// Escalations (`emergency`, `blocked`, `urgent: true`) and direct owner doorbells (`ask`,
    /// `done`) still wake it (non-fast-path wakes queue as follow-ups without interrupting a
    /// working owner).
    pub fn queues_addressed_owner(&self, event: &BoardEvent) -> bool {
        *self != Self::BoardOnly
            || fast_path(event)
            || event.kind == BoardEventKind::Blocked
            || event.urgent
            || matches!(event.kind, BoardEventKind::Ask | BoardEventKind::Done)
    }
    pub fn wakes_owner(&self, event: &BoardEvent, owner_member: &BoardMemberId) -> bool {
        let direct_owner = event.to.contains(owner_member);
        let addressed = event.broadcast || direct_owner;
        let emergency = event.kind == BoardEventKind::Emergency;
        let escalation = emergency || event.kind == BoardEventKind::Blocked || event.urgent;
        match self {
            Self::BoardOnly => {
                escalation
                    || (direct_owner
                        && matches!(event.kind, BoardEventKind::Ask | BoardEventKind::Done))
            }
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

/// Live post, immediate wait and recovery use the same frozen filter.
pub(crate) fn matches_waiter(
    waiter: &BoardWaiterView,
    event: &BoardEvent,
    member: &BoardMemberId,
    owner: Option<&BoardMemberId>,
) -> bool {
    if event.seq <= waiter.after_seq
        || matches!(&event.author, BoardPrincipal::Member { member_id } if member_id == member)
    {
        return false;
    }
    let f = &waiter.filter;
    let direct = event.to.contains(member);
    let authority = event.author == BoardPrincipal::Person
        || matches!(&event.author, BoardPrincipal::Member {member_id} if Some(member_id) == owner);
    let scope = f.scope.unwrap_or(if f.addressed_to_me {
        BoardWaitScope::Mentions
    } else {
        BoardWaitScope::Doorbell
    });
    if let Some(ask) = &waiter.until_answer_to {
        return event.kind == BoardEventKind::Answer
            && event.reply_to.as_ref() == Some(ask)
            && (scope != BoardWaitScope::Authority || (direct && authority));
    }
    if (!f.kinds.is_empty() && !f.kinds.contains(&event.kind)) || (f.urgent_only && !event.urgent) {
        return false;
    }
    let emergency = event.kind == BoardEventKind::Emergency;
    let channel = event.channel.as_deref().unwrap_or(BOARD_DEFAULT_CHANNEL);
    let main = channel == BOARD_DEFAULT_CHANNEL;
    let subscribed =
        f.channels.iter().any(|s| s == "*" || s == channel) || (main && f.channels.is_empty());
    if !(subscribed || direct || emergency) {
        return false;
    }
    let mentions = direct || event.broadcast || (!main && subscribed) || fast_path(event);
    match scope {
        BoardWaitScope::All => true,
        BoardWaitScope::Authority => emergency || (direct && authority),
        BoardWaitScope::Mentions => mentions,
        BoardWaitScope::Doorbell => {
            mentions
                || (main
                    && (authority
                        || event.author == BoardPrincipal::System
                        || Some(member) == owner))
        }
    }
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
    let done = *status == ChildResultStatus::Completed;
    report_post(board_id, &label, done, summary, key)
}

/// A launched thread's report (`reportDelivery: "inbox"`, B-14) or routed result on its
/// launcher's board: `label: summary`, a `done` event when `done`, else `progress`. Like
/// [child_result_post] it names no recipient, so it wakes nobody; `key` makes a retry idempotent.
pub fn report_post(
    board_id: &BoardId,
    label: &str,
    done: bool,
    summary: &str,
    key: &str,
) -> BoardPostInput {
    let client_request_id = if key.len() <= BOARD_CLIENT_REQUEST_ID_MAX_BYTES {
        key.to_owned()
    } else {
        format!("child:{:x}", Sha256::digest(key.as_bytes()))
    };
    BoardPostInput {
        channel: None,
        outcome_id: None,
        board_id: board_id.clone(),
        kind: if done {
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
    /// Host-generated doorbell (0-token stall monitor or explicit operator CLI wake); no store
    /// receipt or waiter to close.
    Doorbell,
}

/// One wake the host owes a thread for a board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardWake {
    pub board_id: BoardId,
    pub thread: ThreadId,
    /// The input's request id: one per delivery or waiter, so a repeated hand-off is one input.
    pub request_id: String,
    pub text: String,
    /// Eligible to steer a normal turn (emergency or directed owner update).
    pub urgent: bool,
    pub confirm: WakeConfirm,
    /// The event this wake is for: a delivery's event, or the first event that satisfied a waiter
    /// (none for a cancelled wait). Only wakes for the same event are merged ([merge_wakes]).
    pub event: Option<BoardEventId>,
    /// Other wakes for the same thread on the same board folded into this one ([merge_wakes]):
    /// confirmed before [Self::confirm], so a crash leaves only this wake's request id owed.
    pub also: Vec<WakeConfirm>,
}

impl BoardWake {
    /// Shared by local and remote delivery so the actor can identify a queued board
    /// after a restart. Only validated ids cross into the turn, never event text.
    pub fn delivery_text(board_id: &BoardId, event_id: &BoardEventId) -> String {
        format!(
            "{BOARD_WAKE_TEXT_PREFIX}{DELIVERY_TEXT}{board_id} has event {event_id} for you. Read it with board.read."
        )
    }

    pub fn delivery(board_id: &BoardId, delivery: &DeliveryIntent) -> Self {
        Self {
            board_id: board_id.clone(),
            thread: delivery.thread_key.clone(),
            request_id: format!(
                "{BOARD_WAKE_REQUEST_PREFIX}{board_id}:{}:{}",
                delivery.event_id, delivery.member_id
            ),
            text: Self::delivery_text(board_id, &delivery.event_id),
            urgent: delivery.urgent,
            confirm: WakeConfirm::Delivery(delivery.clone()),
            event: Some(delivery.event_id.clone()),
            also: Vec::new(),
        }
    }

    pub fn waiter(
        board_id: &BoardId,
        waiter: &BoardWaiterView,
        thread: &ThreadId,
        event: Option<&BoardEventId>,
    ) -> Self {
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
            event: event.cloned(),
            also: Vec::new(),
        }
    }

    /// No match before the deadline: a wake for no event, so it is never merged.
    pub(crate) fn timeout(board: &BoardId, waiter: &BoardWaiterView, thread: &ThreadId) -> Self {
        Self {
            text: format!(
                "{BOARD_WAKE_TEXT_PREFIX}Your board.wait on board {board} timed out after seq {}. Read it with board.read.",
                waiter.after_seq
            ),
            confirm: WakeConfirm::Timeout(waiter.clone()),
            ..Self::waiter(board, waiter, thread, None)
        }
    }

    /// The thread that owned the board was deleted: nothing can match any more, and no waiter is
    /// left to close. Its request id is its own: if the thread is restored the wait goes on, and what
    /// it then finds must not pass for this wake sent twice.
    pub(crate) fn board_deleted(
        board: &BoardId,
        waiter: &BoardWaiterView,
        thread: &ThreadId,
    ) -> Self {
        let waiter_wake = Self::waiter(board, waiter, thread, None);
        Self {
            request_id: format!("{}:deleted", waiter_wake.request_id),
            text: format!(
                "{BOARD_WAKE_TEXT_PREFIX}Your board.wait on board {board} ended: the thread that owned the board was deleted, and the board with it."
            ),
            confirm: WakeConfirm::Doorbell,
            ..waiter_wake
        }
    }

    /// Host-native 0-token stall monitor alert citing `#seq` (ID/seq-only notice boundary; joins
    /// existing queued delivery wakes for the same board via [wake_joins]).
    pub fn stall_alert(
        board_id: &BoardId,
        thread: &ThreadId,
        event_seq: u64,
        reason: &str,
        signature: &str,
        alert_ordinal: u32,
        event: Option<&BoardEventId>,
    ) -> Self {
        let sig_hash = format!("{:x}", Sha256::digest(signature.as_bytes()));
        let short_sig = &sig_hash[..sig_hash.len().min(16)];
        Self {
            board_id: board_id.clone(),
            thread: thread.clone(),
            request_id: format!(
                "{BOARD_WAKE_REQUEST_PREFIX}{board_id}:stall:{short_sig}:{alert_ordinal}"
            ),
            text: format!(
                "{BOARD_WAKE_TEXT_PREFIX}{DELIVERY_TEXT}{board_id} stall alert (#{event_seq}): {reason}. Read it with board.read."
            ),
            urgent: false,
            confirm: WakeConfirm::Doorbell,
            event: event.cloned(),
            also: Vec::new(),
        }
    }

    /// Explicit operator/CLI wake doorbell (ID/seq-only notice boundary; joins queued board wakes).
    pub fn operator_wake(
        board_id: &BoardId,
        thread: &ThreadId,
        member_id: &BoardMemberId,
        high_water: u64,
        urgent: bool,
        req_token: &str,
    ) -> Self {
        Self {
            board_id: board_id.clone(),
            thread: thread.clone(),
            request_id: format!("{BOARD_WAKE_REQUEST_PREFIX}{board_id}:op:{req_token}:{member_id}"),
            text: format!(
                "{BOARD_WAKE_TEXT_PREFIX}{DELIVERY_TEXT}{board_id} operator wake requested (seq #{high_water}). Read it with board.read."
            ),
            urgent,
            confirm: WakeConfirm::Doorbell,
            event: None,
            also: Vec::new(),
        }
    }

    /// Whether this wake also answers a parked `board.wait`.
    pub fn wakes_waiter(&self) -> bool {
        std::iter::once(&self.confirm)
            .chain(&self.also)
            .any(|confirm| matches!(confirm, WakeConfirm::Waiter(_)))
    }
}

/// One board wake per thread, board and event: a waiter is folded into the first wake of the same
/// thread for the same event (a delivery when there is one, as deliveries come first), so a post
/// that both queues a delivery and satisfies a parked `board.wait` wakes the thread once. A waiter
/// satisfied by another event, or cancelled, keeps its own wake, and deliveries are never folded
/// into each other: each carries its own event (and a bot's hand-off).
pub fn merge_wakes(wakes: Vec<BoardWake>) -> Vec<BoardWake> {
    let mut out: Vec<BoardWake> = Vec::with_capacity(wakes.len());
    for wake in wakes {
        let first = out.iter_mut().find(|w| {
            w.board_id == wake.board_id
                && w.thread == wake.thread
                && wake.event.is_some()
                && w.event == wake.event
        });
        match (first, &wake.confirm) {
            (Some(first), WakeConfirm::Waiter(_)) => {
                first.urgent |= wake.urgent;
                first.also.push(wake.confirm);
                first.also.extend(wake.also);
            }
            _ => out.push(wake),
        }
    }
    out
}

impl crate::store::PostOutcome {
    /// The wakes this post owes: each delivery, and each parked wait it satisfied (an answer-specific
    /// one too, which returns before its wake), one per thread and event ([merge_wakes]).
    pub fn wakes(&self, board_id: &BoardId) -> Vec<BoardWake> {
        let deliveries = self
            .deliveries
            .iter()
            .map(|delivery| BoardWake::delivery(board_id, delivery));
        // Waiters in id order, as a restart lists them, so the merged wake keeps its request id.
        let mut woken: Vec<_> = self.woken.iter().collect();
        woken.sort_by(|a, b| a.0.waiter_id.cmp(&b.0.waiter_id));
        let event = Some(&self.result.event.event_id);
        let waiters = (woken.into_iter())
            .map(|(waiter, thread)| BoardWake::waiter(board_id, waiter, thread, event));
        merge_wakes(deliveries.chain(waiters).collect())
    }
}

#[cfg(test)]
mod wake_text_tests {
    use super::*;

    #[test]
    fn only_delivery_wakes_of_one_board_join() {
        let board = BoardId::for_owner(&ThreadId::new("thr_owner"));
        let thread = ThreadId::new("thr_member");
        let waiter: BoardWaiterView = serde_json::from_value(serde_json::json!({
            "waiterId": "bwt_1", "memberId": "bmb_1", "afterSeq": 4,
            "membershipGeneration": 1, "expiresAtMs": 9
        }))
        .unwrap();
        let delivery = DeliveryIntent {
            event_id: serde_json::from_value(serde_json::json!("bev_1")).unwrap(),
            member_id: waiter.member_id.clone(),
            thread_key: thread.clone(),
            urgent: false,
        };
        let first = BoardWake::delivery(&board, &delivery);
        let later = DeliveryIntent {
            event_id: serde_json::from_value(serde_json::json!("bev_2")).unwrap(),
            ..delivery.clone()
        };
        let later = BoardWake::delivery(&board, &later);
        let matched = BoardWake::waiter(&board, &waiter, &thread, None);
        let timeout = BoardWake::timeout(&board, &waiter, &thread);
        assert_eq!(delivery_board(&first.text), Some(board.as_str()));
        assert!(wake_joins(&first.text, &later.text));
        // A wait's wake keeps its own row: it tells that the wait matched or timed out.
        for wait in [&matched, &timeout] {
            assert_eq!(delivery_board(&wait.text), None, "{}", wait.text);
            assert!(!wake_joins(&first.text, &wait.text));
            assert!(!wake_joins(&wait.text, &first.text));
            assert!(!wake_joins(&wait.text, &wait.text));
        }
        let other = BoardId::for_owner(&ThreadId::new("thr_other"));
        let elsewhere = BoardWake::delivery(&other, &delivery);
        assert!(!wake_joins(&first.text, &elsewhere.text));
        assert!(!wake_joins("[board wake] Board x", "[board wake] Board x"));
        assert!(!wake_joins(
            "Board brd_a has event",
            "Board brd_a has event"
        ));
    }
}
