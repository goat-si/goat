//! Store behaviour: identity, payload limits, idempotency, read/wait races, cursors, join isolation,
//! plan revisions and tombstones.

mod common;

use common::*;
use goat2_board::store::BoardStore;
use goat2_board::validate::NoAttachments;
use goat2_board::{AuthenticatedPrincipal, BoardError};
use goat2_contracts::{
    BOARD_TEXT_MAX_BYTES, BoardAckInput, BoardDeliveryState, BoardEventKind, BoardId,
    BoardJoinInput, BoardLeaveInput, BoardMembersInput, BoardPlanUpdateInput, BoardReadInput,
    BoardWaitFilter, BoardWaitInput, BoardWaitResult, ThreadId,
};

fn wait_input(f: &Fixture, after: u64) -> BoardWaitInput {
    BoardWaitInput {
        board_id: f.board.clone(),
        epoch: f.store.summary(&f.board).unwrap().unwrap().epoch,
        after_seq: after,
        filter: BoardWaitFilter::default(),
        timeout_ms: Some(60_000),
        until_answer_to: None,
    }
}

#[test]
fn f01_board_is_anchored_to_owner_and_sequence_is_gapless_across_reopen() {
    let mut f = fixture();
    let summary = f.store.summary(&f.board).unwrap().unwrap();
    assert_eq!(summary.board_id, BoardId::for_owner(&f.owner));
    assert_eq!(summary.owner_thread_id, f.owner);
    let epoch = summary.epoch.clone();
    for i in 0..5 {
        f.post(&AuthenticatedPrincipal::Person, "step", &format!("r{i}"))
            .unwrap();
    }
    f.reopen();
    f.post(&AuthenticatedPrincipal::Person, "after reopen", "r9")
        .unwrap();
    let read = f.read_all(&AuthenticatedPrincipal::Person);
    let seqs: Vec<u64> = read.events.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (1..=7).collect::<Vec<_>>());
    assert_eq!(read.epoch, epoch);
    assert!(f.dir.path().join("thr_owner/board/board.jsonl").is_file());
}

#[test]
fn f02_oversize_post_changes_nothing() {
    let f = fixture();
    let journal = f.dir.path().join("thr_owner/board/board.jsonl");
    let before = std::fs::read(&journal).unwrap();
    let summary = f.store.summary(&f.board).unwrap().unwrap();
    let error = f
        .post(
            &AuthenticatedPrincipal::Person,
            &"x".repeat(BOARD_TEXT_MAX_BYTES + 1),
            "big",
        )
        .unwrap_err();
    assert!(matches!(error, BoardError::PayloadTooLarge { .. }));
    assert_eq!(std::fs::read(&journal).unwrap(), before);
    assert_eq!(f.store.summary(&f.board).unwrap().unwrap(), summary);
    // The same request id is still free: nothing was recorded for it.
    f.post(&AuthenticatedPrincipal::Person, "fits", "big")
        .unwrap();
}

#[test]
fn f04_idempotent_replay_survives_reopen_and_conflicts_on_new_payload() {
    let mut f = fixture();
    let first = f
        .post(&AuthenticatedPrincipal::Person, "once", "req-1")
        .unwrap();
    assert!(!first.result.replayed);
    f.reopen();
    let again = f
        .post(&AuthenticatedPrincipal::Person, "once", "req-1")
        .unwrap();
    assert!(again.result.replayed);
    assert_eq!(again.result.event, first.result.event);
    let conflict = f
        .post(&AuthenticatedPrincipal::Person, "different", "req-1")
        .unwrap_err();
    assert_eq!(
        conflict,
        BoardError::IdempotencyConflict {
            event_id: first.result.event.event_id.clone()
        }
    );
    // Another caller may use the same request id.
    let owner = f.owner_caller();
    assert!(!f.post(&owner, "once", "req-1").unwrap().result.replayed);
    assert_eq!(f.read_all(&AuthenticatedPrincipal::Person).high_water, 3);
}

