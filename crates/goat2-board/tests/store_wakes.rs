//! Board wakes (hotfix 2026-12-16): one post never wakes a thread twice, even when it both queues a
//! delivery and satisfies a parked `board.wait` (live, after a restart, and after a partial confirm);
//! a routine post to the owner of a `board_only` board is written to the board without waking it,
//! while the emergency fast path still does.

mod common;

use common::*;
use goat2_board::store::BoardStore;
use goat2_board::{AuthenticatedPrincipal, BoardEffectiveWakePolicy};
use goat2_contracts::{
    BoardAckInput, BoardDeliveryState, BoardEventKind, BoardId, BoardMemberId, BoardMembersInput,
    BoardMembershipOrigin, BoardTrustPartition, BoardWaitFilter, BoardWaitInput, BoardWaitResult,
    ThreadId,
};

fn owner_member(f: &Fixture, board: &BoardId) -> BoardMemberId {
    let members = f
        .store
        .members(
            &AuthenticatedPrincipal::Person,
            &BoardMembersInput {
                board_id: board.clone(),
                include_inactive: false,
            },
        )
        .unwrap();
    (members.members.into_iter())
        .find(|m| m.origin == BoardMembershipOrigin::Owner)
        .unwrap()
        .member_id
}

/// The owner parks an asynchronous `board.wait` on its own board.
fn owner_parks(f: &Fixture) {
    let owner = f.owner_caller();
    let summary = f.store.summary(&f.board).unwrap().unwrap();
    let input = BoardWaitInput {
        board_id: f.board.clone(),
        epoch: summary.epoch,
        after_seq: summary.high_water,
        filter: BoardWaitFilter::default(),
        timeout_ms: Some(60_000),
        until_answer_to: None,
    };
    let parked = f.store.wait(&owner, &input).unwrap();
    assert!(matches!(parked, BoardWaitResult::Parked { .. }));
}

/// A worker posts an urgent `ask` to the owner while the owner waits: a delivery and a waiter for
/// the same thread from one post (on an `always` board, the fast path).
fn ask_while_waiting(f: &Fixture) -> goat2_board::store::PostOutcome {
    let (worker, _) = f.child("thr_worker");
    owner_parks(f);
    let mut ask = f.input(BoardEventKind::Ask, "which branch?", "ask-1");
    ask.to = vec![owner_member(f, &f.board)];
    ask.urgent = true;
    let outcome = f.post_input(&worker, ask).unwrap();
    assert_eq!(outcome.deliveries.len(), 1, "the owner is queued");
    assert_eq!(outcome.woken.len(), 1, "and its wait is satisfied");
    outcome
}

#[test]
fn a_post_that_delivers_and_satisfies_a_wait_wakes_the_thread_once() {
    let f = fixture();
    let outcome = ask_while_waiting(&f);
    let wakes = outcome.wakes(&f.board);
    assert_eq!(wakes.len(), 1, "one board wake for the owner: {wakes:?}");
    let wake = &wakes[0];
    assert_eq!(wake.thread, f.owner);
    assert!(wake.urgent, "the fast path is kept");
    assert!(wake.wakes_waiter());
    // Confirming it closes the delivery and the waiter: nothing is owed after a restart.
    f.store.confirm_wake(wake).unwrap();
    assert!(f.store.owed_wakes(&f.board).unwrap().is_empty());
    assert!(f.store.pending_deliveries(&f.board).unwrap().is_empty());
    assert!(f.store.pending_wakes(&f.board).unwrap().is_empty());
}

