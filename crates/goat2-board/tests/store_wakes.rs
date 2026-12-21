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
        .post_input(&worker, to_owner(&f, BoardEventKind::Progress, "q1", false))
        .unwrap();
    assert!(
        routine.deliveries.is_empty(),
        "a routine progress post wakes no one"
    );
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
fn board_only_owner_wakes_on_doorbells_and_stays_silent_on_routine_progress() {
    let f = fixture();
    let owner = ThreadId::new("thr_doorbell_owner");
    f.store
        .create_board(
            &owner,
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::for_new_board(None),
        )
        .unwrap();
    let board = BoardId::for_owner(&owner);
    let w1 = ThreadId::new("thr_doorbell_w1");
    let w2 = ThreadId::new("thr_doorbell_w2");
    f.store
        .add_child(&board, &w1, BoardTrustPartition::Personal)
        .unwrap();
    f.store
        .add_child(&board, &w2, BoardTrustPartition::Personal)
        .unwrap();
    let w1 = AuthenticatedPrincipal::personal_thread(w1);
    let owner_id = owner_member(&f, &board);

    let make = |kind, to: Vec<BoardMemberId>, urgent: bool, req: &str| {
        let mut input = f.input(kind, "status", req);
        input.board_id = board.clone();
        input.to = to;
        input.urgent = urgent;
        input
    };

    // Routine progress (unaddressed or even addressed to owner) stays silent on board_only.
    let p_unaddr = f
        .post_input(&w1, make(BoardEventKind::Progress, vec![], false, "p-u"))
        .unwrap();
    assert!(
        p_unaddr.deliveries.is_empty(),
        "unaddressed routine progress wakes no one"
    );
    let p_to_owner = f
        .post_input(
            &w1,
            make(
                BoardEventKind::Progress,
                vec![owner_id.clone()],
                false,
                "p-o",
            ),
        )
        .unwrap();
    assert!(
        p_to_owner.deliveries.is_empty(),
        "routine progress addressed to owner stays on board_only without waking"
    );

    // Unaddressed Blocked wakes owner (Followup: non-urgent).
    let blocked = f
        .post_input(&w1, make(BoardEventKind::Blocked, vec![], false, "b-u"))
        .unwrap();
    assert_eq!(blocked.deliveries.len(), 1, "blocked must wake owner");
    assert_eq!(blocked.deliveries[0].member_id, owner_id);
    assert!(!blocked.deliveries[0].urgent);

    // Typed urgent: true wakes owner even on Progress (still non-fast-path for steer).
    let urgent_prog = f
        .post_input(&w1, make(BoardEventKind::Progress, vec![], true, "p-urg"))
        .unwrap();
    assert_eq!(
        urgent_prog.deliveries.len(),
        1,
        "urgent:true must wake owner"
    );
    assert_eq!(urgent_prog.deliveries[0].member_id, owner_id);
    assert!(!urgent_prog.deliveries[0].urgent);

    // Explicit owner-addressed Ask doorbell wakes owner (Followup).
    let ask_owner = f
        .post_input(
            &w1,
            make(BoardEventKind::Ask, vec![owner_id.clone()], false, "a-o"),
        )
        .unwrap();
    assert_eq!(ask_owner.deliveries.len(), 1, "direct ask must wake owner");
    assert_eq!(ask_owner.deliveries[0].member_id, owner_id);
    assert!(!ask_owner.deliveries[0].urgent);

    // Explicit owner-addressed Done doorbell wakes owner even while w2 is still active.
    let done_owner = f
        .post_input(
            &w1,
            make(BoardEventKind::Done, vec![owner_id.clone()], false, "d-o"),
        )
        .unwrap();
    assert_eq!(
        done_owner.deliveries.len(),
        1,
        "direct done must wake owner"
    );
    assert_eq!(done_owner.deliveries[0].member_id, owner_id);
    assert!(!done_owner.deliveries[0].urgent);
}