#[test]
fn f04_replay_after_compaction_reports_the_compacted_event() {
    let f = fixture();
    let first = f
        .post(&AuthenticatedPrincipal::Person, "early", "early")
        .unwrap();
    for i in 0..10 {
        f.post(&AuthenticatedPrincipal::Person, "later", &format!("l{i}"))
            .unwrap();
    }
    f.store.compact(&f.board, 3).unwrap();
    let error = f
        .post(&AuthenticatedPrincipal::Person, "early", "early")
        .unwrap_err();
    assert_eq!(
        error,
        BoardError::EventCompacted {
            event_id: first.result.event.event_id,
            seq: 2
        }
    );
}

#[test]
fn f06_event_posted_between_read_and_wait_is_returned_not_parked() {
    let f = fixture();
    let (reader, _) = f.child("thr_reader");
    let cursor = f.read_all(&reader).high_water;
    f.post(
        &AuthenticatedPrincipal::Person,
        "arrived in between",
        "between",
    )
    .unwrap();
    match f.store.wait(&reader, &wait_input(&f, cursor)).unwrap() {
        BoardWaitResult::Ready { events, .. } => {
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].text, "arrived in between");
        }
        other => panic!("expected ready, got {other:?}"),
    }
    let parked = f.store.wait(&reader, &wait_input(&f, cursor + 1)).unwrap();
    let BoardWaitResult::Parked { waiter } = parked else {
        panic!("expected parked");
    };
    let outcome = f
        .post(&AuthenticatedPrincipal::Person, "wakes it", "wake")
        .unwrap();
    assert_eq!(outcome.woken.len(), 1);
    assert_eq!(outcome.woken[0].0.waiter_id, waiter.waiter_id);
    assert_eq!(outcome.woken[0].1, ThreadId::new("thr_reader"));
}

#[test]
fn f09_old_cursor_after_compaction_is_expired_with_resync_point() {
    let f = fixture();
    for i in 0..20 {
        f.post(&AuthenticatedPrincipal::Person, "e", &format!("c{i}"))
            .unwrap();
    }
    let retained = f.store.compact(&f.board, 5).unwrap();
    assert_eq!(retained, 17);
    let error = f
        .read_after(&AuthenticatedPrincipal::Person, 3)
        .unwrap_err();
    assert_eq!(
        error,
        BoardError::CursorExpired {
            retained_from_seq: 17,
            high_water: 21
        }
    );
    let body = error.to_body();
    assert_eq!(body.retained_from_seq, Some(17));
    let resync = f
        .read_after(&AuthenticatedPrincipal::Person, retained - 1)
        .unwrap();
    assert_eq!(resync.events.first().map(|e| e.seq), Some(17));
    assert_eq!(resync.events.len(), 5);
    let ahead = f
        .read_after(&AuthenticatedPrincipal::Person, 99)
        .unwrap_err();
    assert_eq!(ahead, BoardError::CursorAhead { high_water: 21 });
}

#[test]
fn f10_foreign_epoch_is_refused_with_current_epoch() {
    let f = fixture();
    let error = f
        .store
        .read(
            &AuthenticatedPrincipal::Person,
            &BoardReadInput {
                tail: None,
                seqs: vec![],
                channel: None,
                compact: false,
                board_id: f.board.clone(),
                after_seq: Some(0),
                epoch: Some(goat2_contracts::BoardEpoch::new("old")),
                limit: None,
                query: None,
            },
        )
        .unwrap_err();
    let current = f.store.summary(&f.board).unwrap().unwrap().epoch;
    assert_eq!(
        error,
        BoardError::EpochMismatch {
            current_epoch: current.clone(),
            high_water: 1
        }
    );
    assert_eq!(error.to_body().current_epoch, Some(current));
}