#[test]
fn owed_wakes_after_a_crash_merge_to_the_same_single_wake() {
    let mut f = fixture();
    let live = ask_while_waiting(&f).wakes(&f.board);
    assert_eq!(live.len(), 1);
    // The host crashed before handing the wake over: the restart owes one wake, same request id.
    f.reopen();
    let owed = f.store.all_owed_wakes().unwrap();
    assert_eq!(owed.len(), 1, "one owed wake after a restart: {owed:?}");
    assert_eq!(owed[0].request_id, live[0].request_id);
    // A crash between confirming the folded waiter and the wake itself leaves only the wake's own
    // request id owed, which the thread already logged: never a second input.
    f.store.confirm_folded(&owed[0]).unwrap();
    f.reopen();
    let owed = f.store.all_owed_wakes().unwrap();
    assert_eq!(owed.len(), 1);
    assert_eq!(owed[0].request_id, live[0].request_id);
    assert!(!owed[0].wakes_waiter());
    f.store.confirm_wake(&owed[0]).unwrap();
    assert!(f.store.all_owed_wakes().unwrap().is_empty());
}

#[test]
fn a_board_only_owner_reads_a_routine_post_to_it_from_the_board() {
    let mut f = fixture();
    let owner = ThreadId::new("thr_quiet");
    f.store
        .create_board(
            &owner,
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::for_new_board(None),
        )
        .unwrap();
    let board = BoardId::for_owner(&owner);
    let worker = ThreadId::new("thr_quiet_worker");
    f.store
        .add_child(&board, &worker, BoardTrustPartition::Personal)
        .unwrap();
    let worker = AuthenticatedPrincipal::personal_thread(worker);
    let to_owner = |f: &Fixture, kind, request: &str, urgent| {
        let mut input = f.input(kind, "news", request);
        input.board_id = board.clone();
        input.to = vec![owner_member(f, &board)];
        input.urgent = urgent;
        input
    };
    let routine = f
        .post_input(&worker, to_owner(&f, BoardEventKind::Ask, "q1", false))
        .unwrap();
    assert!(routine.deliveries.is_empty(), "a routine post wakes no one");
    assert!(routine.wakes(&board).is_empty());
    f.reopen();
    assert!(
        f.store.owed_wakes(&board).unwrap().is_empty(),
        "not owed after a restart"
    );
    // The owner still reads and answers it.
    let ack = BoardAckInput {
        board_id: board.clone(),
        event_id: routine.result.event.event_id.clone(),
        state: BoardDeliveryState::Read,
    };
    let caller = AuthenticatedPrincipal::personal_thread(owner.clone());
    assert_eq!(
        f.store.ack(&caller, &ack).unwrap().receipt.state,
        BoardDeliveryState::Read
    );
    // Typed urgency on an ask or blocked, and an emergency, still wake the owner on the fast path.
    let urgent = f
        .post_input(&worker, to_owner(&f, BoardEventKind::Blocked, "b1", true))
        .unwrap();
    assert_eq!(urgent.deliveries.len(), 1);
    assert!(urgent.deliveries[0].urgent);
    let mut emergency = f.input(BoardEventKind::Emergency, "stop", "e1");
    emergency.board_id = board.clone();
    let emergency = f.post_input(&worker, emergency).unwrap();
    assert_eq!(
        emergency.deliveries.len(),
        1,
        "an emergency wakes the owner"
    );
    // A tombstone counts only what was still queued to wake someone.
    let done = f
        .store
        .tombstone(&board, &AuthenticatedPrincipal::Person)
        .unwrap();
    assert_eq!(done.cancelled_deliveries, 2);
}

#[test]
fn a_new_board_is_board_only_unless_its_link_is_escalation_only() {
    use goat2_contracts::ParentWakePolicy;
    let new = BoardEffectiveWakePolicy::for_new_board;
    assert_eq!(new(None), BoardEffectiveWakePolicy::BoardOnly);
    assert_eq!(
        new(Some(&ParentWakePolicy::Always)),
        BoardEffectiveWakePolicy::BoardOnly
    );
    assert_eq!(
        new(Some(&ParentWakePolicy::EscalationOnly)),
        BoardEffectiveWakePolicy::EscalationOnly
    );
}