#[test]
fn board_only_owner_wakes_on_unaddressed_done_quiescence_when_all_workers_settle() {
    let mut f = fixture();
    let owner = ThreadId::new("thr_quiesce_owner");
    f.store
        .create_board(
            &owner,
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::for_new_board(None),
        )
        .unwrap();
    let board = BoardId::for_owner(&owner);
    let w1 = ThreadId::new("thr_quiesce_w1");
    let w2 = ThreadId::new("thr_quiesce_w2");
    f.store
        .add_child(&board, &w1, BoardTrustPartition::Personal)
        .unwrap();
    f.store
        .add_child(&board, &w2, BoardTrustPartition::Personal)
        .unwrap();
    let w1 = AuthenticatedPrincipal::personal_thread(w1);
    let w2 = AuthenticatedPrincipal::personal_thread(w2);
    let owner_id = owner_member(&f, &board);

    let done_input = |req: &str| {
        let mut input = f.input(BoardEventKind::Done, "finished", req);
        input.board_id = board.clone();
        input
    };

    // First worker posts unaddressed Done while w2 is still active -> no wake yet.
    let first = f.post_input(&w1, done_input("d-1")).unwrap();
    assert!(
        first.deliveries.is_empty(),
        "first worker done must not wake while w2 is still active"
    );

    // Second (last) worker posts unaddressed Done -> quiescence wakes owner once (Followup).
    let second = f.post_input(&w2, done_input("d-2")).unwrap();
    assert_eq!(
        second.deliveries.len(),
        1,
        "quiescence after last worker done must wake owner"
    );
    assert_eq!(second.deliveries[0].member_id, owner_id);
    assert!(!second.deliveries[0].urgent);
    assert!(second.wake_owner);

    // Crash/replay preserves the owed wake deterministically.
    let live_wakes = second.wakes(&board);
    assert_eq!(live_wakes.len(), 1);
    f.reopen();
    let owed = f.store.owed_wakes(&board).unwrap();
    assert_eq!(owed.len(), 1);
    assert_eq!(owed[0].request_id, live_wakes[0].request_id);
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

#[test]
fn pre_update_snapshot_backfills_last_post_seq_and_suppresses_false_unanswered_alert() {
    use goat2_board::diagnose_stall;
    use goat2_board::store::snapshot;

    let mut f = fixture();
    let (worker, worker_member) = f.child("thr_worker");
    let owner = f.owner_caller();
    let owner_id = owner_member(&f, &f.board);

    // Events seq 3..5 so the ask is seq 6 and the owner's replyTo answer is seq 7 (exact #6931).
    f.post(&owner, "setup 3", "s3").unwrap();
    f.post(&worker, "setup 4", "s4").unwrap();
    f.post(&owner, "setup 5", "s5").unwrap();

    let mut ask_in = f.input(BoardEventKind::Ask, "need decision", "ask-6");
    ask_in.to = vec![owner_id.clone()];
    ask_in.urgent = true;
    let ask = f.post_input(&worker, ask_in).unwrap().result.event;
    assert_eq!(ask.seq, 6);

    let mut answer_in = f.input(BoardEventKind::Answer, "approved", "ans-7");
    answer_in.reply_to = Some(ask.event_id.clone());
    let answer = f.post_input(&owner, answer_in).unwrap().result.event;
    assert_eq!(answer.seq, 7);

    // Owner reads up to seq 7, then flush snapshot.
    let _ = f.read_all(&owner);
    f.store.flush().unwrap();

    // Simulate pre-#6822 state.json where `lastPostSeqByMember` did not exist yet.
    let state_path = f.dir.path().join("thr_owner/board/state.json");
    let mut raw: serde_json::Value = snapshot::read(&state_path).unwrap();
    raw["state"]
        .as_object_mut()
        .unwrap()
        .remove("lastPostSeqByMember");
    snapshot::write(&state_path, &raw).unwrap();

    f.reopen();
    let (_, snap) = f.store.stall_snapshot(&f.board).unwrap();
    let owner_info = snap
        .members
        .iter()
        .find(|m| m.member_id == owner_id)
        .unwrap();
    let worker_info = snap
        .members
        .iter()
        .find(|m| m.member_id == worker_member.member_id)
        .unwrap();
    assert_eq!(
        owner_info.last_post_seq,
        Some(7),
        "owner last_post_seq must be backfilled from retained events on load"
    );
    assert_eq!(
        worker_info.last_post_seq,
        Some(6),
        "worker last_post_seq must be backfilled from retained events on load"
    );
    let diagnosis = diagnose_stall(&snap);
    assert!(
        !diagnosis.stalled,
        "pre-update board with seq 6 ask + seq 7 replyTo answer must not stall: {diagnosis:?}"
    );

    // Flushing persists the backfilled `lastPostSeqByMember` to state.json for future opens.
    f.store.flush().unwrap();
    let persisted: serde_json::Value = snapshot::read(&state_path).unwrap();
    assert_eq!(
        persisted["state"]["lastPostSeqByMember"][owner_id.as_str()].as_u64(),
        Some(7)
    );
    assert_eq!(
        persisted["state"]["lastPostSeqByMember"][worker_member.member_id.as_str()].as_u64(),
        Some(6)
    );
}

#[test]
fn resolved_ack_clears_class_c_unanswered_addressed_stall_alert() {
    use goat2_board::diagnose_stall;
    use goat2_contracts::BoardStallClass;

    let mut f = fixture();
    let (worker, worker_member) = f.child("thr_worker");
    let owner = f.owner_caller();
    let owner_id = owner_member(&f, &f.board);

    // Worker asks owner directly; owner reads without posting a reply -> class (c) stall.
    let mut ask_in = f.input(BoardEventKind::Ask, "can we ship?", "ack-ask-1");
    ask_in.to = vec![owner_id.clone()];
    ask_in.urgent = true;
    let ask = f.post_input(&worker, ask_in).unwrap().result.event;
    let _ = f.read_all(&owner);

    let (_, snap_before) = f.store.stall_snapshot(&f.board).unwrap();
    let d_before = diagnose_stall(&snap_before);
    assert!(d_before.stalled);
    assert_eq!(d_before.class, Some(BoardStallClass::UnansweredAddressed));
    assert_eq!(d_before.target_member_id, Some(owner_id.clone()));

    // A `Read` ack alone does NOT resolve the ask.
    f.store
        .ack(
            &owner,
            &BoardAckInput {
                board_id: f.board.clone(),
                event_id: ask.event_id.clone(),
                state: BoardDeliveryState::Read,
            },
        )
        .unwrap();
    let (_, snap_read) = f.store.stall_snapshot(&f.board).unwrap();
    assert!(
        diagnose_stall(&snap_read).stalled,
        "read ack must not clear unanswered ask"
    );

    // A `Resolved` ack from the target clears class (c) stall.
    f.store
        .ack(
            &owner,
            &BoardAckInput {
                board_id: f.board.clone(),
                event_id: ask.event_id.clone(),
                state: BoardDeliveryState::Resolved,
            },
        )
        .unwrap();
    let (_, snap_resolved) = f.store.stall_snapshot(&f.board).unwrap();
    let d_resolved = diagnose_stall(&snap_resolved);
    assert!(
        !d_resolved.stalled,
        "resolved ack from target must clear class (c) stall: {d_resolved:?}"
    );

    // Person-resolved ack also clears class (c) for owner across reopen.
    let mut ask2_in = f.input(BoardEventKind::Ask, "person ok?", "ack-ask-person");
    ask2_in.to = vec![owner_id.clone()];
    let ask2 = f.post_input(&worker, ask2_in).unwrap().result.event;
    let _ = f.read_all(&owner);
    assert_eq!(
        diagnose_stall(&f.store.stall_snapshot(&f.board).unwrap().1).class,
        Some(BoardStallClass::UnansweredAddressed)
    );
    f.store
        .ack(
            &AuthenticatedPrincipal::Person,
            &BoardAckInput {
                board_id: f.board.clone(),
                event_id: ask2.event_id.clone(),
                state: BoardDeliveryState::Resolved,
            },
        )
        .unwrap();
    f.reopen();
    assert!(
        !diagnose_stall(&f.store.stall_snapshot(&f.board).unwrap().1).stalled,
        "person resolved ack must clear class (c) for owner across reopen"
    );

    // Worker-resolved ack clears class (c) for an owner-addressed instruction across reopen.
    let mut instr_in = f.input(BoardEventKind::Instruction, "run checks", "ack-instr-2");
    instr_in.to = vec![worker_member.member_id.clone()];
    let instr = f.post_input(&owner, instr_in).unwrap().result.event;
    let _ = f.read_all(&worker);
    let (_, snap_w_before) = f.store.stall_snapshot(&f.board).unwrap();
    assert_eq!(
        diagnose_stall(&snap_w_before).class,
        Some(BoardStallClass::UnansweredAddressed)
    );
    f.store
        .ack(
            &worker,
            &BoardAckInput {
                board_id: f.board.clone(),
                event_id: instr.event_id.clone(),
                state: BoardDeliveryState::Resolved,
            },
        )
        .unwrap();
    f.reopen();
    let (_, snap_w_after) = f.store.stall_snapshot(&f.board).unwrap();
    assert!(
        !diagnose_stall(&snap_w_after).stalled,
        "worker resolved ack must persist across reopen and clear class (c)"
    );
}

#[test]
fn stall_tracker_persists_cap_and_dormancy_across_store_reopen() {
    use goat2_board::{BoardStallTracker, StallDecision, StallMonitorConfig};

    let mut f = fixture();
    let (worker, worker_member) = f.child("thr_worker");
    let owner = f.owner_caller();

    let mut instr_in = f.input(BoardEventKind::Instruction, "do task", "cap-i1");
    instr_in.to = vec![worker_member.member_id.clone()];
    f.post_input(&owner, instr_in).unwrap();
    let _ = f.read_all(&worker);

    let cfg = StallMonitorConfig {
        grace_ms: 100,
        alert_interval_ms: 200,
        max_alerts_per_signature: 3,
        dormant_after_ms: 60_000,
    };

    let (summary, snap) = f.store.stall_snapshot(&f.board).unwrap();
    {
        let mut tracker = BoardStallTracker::open(f.dir.path().to_path_buf(), cfg);
        tracker.on_board_post(&f.board, summary.high_water, 1_000);
        assert!(matches!(
            tracker.evaluate(&snap, 1_050),
            StallDecision::Pending { alerts_sent: 0, .. }
        ));
        assert!(matches!(
            tracker.evaluate(&snap, 1_150),
            StallDecision::EmitWake { alerts_sent: 1, .. }
        ));
        assert!(matches!(
            tracker.evaluate(&snap, 1_400),
            StallDecision::EmitWake { alerts_sent: 2, .. }
        ));
        assert!(matches!(
            tracker.evaluate(&snap, 1_650),
            StallDecision::EmitWake { alerts_sent: 3, .. }
        ));
        assert!(matches!(
            tracker.evaluate(&snap, 1_900),
            StallDecision::Capped { alerts_sent: 3, .. }
        ));
    }

    // Reopen both FileBoardStore and BoardStallTracker (full host restart).
    f.reopen();
    let (summary2, snap2) = f.store.stall_snapshot(&f.board).unwrap();
    let mut tracker2 = BoardStallTracker::open(f.dir.path().to_path_buf(), cfg);
    tracker2.on_board_post(&f.board, summary2.high_water, 5_000);
    assert!(
        tracker2.active_boards().is_empty(),
        "capped board must not re-arm on reload"
    );
    assert_eq!(
        tracker2.state_for_high_water(&f.board, summary2.high_water),
        (3, true)
    );
    assert!(matches!(
        tracker2.evaluate(&snap2, 5_500),
        StallDecision::Dormant { alerts_sent: 3, .. }
    ));
}