#[test]
fn f12_explicit_joiner_sees_nothing_before_it_joined_even_after_reopen() {
    let mut f = fixture();
    let secret = f
        .post(
            &AuthenticatedPrincipal::Person,
            "before the join: alpha",
            "a",
        )
        .unwrap();
    let (child, _) = f.child("thr_child");
    let joiner = AuthenticatedPrincipal::personal_thread(ThreadId::new("thr_joiner"));
    let joined = f
        .store
        .join(
            &joiner,
            &BoardJoinInput {
                alias: None,
                channels: vec![],
                board_id: f.board.clone(),
            },
        )
        .unwrap();
    assert_eq!(joined.membership.joined_at_seq, 4);
    f.post(
        &AuthenticatedPrincipal::Person,
        "after the join: alpha",
        "b",
    )
    .unwrap();
    for _ in 0..2 {
        let visible: Vec<String> = f
            .read_all(&joiner)
            .events
            .into_iter()
            .map(|e| e.text)
            .collect();
        assert!(
            !visible.iter().any(|t| t.starts_with("before")),
            "{visible:?}"
        );
        assert!(visible.iter().any(|t| t.starts_with("after")));
        let searched = f
            .store
            .read(
                &joiner,
                &BoardReadInput {
                    tail: None,
                    seqs: vec![],
                    channel: None,
                    compact: false,
                    board_id: f.board.clone(),
                    after_seq: None,
                    epoch: None,
                    limit: None,
                    query: Some("ALPHA".into()),
                },
            )
            .unwrap();
        assert_eq!(searched.events.len(), 1);
        let mut quote = f.input(BoardEventKind::Answer, "quoting", "q");
        quote.reply_to = Some(secret.result.event.event_id.clone());
        assert_eq!(
            f.post_input(&joiner, quote).unwrap_err(),
            BoardError::HistoryBlocked
        );
        let from_start = f.read_after(&joiner, 0).unwrap();
        assert!(from_start.events.iter().all(|e| e.seq >= 4));
        // An implicit child sees the board from its first event.
        assert_eq!(f.read_all(&child).events.first().map(|e| e.seq), Some(1));
        f.reopen();
    }
}

#[test]
fn f13_plan_revision_is_compare_and_swap_and_survives_reopen() {
    let mut f = fixture();
    let board = f.board.clone();
    let update = |expected| BoardPlanUpdateInput {
        board_id: board.clone(),
        expected_revision: expected,
        goal: Some(goat2_contracts::BoardGoal {
            title: "Ship".into(),
            line: "One ordered history.".into(),
        }),
        outcomes: vec![goat2_contracts::BoardOutcome {
            channel: None,
            members: vec![],
            id: "o1".into(),
            text: "Crash safe.".into(),
        }],
    };
    let plan = f
        .store
        .plan_update(&AuthenticatedPrincipal::Person, &update(0))
        .unwrap()
        .plan;
    assert_eq!(plan.revision, 1);
    assert_eq!(
        f.store
            .plan_update(&AuthenticatedPrincipal::Person, &update(0))
            .unwrap_err(),
        BoardError::PlanConflict {
            current_revision: 1
        }
    );
    let (worker, _) = f.child("thr_worker");
    assert!(matches!(
        f.store.plan_update(&worker, &update(1)).unwrap_err(),
        BoardError::Forbidden(_)
    ));
    f.reopen();
    let read = f
        .store
        .plan_read(
            &worker,
            &goat2_contracts::BoardPlanReadInput {
                board_id: f.board.clone(),
            },
        )
        .unwrap();
    assert_eq!(read.plan, plan);
    assert_eq!(
        f.store
            .plan_update(&f.owner_caller(), &update(1))
            .unwrap()
            .plan
            .revision,
        2
    );
}

#[test]
fn f15_receipts_move_forward_only_and_read_is_not_resolved() {
    let f = fixture();
    let (worker, member) = f.child("thr_worker");
    let mut input = f.input(BoardEventKind::Instruction, "do it", "i1");
    input.to = vec![member.member_id.clone()];
    let posted = f
        .post_input(&AuthenticatedPrincipal::Person, input)
        .unwrap();
    assert_eq!(posted.deliveries.len(), 1);
    let event_id = posted.result.event.event_id.clone();
    let accepted = f
        .store
        .mark_accepted(&f.board, &event_id, &member.member_id)
        .unwrap();
    assert_eq!(accepted.state, BoardDeliveryState::Accepted);
    let ack = |state| BoardAckInput {
        board_id: f.board.clone(),
        event_id: event_id.clone(),
        state,
    };
    assert_eq!(
        f.store
            .ack(&worker, &ack(BoardDeliveryState::Read))
            .unwrap()
            .receipt
            .state,
        BoardDeliveryState::Read
    );
    assert_eq!(
        f.store
            .ack(&worker, &ack(BoardDeliveryState::Resolved))
            .unwrap()
            .receipt
            .state,
        BoardDeliveryState::Resolved
    );
    assert_eq!(
        f.store
            .ack(&worker, &ack(BoardDeliveryState::Read))
            .unwrap()
            .receipt
            .state,
        BoardDeliveryState::Resolved
    );
    assert!(
        f.store
            .ack(&worker, &ack(BoardDeliveryState::Accepted))
            .is_err()
    );
}