#[test]
fn a_waiter_satisfied_by_a_later_post_keeps_its_own_wake_after_a_restart() {
    let mut f = fixture();
    let (worker, _) = f.child("thr_worker");
    // An urgent ask queues a delivery for the owner; the host logs its input but never confirms it.
    let mut ask = f.input(BoardEventKind::Ask, "which branch?", "ask-0");
    ask.to = vec![owner_member(&f, &f.board)];
    ask.urgent = true;
    let earlier = f.post_input(&worker, ask).unwrap().wakes(&f.board);
    assert_eq!(earlier.len(), 1);
    // Later the owner parks a wait, and another post satisfies it.
    owner_parks(&f);
    let later = f.post(&worker, "halfway", "p-1").unwrap().wakes(&f.board);
    assert_eq!(later.len(), 1, "the waiter's own wake");
    f.reopen();
    // The waiter is not folded into the older delivery (whose input predates its event), so
    // confirming that delivery can never close the waiter unwoken.
    let owed = f.store.all_owed_wakes().unwrap();
    assert_eq!(owed.len(), 2, "{owed:?}");
    assert_eq!(owed[0].request_id, earlier[0].request_id);
    assert!(!owed[0].wakes_waiter());
    assert_eq!(owed[1].request_id, later[0].request_id);
}

#[test]
fn a_second_post_before_the_wake_is_confirmed_never_wakes_the_wait_again() {
    let mut f = fixture();
    let first = ask_while_waiting(&f).wakes(&f.board);
    assert_eq!(first.len(), 1);
    // Another matching post lands before the host confirms the first wake.
    let (other, _) = f.child("thr_other");
    let second = f.post(&other, "more news", "p-2").unwrap();
    assert!(second.woken.is_empty(), "the wait was already woken");
    assert!(second.wakes(&f.board).is_empty(), "no second wake");
    // A restart lists the wait once, for the first post, under the first wake's request id.
    f.reopen();
    let owed = f.store.all_owed_wakes().unwrap();
    assert_eq!(owed.len(), 1, "{owed:?}");
    assert_eq!(owed[0].request_id, first[0].request_id);
    assert!(owed[0].wakes_waiter());
}

#[test]
fn a_wait_merged_into_a_delivery_keeps_that_wake_at_its_deadline() {
    let f = fixture();
    let live = ask_while_waiting(&f).wakes(&f.board);
    assert_eq!(live.len(), 1);
    // The wake was not confirmed before the wait's deadline: the deadline check hands over the same
    // merged wake (same request id), never a second one for the waiter alone.
    f.clock.advance(120_000);
    let (due, _) = f.store.deadline_wakes(&f.board).unwrap();
    assert_eq!(due.len(), 1, "{due:?}");
    assert_eq!(due[0].request_id, live[0].request_id);
    assert!(due[0].wakes_waiter());
}

#[test]
fn directed_owner_updates_keep_delivery_priority_after_reopen_without_escalating_other_posts() {
    let mut f = fixture();
    let (sibling, _) = f.child("thr_sibling");
    let (_, child) = f.child("thr_child");
    let owner = f.owner_caller();
    for (author, kind, broadcast, priority, key) in [
        (&owner, BoardEventKind::Instruction, false, true, "direct"),
        (&owner, BoardEventKind::Answer, false, true, "answer"),
        (
            &owner,
            BoardEventKind::Instruction,
            true,
            false,
            "broadcast",
        ),
        (&sibling, BoardEventKind::Instruction, false, false, "peer"),
        (&owner, BoardEventKind::Progress, false, false, "routine"),
    ] {
        let mut input = f.input(kind, "urgent", key);
        input.broadcast = broadcast;
        if !broadcast {
            input.to.push(child.member_id.clone());
        }
        let outcome = f.post_input(author, input).unwrap();
        assert!(!outcome.result.event.urgent);
        let live = outcome.wakes(&f.board);
        let target = live.iter().find(|w| w.thread == child.thread_key).unwrap();
        assert_eq!(target.urgent, priority, "{key}");
        f.reopen();
        let owed = f.store.owed_wakes(&f.board).unwrap();
        let recovered = owed
            .iter()
            .find(|w| w.request_id == target.request_id)
            .unwrap();
        assert_eq!(recovered.urgent, priority, "{key}");
        for wake in owed {
            f.store.confirm_wake(&wake).unwrap();
        }
    }
}