#[test]
fn f27_tombstone_blocks_writes_cancels_waiters_and_late_acks_do_not_revive() {
    let mut f = fixture();
    let (worker, member) = f.child("thr_worker");
    let mut input = f.input(BoardEventKind::Instruction, "pending", "p1");
    input.to = vec![member.member_id.clone()];
    let posted = f
        .post_input(&AuthenticatedPrincipal::Person, input)
        .unwrap();
    let cursor = f.read_all(&worker).high_water;
    let BoardWaitResult::Parked { waiter } =
        f.store.wait(&worker, &wait_input(&f, cursor)).unwrap()
    else {
        panic!("expected parked");
    };
    let outcome = f
        .store
        .tombstone(&f.board, &AuthenticatedPrincipal::Person)
        .unwrap();
    assert_eq!(outcome.cancelled_waiters, vec![waiter.waiter_id]);
    assert_eq!(outcome.cancelled_deliveries, 1);
    for _ in 0..2 {
        assert_eq!(
            f.post(&AuthenticatedPrincipal::Person, "x", "late")
                .unwrap_err(),
            BoardError::Tombstoned
        );
        let late_ack = f.store.ack(
            &worker,
            &BoardAckInput {
                board_id: f.board.clone(),
                event_id: posted.result.event.event_id.clone(),
                state: BoardDeliveryState::Resolved,
            },
        );
        assert_eq!(late_ack.unwrap_err(), BoardError::Tombstoned);
        let joiner = AuthenticatedPrincipal::personal_thread(ThreadId::new("thr_late"));
        assert_eq!(
            f.store
                .join(
                    &joiner,
                    &BoardJoinInput {
                        alias: None,
                        channels: vec![],
                        board_id: f.board.clone()
                    }
                )
                .unwrap_err(),
            BoardError::Tombstoned
        );
        assert!(matches!(
            f.store.wait(&worker, &wait_input(&f, cursor)).unwrap(),
            BoardWaitResult::Cancelled { .. }
        ));
        assert_eq!(
            f.store
                .create_board(
                    &f.owner,
                    goat2_contracts::BoardTrustPartition::Personal,
                    goat2_board::BoardEffectiveWakePolicy::Always
                )
                .unwrap_err(),
            BoardError::Tombstoned
        );
        let summary = f.store.summary(&f.board).unwrap().unwrap();
        assert!(summary.tombstoned);
        // History stays readable.
        assert!(
            !f.read_all(&AuthenticatedPrincipal::Person)
                .events
                .is_empty()
        );
        f.reopen();
    }
}

#[test]
fn membership_join_leave_and_stale_threads() {
    let f = fixture();
    let joiner = AuthenticatedPrincipal::personal_thread(ThreadId::new("thr_j"));
    let first = f
        .store
        .join(
            &joiner,
            &BoardJoinInput {
                alias: None,
                channels: vec![],
                board_id: f.board.clone(),
            },
        )
        .unwrap();
    let left = f
        .store
        .leave(
            &joiner,
            &BoardLeaveInput {
                board_id: f.board.clone(),
            },
        )
        .unwrap();
    assert_eq!(left.member_id, first.membership.member_id);
    let after_leave = f.store.read(
        &joiner,
        &BoardReadInput {
            tail: None,
            seqs: vec![],
            channel: None,
            compact: false,
            board_id: f.board.clone(),
            after_seq: None,
            epoch: None,
            limit: None,
            query: None,
        },
    );
    assert_eq!(after_leave.unwrap_err(), BoardError::NotMember);
    let again = f
        .store
        .join(
            &joiner,
            &BoardJoinInput {
                alias: None,
                channels: vec![],
                board_id: f.board.clone(),
            },
        )
        .unwrap();
    assert_eq!(again.membership.membership_generation, 2);
    assert_ne!(again.membership.member_id, first.membership.member_id);
    let owner_leave = f.store.leave(
        &f.owner_caller(),
        &BoardLeaveInput {
            board_id: f.board.clone(),
        },
    );
    assert!(matches!(owner_leave.unwrap_err(), BoardError::Forbidden(_)));
}

#[test]
fn a_child_that_left_is_never_enrolled_again_implicitly() {
    let mut f = fixture();
    let child_id = ThreadId::new("thr_child");
    let child = AuthenticatedPrincipal::personal_thread(child_id.clone());
    let personal = goat2_contracts::BoardTrustPartition::Personal;
    let first = f.store.add_child(&f.board, &child_id, personal).unwrap();
    // A second implicit enrolment while active returns the same membership.
    let same = f.store.add_child(&f.board, &child_id, personal).unwrap();
    assert_eq!(same.member_id, first.member_id);
    f.store
        .leave(
            &child,
            &BoardLeaveInput {
                board_id: f.board.clone(),
            },
        )
        .unwrap();
    assert!(matches!(
        f.store
            .add_child(&f.board, &child_id, personal)
            .unwrap_err(),
        BoardError::Forbidden(_)
    ));
    // The refusal survives a reopen (generations are part of the snapshot and journal).
    f.reopen();
    assert!(matches!(
        f.store
            .add_child(&f.board, &child_id, personal)
            .unwrap_err(),
        BoardError::Forbidden(_)
    ));
    // Only an explicit join brings it back, from the next sequence.
    let again = f
        .store
        .join(
            &child,
            &BoardJoinInput {
                alias: None,
                channels: vec![],
                board_id: f.board.clone(),
            },
        )
        .unwrap();
    assert_eq!(again.membership.membership_generation, 2);
    assert_eq!(
        again.membership.origin,
        goat2_contracts::BoardMembershipOrigin::ExplicitJoin
    );
}

#[test]
fn non_members_and_external_threads_are_kept_apart() {
    let f = fixture();
    let stranger = AuthenticatedPrincipal::personal_thread(ThreadId::new("thr_stranger"));
    assert_eq!(
        f.post(&stranger, "hi", "s").unwrap_err(),
        BoardError::NotMember
    );
    let external = AuthenticatedPrincipal::thread(
        ThreadId::new("thr_channel"),
        goat2_contracts::BoardTrustPartition::External,
    );
    f.store
        .join(
            &external,
            &BoardJoinInput {
                alias: None,
                channels: vec![],
                board_id: f.board.clone(),
            },
        )
        .unwrap();
    let posted = f
        .post(&external, "please approve", "e1")
        .unwrap()
        .result
        .event;
    assert!(matches!(
        posted.provenance,
        goat2_contracts::BoardProvenance::UntrustedData { .. }
    ));
    let authority = goat2_board::trust::authority_of(&posted);
    assert!(
        !authority.may_grant_approval
            && !authority.may_drive_screen
            && !authority.may_invoke_skills
    );
    // The same thread claiming the personal partition is refused.
    let spoof = AuthenticatedPrincipal::personal_thread(ThreadId::new("thr_channel"));
    assert!(matches!(
        f.post(&spoof, "x", "e2").unwrap_err(),
        BoardError::Forbidden(_)
    ));
    let members = f
        .store
        .members(
            &AuthenticatedPrincipal::Person,
            &BoardMembersInput {
                board_id: f.board.clone(),
                include_inactive: false,
            },
        )
        .unwrap();
    assert_eq!(members.members.len(), 2);
    let _ = NoAttachments;
}

#[test]
fn wakes_stay_pending_across_a_restart_until_the_host_confirms_them() {
    let mut f = fixture();
    let (reader, _) = f.child("thr_reader");
    let cursor = f.read_all(&reader).high_water;
    let BoardWaitResult::Parked { waiter } =
        f.store.wait(&reader, &wait_input(&f, cursor)).unwrap()
    else {
        panic!("expected parked");
    };
    let outcome = f
        .post(&AuthenticatedPrincipal::Person, "news", "n1")
        .unwrap();
    assert_eq!(outcome.woken.len(), 1);
    // The host crashed before delivering the wake.
    f.reopen();
    let pending = f.store.pending_wakes(&f.board).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].0.waiter_id, waiter.waiter_id);
    assert_eq!(pending[0].1, ThreadId::new("thr_reader"));
    f.store
        .close_waiter(&f.board, &waiter.waiter_id, "delivered")
        .unwrap();
    assert!(f.store.pending_wakes(&f.board).unwrap().is_empty());
    // A new wait replaces the member's older waiter.
    let first = f.store.wait(&reader, &wait_input(&f, cursor + 1)).unwrap();
    let second = f.store.wait(&reader, &wait_input(&f, cursor + 1)).unwrap();
    let (BoardWaitResult::Parked { waiter: a }, BoardWaitResult::Parked { waiter: b }) =
        (first, second)
    else {
        panic!("expected parked twice");
    };
    assert_ne!(a.waiter_id, b.waiter_id);
    let outcome = f
        .post(&AuthenticatedPrincipal::Person, "again", "n2")
        .unwrap();
    assert_eq!(outcome.woken.len(), 1);
    assert_eq!(outcome.woken[0].0.waiter_id, b.waiter_id);
}

#[test]
fn an_escalation_is_a_durable_delivery_to_the_owner() {
    let mut f = fixture();
    let (worker, _) = f.child("thr_worker");
    let mut blocked = f.input(BoardEventKind::Blocked, "need a key", "b1");
    blocked.urgent = true;
    let outcome = f.post_input(&worker, blocked).unwrap();
    assert!(outcome.wake_owner);
    assert_eq!(outcome.deliveries.len(), 1);
    assert_eq!(outcome.deliveries[0].thread_key, f.owner);
    f.reopen();
    let pending = f.store.pending_deliveries(&f.board).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].thread_key, f.owner);
    assert!(pending[0].urgent);
    f.store
        .mark_accepted(&f.board, &pending[0].event_id, &pending[0].member_id)
        .unwrap();
    assert!(f.store.pending_deliveries(&f.board).unwrap().is_empty());
    // A routine progress note does not wake the owner.
    let quiet = f.post(&worker, "halfway", "p1").unwrap();
    assert!(!quiet.wake_owner && quiet.deliveries.is_empty());
}

#[test]
fn f09_compaction_keeps_events_that_unconfirmed_work_still_needs() {
    let f = fixture();
    let (_worker, member) = f.child("thr_worker");
    let mut input = f.input(BoardEventKind::Instruction, "keep me", "k1");
    input.to = vec![member.member_id.clone()];
    let queued = f
        .post_input(&AuthenticatedPrincipal::Person, input)
        .unwrap()
        .result
        .event;
    for i in 0..20 {
        f.post(&AuthenticatedPrincipal::Person, "filler", &format!("f{i}"))
            .unwrap();
    }
    let retained = f.store.compact(&f.board, 3).unwrap();
    assert!(
        retained <= queued.seq,
        "retained {retained} dropped queued seq {}",
        queued.seq
    );
    let pending = f.store.pending_deliveries(&f.board).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        f.read_after(&AuthenticatedPrincipal::Person, queued.seq - 1)
            .unwrap()
            .events[0],
        queued
    );
    f.store
        .mark_accepted(&f.board, &queued.event_id, &member.member_id)
        .unwrap();
    assert_eq!(
        f.store.compact(&f.board, 3).unwrap(),
        f.read_all(&AuthenticatedPrincipal::Person).high_water - 2
    );
}

#[test]
fn f27_tombstone_cancellations_stay_owed_until_the_host_closes_them() {
    let mut f = fixture();
    let (reader, _) = f.child("thr_reader");
    let cursor = f.read_all(&reader).high_water;
    let BoardWaitResult::Parked { waiter } =
        f.store.wait(&reader, &wait_input(&f, cursor)).unwrap()
    else {
        panic!("expected parked");
    };
    f.store
        .tombstone(&f.board, &AuthenticatedPrincipal::Person)
        .unwrap();
    f.reopen();
    let owed = f.store.pending_wakes(&f.board).unwrap();
    assert_eq!(owed.len(), 1);
    assert_eq!(owed[0].0.waiter_id, waiter.waiter_id);
    f.store
        .close_waiter(&f.board, &waiter.waiter_id, "cancelled")
        .unwrap();
    assert!(f.store.pending_wakes(&f.board).unwrap().is_empty());
    assert_eq!(
        f.post(&AuthenticatedPrincipal::Person, "x", "x")
            .unwrap_err(),
        BoardError::Tombstoned
    );
}

#[test]
fn f08_a_satisfied_synchronous_wait_blocks_crossed_waits_until_confirmed() {
    let f = fixture();
    let (a, member_a) = f.child("thr_a");
    let (b, member_b) = f.child("thr_b");
    let mut ask = f.input(BoardEventKind::Ask, "which branch?", "ask-a");
    ask.to = vec![member_b.member_id.clone()];
    let ask = f.post_input(&a, ask).unwrap().result.event;
    let mut input = wait_input(&f, ask.seq);
    input.until_answer_to = Some(ask.event_id.clone());
    let BoardWaitResult::Parked { waiter } = f.store.wait(&a, &input).unwrap() else {
        panic!("expected parked");
    };
    assert_eq!(f.store.wait_edge_count(), 1);
    // B asks A back and tries to block on it: crossed while A still waits.
    let mut back = f.input(BoardEventKind::Ask, "which test?", "ask-b");
    back.to = vec![member_a.member_id.clone()];
    let back = f.post_input(&b, back).unwrap().result.event;
    let mut crossed = wait_input(&f, back.seq);
    crossed.until_answer_to = Some(back.event_id.clone());
    assert_eq!(
        f.store.wait(&b, &crossed).unwrap_err(),
        BoardError::CrossedDeadlock {
            existing_request_id: ask.event_id.clone()
        }
    );
    // B answers: A's wait is satisfied, but A stays blocked until the host confirms the wake.
    let mut answer = f.input(BoardEventKind::Answer, "main", "ans-b");
    answer.reply_to = Some(ask.event_id.clone());
    let outcome = f.post_input(&b, answer).unwrap();
    assert_eq!(outcome.woken.len(), 1);
    assert_eq!(f.store.wait_edge_count(), 1);
    let mut crossed = wait_input(&f, outcome.result.event.seq);
    crossed.until_answer_to = Some(back.event_id.clone());
    assert!(matches!(
        f.store.wait(&b, &crossed).unwrap_err(),
        BoardError::CrossedDeadlock { .. }
    ));
    f.store
        .close_waiter(&f.board, &waiter.waiter_id, "delivered")
        .unwrap();
    assert_eq!(f.store.wait_edge_count(), 0);
    assert!(matches!(
        f.store.wait(&b, &crossed).unwrap(),
        BoardWaitResult::Parked { .. }
    ));
}

#[test]
fn answer_wait_stays_owed_across_restart_until_confirmed() {
    let mut f = fixture();
    let (worker, member) = f.child("thr_worker");
    let mut ask = f.input(BoardEventKind::Ask, "branch?", "question");
    ask.to = vec![member.member_id];
    let ask = f.post_input(&f.owner_caller(), ask).unwrap().result.event;
    let mut wait = wait_input(&f, ask.seq);
    wait.until_answer_to = Some(ask.event_id.clone());
    let BoardWaitResult::Parked { waiter } = f.store.wait(&f.owner_caller(), &wait).unwrap() else {
        panic!("expected to park");
    };
    let mut answer = f.input(BoardEventKind::Answer, "main", "response");
    answer.reply_to = Some(ask.event_id);
    f.post_input(&worker, answer).unwrap();
    f.reopen();
    let owed = f.store.owed_wakes(&f.board).unwrap();
    let wake = owed
        .iter()
        .find(|wake| wake.thread == f.owner)
        .expect("owed answer");
    assert!(wake.request_id.ends_with(waiter.waiter_id.as_str()));
    f.store.confirm_wake(wake).unwrap();
    assert!(f.store.pending_wakes(&f.board).unwrap().is_empty());
}

#[test]
fn answer_wait_ignores_late_posts_even_before_the_timer_runs() {
    let f = fixture();
    let (worker, member) = f.child("thr_worker");
    let mut ask = f.input(BoardEventKind::Ask, "branch?", "question");
    ask.to = vec![member.member_id];
    let ask = f.post_input(&f.owner_caller(), ask).unwrap().result.event;
    let mut wait = wait_input(&f, ask.seq);
    wait.until_answer_to = Some(ask.event_id.clone());
    let parked = f.store.wait(&f.owner_caller(), &wait).unwrap();
    assert!(matches!(parked, BoardWaitResult::Parked { .. }));
    f.clock.advance(60_000);
    let mut answer = f.input(BoardEventKind::Answer, "late", "late-response");
    answer.reply_to = Some(ask.event_id);
    let posted = f.post_input(&worker, answer).unwrap();
    assert!(posted.woken.is_empty());
    assert!(f.store.pending_wakes(&f.board).unwrap().is_empty());
}

#[test]
fn answer_wait_recovery_keeps_the_original_broadcast_recipients() {
    let mut f = fixture();
    f.child("thr_original");
    let owner = f.owner_caller();
    let mut ask = f.input(BoardEventKind::Ask, "branch?", "broadcast");
    ask.broadcast = true;
    let asked = f.post_input(&owner, ask).unwrap().result.event;
    let mut wait = wait_input(&f, asked.seq);
    wait.until_answer_to = Some(asked.event_id);
    assert!(matches!(
        f.store.wait(&owner, &wait).unwrap(),
        BoardWaitResult::Parked { .. }
    ));
    let (late, _) = f.child("thr_late");
    let back = f.input(BoardEventKind::Ask, "what changed?", "late-ask");
    let asked = f.post_input(&late, back).unwrap().result.event;
    let mut wait = wait_input(&f, asked.seq);
    wait.until_answer_to = Some(asked.event_id);
    assert!(matches!(
        f.store.wait(&late, &wait).unwrap(),
        BoardWaitResult::Parked { .. }
    ));
    assert_eq!(f.store.wait_edge_count(), 2);
    f.reopen();
    assert!(f.store.summary(&f.board).unwrap().is_some());
    assert_eq!(f.store.wait_edge_count(), 2);
}

#[test]
fn review_wait_leave_on_another_board_preserves_crossed_wait_guard() {
    let f = fixture();
    let (a, a_member) = f.child("thr_a");
    let (b, b_member) = f.child("thr_b");
    let other = f
        .store
        .create_board(
            &ThreadId::new("thr_other"),
            goat2_contracts::BoardTrustPartition::Personal,
            goat2_board::BoardEffectiveWakePolicy::Always,
        )
        .unwrap();
    f.store
        .add_child(
            &other.board_id,
            &a_member.thread_key,
            goat2_contracts::BoardTrustPartition::Personal,
        )
        .unwrap();
    let mut ask = f.input(BoardEventKind::Ask, "branch?", "question");
    ask.to = vec![b_member.member_id];
    let asked = f.post_input(&a, ask).unwrap().result.event;
    let mut wait = wait_input(&f, asked.seq);
    wait.until_answer_to = Some(asked.event_id);
    assert!(matches!(
        f.store.wait(&a, &wait).unwrap(),
        BoardWaitResult::Parked { .. }
    ));
    f.store
        .leave(
            &a,
            &BoardLeaveInput {
                board_id: other.board_id,
            },
        )
        .unwrap();
    assert_eq!(f.store.wait_edge_count(), 1);
    let mut back = f.input(BoardEventKind::Ask, "which test?", "back");
    back.to = vec![a_member.member_id];
    let asked = f.post_input(&b, back).unwrap().result.event;
    let mut wait = wait_input(&f, asked.seq);
    wait.until_answer_to = Some(asked.event_id);
    assert!(matches!(
        f.store.wait(&b, &wait),
        Err(BoardError::CrossedDeadlock { .. })
    ));
}
