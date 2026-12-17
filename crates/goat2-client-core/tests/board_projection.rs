//! The Board projector (`goat2_client_core::projection::board`): ordering, dedup, explicit refusals, forward-only
//! receipts, the frozen "new" divider, attention grouping, compact patches, and memory at scale.

use goat2_client_core::projection::board::{
    BOARD_MAX_HELD_EVENTS, BOARD_MAX_OUTCOMES, BOARD_MAX_SETTLED_MARKERS, BoardApplyOutcome,
    BoardAttentionKind, BoardAuthor, BoardDeliveryState, BoardEventKind, BoardEventRecord,
    BoardIgnoreReason, BoardMemberRecord, BoardMembershipOrigin, BoardOutcomeRecord, BoardPatch,
    BoardPlanRecord, BoardProjector, BoardReceiptRecord, BoardRejection, BoardScopeKey,
    BoardSnapshot, BoardSummaryRecord, BoardSystemNote, BoardTrustPartition, BoardUpdateInput,
};

const BOARD: &str = "brd_thr_owner";
const EPOCH: &str = "epoch-1";

fn scope() -> BoardScopeKey {
    BoardScopeKey {
        account_generation: 1,
        environment_id: "env-1".into(),
        machine_id: "mac-1".into(),
        board_id: BOARD.into(),
        epoch: EPOCH.into(),
    }
}

fn event(seq: u64, kind: BoardEventKind) -> BoardEventRecord {
    BoardEventRecord {
        channel: None,
        outcome_id: None,
        board_id: BOARD.into(),
        epoch: EPOCH.into(),
        seq,
        event_id: format!("bev_{seq}"),
        // A worker that never joined in the fixture: attention is what members post, never the person.
        author: BoardAuthor::Member {
            member_id: "bmb_worker".into(),
        },
        kind,
        text: format!("event {seq}"),
        to: Vec::new(),
        broadcast: false,
        reply_to: None,
        root_event_id: format!("bev_{seq}"),
        hop: 0,
        membership_generation: 0,
        urgent: false,
        attachment_ids: Vec::new(),
        untrusted_source: None,
        created_at: format!("2026-12-15T06:00:{:02}Z", seq % 60),
        system: None,
    }
}

fn progress(seq: u64) -> BoardEventRecord {
    event(seq, BoardEventKind::Progress)
}

fn reply(seq: u64, kind: BoardEventKind, to: u64, root: u64) -> BoardEventRecord {
    BoardEventRecord {
        reply_to: Some(format!("bev_{to}")),
        root_event_id: format!("bev_{root}"),
        ..event(seq, kind)
    }
}

fn by_member(mut event: BoardEventRecord, member_id: &str, generation: u64) -> BoardEventRecord {
    event.author = BoardAuthor::Member {
        member_id: member_id.into(),
    };
    event.membership_generation = generation;
    event
}

fn member(thread: &str, member_id: &str, generation: u64, joined_at_seq: u64) -> BoardMemberRecord {
    BoardMemberRecord {
        alias: None,
        host_name: None,
        muted: false,
        last_post_seq: None,
        channels: vec![],
        status: None,
        member_id: member_id.into(),
        thread_key: thread.into(),
        origin: BoardMembershipOrigin::ExplicitJoin,
        membership_generation: generation,
        joined_at_seq,
        active: true,
        last_read_seq: 0,
        trust_partition: BoardTrustPartition::Personal,
    }
}

fn snapshot(events: Vec<BoardEventRecord>, high_water: u64) -> BoardSnapshot {
    BoardSnapshot {
        channels: vec![],
        board_id: BOARD.into(),
        epoch: EPOCH.into(),
        high_water,
        retained_from_seq: 1,
        next_after_seq: high_water,
        more: false,
        events,
        members: None,
        plan: None,
        summary: None,
        receipts: Vec::new(),
        viewer_member_id: None,
        last_read_seq: 0,
    }
}

fn plan(revision: u64, outcomes: &[(&str, &str)]) -> BoardPlanRecord {
    BoardPlanRecord {
        board_id: BOARD.into(),
        revision,
        goal: None,
        outcomes: outcomes
            .iter()
            .map(|(id, text)| BoardOutcomeRecord {
                channel: None,
                members: vec![],
                id: (*id).into(),
                text: (*text).into(),
            })
            .collect(),
        updated_at: None,
    }
}

fn receipt(seq: u64, member_id: &str, state: BoardDeliveryState) -> BoardUpdateInput {
    BoardUpdateInput::Receipt {
        board_id: BOARD.into(),
        receipt: BoardReceiptRecord {
            event_id: format!("bev_{seq}"),
            member_id: member_id.into(),
            state,
            updated_at: "2026-12-15T06:01:00Z".into(),
        },
    }
}

fn ev(event: BoardEventRecord) -> BoardUpdateInput {
    BoardUpdateInput::Event(Box::new(event))
}

fn seqs(patch: &BoardPatch) -> Vec<u64> {
    patch.events.iter().map(|event| event.seq).collect()
}

fn attached(events: Vec<BoardEventRecord>, high_water: u64) -> (BoardProjector, u64) {
    let mut projector = BoardProjector::new();
    let patch = projector
        .reset(&scope(), snapshot(events, high_water))
        .expect("reset");
    (projector, patch.revision)
}

#[test]
fn reset_emits_a_full_patch_and_freezes_the_new_divider_at_the_read_marker() {
    let mut projector = BoardProjector::new();
    let mut snap = snapshot((1..=5).map(progress).collect(), 5);
    snap.last_read_seq = 2;
    let patch = projector.reset(&scope(), snap).expect("reset");
    assert!(patch.full);
    assert_eq!(patch.from_revision, 0);
    assert_eq!(seqs(&patch), vec![1, 2, 3, 4, 5]);
    assert_eq!(patch.summary.frozen_new_after_seq, Some(2));
    assert_eq!(patch.summary.last_read_seq, 2);
    assert_eq!(patch.summary.unread_count, 3);
    assert_eq!(patch.summary.high_water_seq, 5);

    // Nothing unread at open: no divider.
    let mut other = BoardProjector::new();
    let mut read = snapshot((1..=3).map(progress).collect(), 3);
    read.last_read_seq = 3;
    let patch = other.reset(&scope(), read).expect("reset");
    assert_eq!(patch.summary.frozen_new_after_seq, None);
    assert_eq!(patch.summary.unread_count, 0);
}

#[test]
fn out_of_order_holes_fill_in_sequence_order_and_duplicates_change_nothing() {
    let (mut projector, rev) =
        attached(vec![progress(1), progress(2), progress(4), progress(5)], 5);
    let outcome = projector.apply(&scope(), ev(progress(3))).expect("hole");
    assert_eq!(outcome, BoardApplyOutcome::Applied { revision: rev + 1 });

    for duplicate in [
        progress(4),
        // Same id at a new sequence.
        BoardEventRecord {
            seq: 6,
            ..progress(3)
        },
        // Same sequence under another id.
        BoardEventRecord {
            event_id: "bev_other".into(),
            ..progress(2)
        },
    ] {
        let outcome = projector.apply(&scope(), ev(duplicate)).expect("duplicate");
        assert_eq!(
            outcome,
            BoardApplyOutcome::Ignored {
                revision: rev + 1,
                reason: BoardIgnoreReason::DuplicateEvent
            }
        );
    }
    let full = projector.full_patch(&scope()).expect("attached");
    assert_eq!(seqs(&full), vec![1, 2, 3, 4, 5]);
    assert_eq!(full.summary.high_water_seq, 5);
    // The next live event continues from the high water.
    assert!(projector.apply(&scope(), ev(progress(6))).is_ok());
}

#[test]
fn epoch_board_gap_and_detached_scope_are_refused_without_changing_the_scope() {
    let (mut projector, rev) = attached((1..=5).map(progress).collect(), 5);
    let before = projector.full_patch(&scope()).expect("attached");

    let other_epoch = BoardEventRecord {
        epoch: "epoch-2".into(),
        ..progress(6)
    };
    assert_eq!(
        projector.apply(&scope(), ev(other_epoch)),
        Err(BoardRejection::EpochMismatch {
            expected: EPOCH.into(),
            got: "epoch-2".into()
        })
    );
    assert_eq!(
        projector.apply(&scope(), ev(progress(8))),
        Err(BoardRejection::RevisionGap {
            expected: 6,
            got: 8
        })
    );
    let other_board = BoardEventRecord {
        board_id: "brd_thr_else".into(),
        ..progress(6)
    };
    assert!(matches!(
        projector.apply(&scope(), ev(other_board)),
        Err(BoardRejection::BoardMismatch { .. })
    ));
    let summary = BoardSummaryRecord {
        channels_revision: 0,
        board_id: BOARD.into(),
        owner_thread_id: "thr_owner".into(),
        epoch: "epoch-2".into(),
        high_water: 9,
        retained_from_seq: 1,
        active_member_count: 1,
        plan_revision: 0,
        last_event_at: None,
        tombstoned: false,
        read_only: false,
    };
    assert!(matches!(
        projector.apply(&scope(), BoardUpdateInput::Summary(summary)),
        Err(BoardRejection::EpochMismatch { .. })
    ));
    assert_eq!(projector.full_patch(&scope()), Some(before));
    assert_eq!(projector.revision(&scope()), Some(rev));
    assert_eq!(projector.drain(&scope(), rev), None);

    let mut detached = scope();
    detached.epoch = "epoch-2".into();
    assert_eq!(
        projector.apply(&detached, ev(progress(1))),
        Err(BoardRejection::ScopeNotAttached)
    );
    assert_eq!(
        projector.mark_read_up_to(&detached, 1),
        Err(BoardRejection::ScopeNotAttached)
    );
    // A snapshot from another epoch cannot attach to this key.
    let mut stale = snapshot(Vec::new(), 0);
    stale.epoch = "epoch-2".into();
    assert!(matches!(
        projector.reset(&scope(), stale),
        Err(BoardRejection::EpochMismatch { .. })
    ));
    assert_eq!(projector.revision(&scope()), Some(rev));
}

#[test]
fn stale_membership_generations_are_ignored_and_their_new_events_refused() {
    let mut projector = BoardProjector::new();
    let mut snap = snapshot(vec![progress(1)], 1);
    snap.members = Some(vec![member("thr_a", "bmb_a2", 2, 1)]);
    let rev = projector.reset(&scope(), snap).expect("reset").revision;

    let stale = projector
        .apply(
            &scope(),
            BoardUpdateInput::Member(member("thr_a", "bmb_a1", 1, 1)),
        )
        .expect("stale member");
    assert_eq!(
        stale,
        BoardApplyOutcome::Ignored {
            revision: rev,
            reason: BoardIgnoreReason::StaleMembership
        }
    );
    assert_eq!(
        projector.apply(&scope(), ev(by_member(progress(2), "bmb_a2", 1))),
        Err(BoardRejection::StaleMembershipGeneration {
            member_id: "bmb_a2".into(),
            current: 2,
            got: 1
        })
    );
    assert!(
        projector
            .apply(&scope(), ev(by_member(progress(2), "bmb_a2", 2)))
            .is_ok()
    );

    // The thread rejoins under a new membership: the old id leaves the member list.
    let rejoined = projector
        .apply(
            &scope(),
            BoardUpdateInput::Member(member("thr_a", "bmb_a3", 3, 3)),
        )
        .expect("rejoin");
    let patch = projector
        .drain(&scope(), rejoined.revision() - 1)
        .expect("patch");
    assert_eq!(patch.removed_member_ids, vec!["bmb_a2".to_owned()]);
    assert_eq!(patch.members.len(), 1);
    assert_eq!(patch.members[0].member_id, "bmb_a3");
    assert_eq!(patch.summary.active_count, 1);
    assert!(matches!(
        projector.apply(&scope(), ev(by_member(progress(3), "bmb_a2", 2))),
        Err(BoardRejection::StaleMembershipGeneration { current: 3, .. })
    ));

    // A left membership never turns active again at the same generation.
    let mut left = member("thr_a", "bmb_a3", 3, 3);
    left.active = false;
    projector
        .apply(&scope(), BoardUpdateInput::Member(left))
        .expect("leave");
    let late = projector
        .apply(
            &scope(),
            BoardUpdateInput::Member(member("thr_a", "bmb_a3", 3, 3)),
        )
        .expect("late active");
    assert!(matches!(
        late,
        BoardApplyOutcome::Ignored {
            reason: BoardIgnoreReason::Unchanged,
            ..
        }
    ));
    assert_eq!(
        projector.summary(&scope()).expect("attached").active_count,
        0
    );
}

#[test]
fn events_before_the_viewers_joined_sequence_are_refused() {
    let mut projector = BoardProjector::new();
    let mut snap = snapshot(vec![progress(10), progress(12)], 12);
    snap.members = Some(vec![member("thr_viewer", "bmb_v", 1, 10)]);
    snap.viewer_member_id = Some("bmb_v".into());
    let patch = projector.reset(&scope(), snap.clone()).expect("reset");
    assert_eq!(patch.summary.joined_at_seq, Some(10));
    assert_eq!(patch.summary.membership_generation, 1);

    assert_eq!(
        projector.apply(&scope(), ev(progress(9))),
        Err(BoardRejection::BeforeJoinedSeq {
            joined_at_seq: 10,
            seq: 9
        })
    );
    // A hole at or after the joined sequence still fills.
    assert!(projector.apply(&scope(), ev(progress(11))).is_ok());

    let mut early = snap;
    early.events.insert(0, progress(9));
    let mut fresh = BoardProjector::new();
    assert_eq!(
        fresh.reset(&scope(), early),
        Err(BoardRejection::BeforeJoinedSeq {
            joined_at_seq: 10,
            seq: 9
        })
    );
    assert!(!fresh.is_attached(&scope()));
}

#[test]
fn receipts_only_move_forward() {
    let (mut projector, _) = attached(vec![progress(1)], 1);
    use BoardDeliveryState::*;
    let applied = |outcome: BoardApplyOutcome| matches!(outcome, BoardApplyOutcome::Applied { .. });
    let reason = |outcome: BoardApplyOutcome| match outcome {
        BoardApplyOutcome::Ignored { reason, .. } => Some(reason),
        BoardApplyOutcome::Applied { .. } => None,
    };

    assert!(applied(
        projector
            .apply(&scope(), receipt(1, "bmb_w", Posted))
            .unwrap()
    ));
    assert!(applied(
        projector
            .apply(&scope(), receipt(1, "bmb_w", Accepted))
            .unwrap()
    ));
    assert_eq!(
        reason(
            projector
                .apply(&scope(), receipt(1, "bmb_w", Posted))
                .unwrap()
        ),
        Some(BoardIgnoreReason::RegressiveReceipt)
    );
    assert_eq!(
        reason(
            projector
                .apply(&scope(), receipt(1, "bmb_w", Accepted))
                .unwrap()
        ),
        Some(BoardIgnoreReason::Unchanged)
    );
    assert!(applied(
        projector
            .apply(&scope(), receipt(1, "bmb_w", Resolved))
            .unwrap()
    ));
    assert_eq!(
        reason(
            projector
                .apply(&scope(), receipt(1, "bmb_w", Read))
                .unwrap()
        ),
        Some(BoardIgnoreReason::RegressiveReceipt)
    );
    // Another recipient keeps its own delivery.
    assert!(applied(
        projector
            .apply(&scope(), receipt(1, "bmb_x", Queued))
            .unwrap()
    ));
    assert_eq!(
        reason(
            projector
                .apply(&scope(), receipt(99, "bmb_w", Read))
                .unwrap()
        ),
        Some(BoardIgnoreReason::UnknownEventReceipt)
    );

    let full = projector.full_patch(&scope()).expect("attached");
    let states: Vec<(String, BoardDeliveryState)> = full
        .receipts
        .iter()
        .map(|r| (r.member_id.clone(), r.state))
        .collect();
    assert_eq!(
        states,
        vec![("bmb_w".into(), Resolved), ("bmb_x".into(), Queued)]
    );
}

#[test]
fn reading_moves_the_marker_forward_but_never_the_frozen_divider() {
    let mut projector = BoardProjector::new();
    let mut snap = snapshot((1..=10).map(progress).collect(), 10);
    snap.last_read_seq = 4;
    let rev = projector
        .reset(&scope(), snap.clone())
        .expect("reset")
        .revision;

    assert_eq!(projector.mark_read_up_to(&scope(), 7), Ok(true));
    assert_eq!(projector.mark_read_up_to(&scope(), 5), Ok(false));
    let patch = projector.drain(&scope(), rev).expect("patch");
    assert!(patch.has_no_rows());
    assert_eq!(patch.summary.last_read_seq, 7);
    assert_eq!(patch.summary.frozen_new_after_seq, Some(4));
    assert_eq!(patch.summary.unread_count, 3);

    // Never past the high water.
    assert_eq!(projector.mark_read_up_to(&scope(), 500), Ok(true));
    let summary = projector.summary(&scope()).expect("attached");
    assert_eq!(summary.last_read_seq, 10);
    assert_eq!(summary.frozen_new_after_seq, Some(4));

    // New events while reading leave the divider where it was.
    projector.apply(&scope(), ev(progress(11))).expect("live");
    assert_eq!(
        projector
            .summary(&scope())
            .expect("attached")
            .frozen_new_after_seq,
        Some(4)
    );

    // A resync of the attached scope (from a read as current as the scope) keeps the divider and the further read
    // marker.
    let current = snapshot((1..=11).map(progress).collect(), 11);
    let resync = projector.reset(&scope(), current).expect("resync");
    assert_eq!(resync.summary.frozen_new_after_seq, Some(4));
    assert_eq!(resync.summary.last_read_seq, 10);

    // Closing and reopening the board freezes afresh.
    assert!(projector.remove_scope(&scope()));
    snap.last_read_seq = 8;
    let reopened = projector.reset(&scope(), snap).expect("reopen");
    assert_eq!(reopened.summary.frozen_new_after_seq, Some(8));
}

#[test]
fn attention_groups_by_root_and_clears_only_on_resolution_or_answer() {
    let mut urgent = progress(4);
    urgent.urgent = true;
    let events = vec![
        event(1, BoardEventKind::Ask),
        reply(2, BoardEventKind::Blocked, 1, 1),
        event(3, BoardEventKind::Emergency),
        urgent,
        progress(5),
    ];
    let (mut projector, rev) = attached(events, 5);
    let full = projector.full_patch(&scope()).expect("attached");
    let groups: Vec<(&str, BoardAttentionKind, usize)> = full
        .attention
        .iter()
        .map(|g| (g.root_event_id.as_str(), g.highest, g.entries.len()))
        .collect();
    assert_eq!(
        groups,
        vec![
            ("bev_3", BoardAttentionKind::Emergency, 1),
            ("bev_1", BoardAttentionKind::Blocked, 2),
            ("bev_4", BoardAttentionKind::Urgent, 1),
        ]
    );
    assert_eq!(full.summary.attention_count, 4);

    // A read receipt is not resolution.
    projector
        .apply(&scope(), receipt(1, "bmb_w", BoardDeliveryState::Read))
        .expect("read");
    let after_read = projector.drain(&scope(), rev).expect("patch");
    assert!(after_read.attention.is_empty());
    assert!(after_read.removed_attention_root_ids.is_empty());
    assert_eq!(after_read.summary.attention_count, 4);

    // An answer resolves the ask; the conversation keeps its blocked entry.
    projector
        .apply(&scope(), ev(reply(6, BoardEventKind::Answer, 1, 1)))
        .expect("answer");
    let after_answer = projector
        .drain(&scope(), after_read.revision)
        .expect("patch");
    assert_eq!(after_answer.attention.len(), 1);
    let group = &after_answer.attention[0];
    assert_eq!(group.root_event_id, "bev_1");
    assert_eq!(group.entries.len(), 1);
    assert_eq!(group.entries[0].event_id, "bev_2");
    assert_eq!(group.highest, BoardAttentionKind::Blocked);

    // A resolved receipt empties the group.
    projector
        .apply(
            &scope(),
            receipt(2, "bmb_owner", BoardDeliveryState::Resolved),
        )
        .expect("resolve");
    let after_resolve = projector
        .drain(&scope(), after_answer.revision)
        .expect("patch");
    assert!(after_resolve.attention.is_empty());
    assert_eq!(
        after_resolve.removed_attention_root_ids,
        vec!["bev_1".to_owned()]
    );
    assert_eq!(after_resolve.summary.attention_count, 2);
}

#[test]
fn drains_carry_only_what_changed_and_progress_never_churns_outcomes() {
    let mut projector = BoardProjector::new();
    let mut snap = snapshot(vec![progress(1)], 1);
    snap.plan = Some(plan(
        1,
        &[("o1", "Store survives"), ("o2", "Mobile shows it")],
    ));
    let rev = projector.reset(&scope(), snap).expect("reset").revision;
    assert_eq!(projector.drain(&scope(), rev), None);

    projector
        .apply(&scope(), ev(progress(2)))
        .expect("progress");
    let patch = projector.drain(&scope(), rev).expect("patch");
    assert!(!patch.full);
    assert_eq!(patch.from_revision, rev);
    assert_eq!(seqs(&patch), vec![2]);
    assert!(patch.outcomes.is_empty());
    assert!(patch.members.is_empty() && patch.receipts.is_empty());

    // Only the outcome whose text changed, and the one removed.
    let next = BoardUpdateInput::Plan(plan(2, &[("o1", "Store survives"), ("o3", "Docs")]));
    projector.apply(&scope(), next).expect("plan");
    let patch = projector.drain(&scope(), patch.revision).expect("patch");
    let outcomes: Vec<(&str, u32)> = patch
        .outcomes
        .iter()
        .map(|o| (o.id.as_str(), o.index))
        .collect();
    assert_eq!(outcomes, vec![("o3", 1)]);
    assert_eq!(patch.removed_outcome_ids, vec!["o2".to_owned()]);
    assert_eq!(patch.summary.plan_revision, Some(2));

    let stale = projector
        .apply(&scope(), BoardUpdateInput::Plan(plan(2, &[])))
        .expect("stale plan");
    assert!(matches!(
        stale,
        BoardApplyOutcome::Ignored {
            reason: BoardIgnoreReason::StalePlan,
            ..
        }
    ));

    // From 0 or from a revision older than the acknowledged removals: a full patch.
    assert!(projector.drain(&scope(), 0).expect("full").full);
    assert!(projector.drain(&scope(), rev).expect("full").full);
}

#[test]
fn plans_cap_outcomes_and_keep_the_first_of_a_duplicate_id() {
    let ids: Vec<(String, String)> = (0..BOARD_MAX_OUTCOMES + 6)
        .map(|i| (format!("o{i}"), format!("outcome {i}")))
        .collect();
    let mut outcomes: Vec<(&str, &str)> =
        ids.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    outcomes.insert(1, ("o0", "duplicate"));
    let mut snap = snapshot(Vec::new(), 0);
    snap.plan = Some(plan(1, &outcomes));
    let patch = BoardProjector::new().reset(&scope(), snap).expect("reset");
    assert_eq!(patch.outcomes.len(), BOARD_MAX_OUTCOMES);
    assert_eq!(patch.outcomes[0].text, "outcome 0");
    assert_eq!(patch.outcomes[1].id, "o1");
    assert_eq!(
        BOARD_MAX_OUTCOMES,
        goat2_contracts::board::BOARD_PLAN_MAX_OUTCOMES
    );
}

#[test]
fn system_events_update_members_and_tombstone_the_board() {
    let (mut projector, _) = attached(Vec::new(), 0);
    let mut joined = event(1, BoardEventKind::System);
    joined.author = BoardAuthor::System;
    joined.system = Some(BoardSystemNote::MemberJoined {
        member: member("thr_w", "bmb_w", 1, 1),
    });
    projector.apply(&scope(), ev(joined)).expect("joined");
    assert_eq!(
        projector.summary(&scope()).expect("attached").active_count,
        1
    );

    let mut left = event(2, BoardEventKind::System);
    left.system = Some(BoardSystemNote::MemberLeft {
        member_id: "bmb_w".into(),
        membership_generation: 1,
    });
    projector.apply(&scope(), ev(left)).expect("left");
    let mut tomb = event(3, BoardEventKind::System);
    tomb.system = Some(BoardSystemNote::Tombstoned);
    projector.apply(&scope(), ev(tomb)).expect("tombstone");
    let summary = projector.summary(&scope()).expect("attached");
    assert_eq!(summary.active_count, 0);
    assert!(summary.tombstoned);
    assert_eq!(summary.attention_count, 0);
}

#[test]
fn a_reattached_scope_starts_above_every_revision_handed_out_before() {
    let (mut projector, _) = attached((1..=3).map(progress).collect(), 3);
    for seq in 4..=8 {
        projector.apply(&scope(), ev(progress(seq))).expect("live");
    }
    let old = projector.revision(&scope()).expect("attached");
    assert!(projector.remove_scope(&scope()));
    assert_eq!(projector.drain(&scope(), old), None);
    let patch = projector
        .reset(&scope(), snapshot((1..=3).map(progress).collect(), 3))
        .expect("reattach");
    assert!(patch.revision > old);
    // The UI still at the old revision gets the whole new view.
    assert!(projector.drain(&scope(), old).expect("full").full);
}

#[test]
fn scale_thousands_of_events_32_members_rapid_drains_and_cleanup() {
    let mut projector = BoardProjector::new();
    let members: Vec<BoardMemberRecord> = (0..32)
        .map(|i| member(&format!("thr_{i}"), &format!("bmb_{i}"), 1, 1))
        .collect();
    let mut snap = snapshot(Vec::new(), 0);
    snap.members = Some(members);
    let mut held = projector.reset(&scope(), snap).expect("reset").revision;
    let mut shown: Vec<u64> = Vec::new();

    let total: u64 = 2_600;
    for seq in 1..=total {
        let mut next = by_member(progress(seq), &format!("bmb_{}", seq % 32), 1);
        if seq == 5 {
            next.kind = BoardEventKind::Emergency;
        }
        projector.apply(&scope(), ev(next)).expect("live event");
        if seq % 3 == 0 {
            let member = format!("bmb_{}", (seq + 1) % 32);
            projector
                .apply(
                    &scope(),
                    receipt(seq, &member, BoardDeliveryState::Accepted),
                )
                .expect("receipt");
        }
        let patch = projector.drain(&scope(), held).expect("patch");
        assert!(!patch.full, "rapid drains stay incremental at {seq}");
        assert_eq!(patch.from_revision, held);
        assert_eq!(seqs(&patch), vec![seq]);
        let removed: Vec<u64> = patch
            .removed_event_ids
            .iter()
            .map(|id| id.trim_start_matches("bev_").parse().expect("seq id"))
            .collect();
        shown.retain(|seq| !removed.contains(seq));
        shown.push(seq);
        held = patch.revision;
        if seq == 1_200 {
            let full = projector.full_patch(&scope()).expect("attached");
            assert_eq!(seqs(&full), (1..=1_200).collect::<Vec<_>>());
            assert_eq!(full.members.len(), 32);
            assert_eq!(full.summary.active_count, 32);
        }
    }

    let stats = projector.stats(&scope()).expect("attached");
    assert!(stats.events <= BOARD_MAX_HELD_EVENTS + BOARD_MAX_HELD_EVENTS / 8);
    assert!(stats.events < total as usize);
    let full = projector.full_patch(&scope()).expect("attached");
    // The UI's view, built only from incremental patches, equals the projector's.
    assert_eq!(seqs(&full), shown);
    // The unresolved emergency is never evicted.
    assert_eq!(full.events[0].seq, 5);
    assert_eq!(full.attention.len(), 1);
    assert!(full.receipts.iter().all(|r| {
        let seq: u64 = r
            .event_id
            .trim_start_matches("bev_")
            .parse()
            .expect("seq id");
        shown.contains(&seq)
    }));
    assert_eq!(stats.removal_log, 0, "drains acknowledged every removal");

    assert!(projector.remove_scope(&scope()));
    assert_eq!(projector.scope_count(), 0);
    assert_eq!(projector.stats(&scope()), None);
    assert_eq!(projector.drain(&scope(), held), None);
}

/// What a UI holds after applying patches in order: removals first, then upserts; receipts leave with their event.
#[derive(Debug, Default, PartialEq, Eq)]
struct UiModel {
    events: std::collections::BTreeMap<String, u64>,
    receipts: std::collections::BTreeMap<(String, String), BoardDeliveryState>,
    attention: std::collections::BTreeMap<String, Vec<String>>,
    members: std::collections::BTreeMap<String, bool>,
}

impl UiModel {
    fn apply(&mut self, patch: &BoardPatch) {
        if patch.full {
            *self = Self::default();
        }
        for id in &patch.removed_event_ids {
            self.events.remove(id);
            self.receipts.retain(|(event, _), _| event != id);
        }
        for root in &patch.removed_attention_root_ids {
            self.attention.remove(root);
        }
        for id in &patch.removed_member_ids {
            self.members.remove(id);
        }
        for event in &patch.events {
            self.events.insert(event.event_id.clone(), event.seq);
        }
        for r in &patch.receipts {
            self.receipts
                .insert((r.event_id.clone(), r.member_id.clone()), r.state);
        }
        for group in &patch.attention {
            let ids = group.entries.iter().map(|e| e.event_id.clone()).collect();
            self.attention.insert(group.root_event_id.clone(), ids);
        }
        for m in &patch.members {
            self.members.insert(m.member_id.clone(), m.active);
        }
    }

    fn of(patch: &BoardPatch) -> Self {
        let mut model = Self::default();
        model.apply(patch);
        model
    }
}

#[test]
fn a_viewer_rejoin_drops_history_before_the_new_joined_sequence() {
    let mut projector = BoardProjector::new();
    let events = vec![
        progress(1),
        event(2, BoardEventKind::Ask),
        progress(3),
        progress(4),
        progress(5),
    ];
    let mut snap = snapshot(events, 5);
    snap.members = Some(vec![member("thr_v", "bmb_v", 1, 1)]);
    snap.viewer_member_id = Some("bmb_v".into());
    let first = projector.reset(&scope(), snap).expect("reset");
    let mut ui = UiModel::of(&first);

    projector
        .apply(
            &scope(),
            BoardUpdateInput::Member(member("thr_v", "bmb_v2", 2, 4)),
        )
        .expect("rejoin");
    let patch = projector.drain(&scope(), first.revision).expect("patch");
    ui.apply(&patch);
    assert_eq!(patch.removed_event_ids, vec!["bev_1", "bev_2", "bev_3"]);
    assert_eq!(patch.removed_attention_root_ids, vec!["bev_2"]);
    assert_eq!(patch.summary.joined_at_seq, Some(4));
    assert_eq!(patch.summary.membership_generation, 2);
    let full = projector.full_patch(&scope()).expect("attached");
    assert_eq!(seqs(&full), vec![4, 5]);
    assert_eq!(ui, UiModel::of(&full));
    assert_eq!(
        projector.apply(&scope(), ev(progress(3))),
        Err(BoardRejection::BeforeJoinedSeq {
            joined_at_seq: 4,
            seq: 3
        })
    );
}

#[test]
fn a_reset_naming_a_viewer_membership_it_does_not_hold_is_refused() {
    let mut snap = snapshot(vec![progress(1)], 1);
    snap.viewer_member_id = Some("bmb_x".into());
    let refused = Err(BoardRejection::ViewerNotMember {
        member_id: "bmb_x".into(),
    });
    assert_eq!(BoardProjector::new().reset(&scope(), snap.clone()), refused);
    snap.members = Some(vec![member("thr_y", "bmb_y", 1, 1)]);
    assert_eq!(BoardProjector::new().reset(&scope(), snap), refused);
}

#[test]
fn a_resync_from_an_older_read_is_refused() {
    let (mut projector, rev) = attached((1..=10).map(progress).collect(), 10);
    assert_eq!(
        projector.reset(&scope(), snapshot((1..=8).map(progress).collect(), 8)),
        Err(BoardRejection::StaleSnapshot { held: 10, got: 8 })
    );
    assert_eq!(projector.revision(&scope()), Some(rev));
    assert_eq!(
        projector
            .summary(&scope())
            .expect("attached")
            .high_water_seq,
        10
    );
}

#[test]
fn a_paginated_first_page_applies_only_through_next_after_seq() {
    let mut projector = BoardProjector::new();
    let mut snap = snapshot((1..=3).map(progress).collect(), 10);
    snap.next_after_seq = 3;
    snap.more = true;
    let patch = projector.reset(&scope(), snap).expect("reset");
    assert_eq!(patch.summary.high_water_seq, 3);
    assert_eq!(patch.summary.known_high_water_seq, 10);
    assert_eq!(patch.summary.frozen_new_after_seq, Some(0));
    assert!(projector.apply(&scope(), ev(progress(4))).is_ok());
    assert_eq!(
        projector.apply(&scope(), ev(progress(11))),
        Err(BoardRejection::RevisionGap {
            expected: 5,
            got: 11
        })
    );
}

#[test]
fn an_evicted_and_refilled_event_still_reaches_the_ui_as_removed() {
    let (mut projector, rev) = attached(vec![progress(1)], 1);
    let mut ui = UiModel::of(&projector.full_patch(&scope()).expect("attached"));
    projector
        .apply(&scope(), receipt(1, "bmb_w", BoardDeliveryState::Accepted))
        .expect("receipt");
    let patch = projector.drain(&scope(), rev).expect("patch");
    ui.apply(&patch);
    let evicting = (BOARD_MAX_HELD_EVENTS + BOARD_MAX_HELD_EVENTS / 8 + 1) as u64;
    for seq in 2..=evicting {
        projector.apply(&scope(), ev(progress(seq))).expect("live");
    }
    // The evicted first event comes back as a hole fill before the UI drains.
    projector.apply(&scope(), ev(progress(1))).expect("refill");
    let next = projector.drain(&scope(), patch.revision).expect("patch");
    assert!(!next.full);
    assert!(next.removed_event_ids.contains(&"bev_1".to_owned()));
    ui.apply(&next);
    assert_eq!(
        ui,
        UiModel::of(&projector.full_patch(&scope()).expect("attached"))
    );
}

#[test]
fn a_resync_keeps_held_receipts_and_their_resolution() {
    let snap = snapshot(vec![event(1, BoardEventKind::Ask), progress(2)], 2);
    let mut projector = BoardProjector::new();
    projector.reset(&scope(), snap.clone()).expect("reset");
    projector
        .apply(&scope(), receipt(1, "bmb_w", BoardDeliveryState::Resolved))
        .expect("resolve");
    let resync = projector.reset(&scope(), snap.clone()).expect("resync");
    assert!(resync.attention.is_empty());
    assert_eq!(resync.receipts.len(), 1);
    assert_eq!(resync.receipts[0].state, BoardDeliveryState::Resolved);

    // Receipts the client passes with a first snapshot count the same way.
    let mut cached = snap;
    cached.receipts = vec![BoardReceiptRecord {
        event_id: "bev_1".into(),
        member_id: "bmb_w".into(),
        state: BoardDeliveryState::Resolved,
        updated_at: "2026-12-15T06:01:00Z".into(),
    }];
    let fresh = BoardProjector::new()
        .reset(&scope(), cached)
        .expect("reset");
    assert!(fresh.attention.is_empty());
    assert_eq!(fresh.receipts.len(), 1);
}

#[test]
fn an_answer_keeps_resolving_its_ask_after_the_answer_is_evicted() {
    // The window starts at the answer; its ask (seq 1) is not loaded.
    let (mut projector, _) = attached(vec![reply(2, BoardEventKind::Answer, 1, 1)], 2);
    let evicting = (BOARD_MAX_HELD_EVENTS + BOARD_MAX_HELD_EVENTS / 8 + 2) as u64;
    for seq in 3..=evicting {
        projector.apply(&scope(), ev(progress(seq))).expect("live");
    }
    let full = projector.full_patch(&scope()).expect("attached");
    assert!(
        full.events.iter().all(|e| e.seq != 2),
        "the answer was evicted"
    );
    // The older ask loads later: it is already answered.
    projector
        .apply(&scope(), ev(event(1, BoardEventKind::Ask)))
        .expect("older ask");
    let full = projector.full_patch(&scope()).expect("attached");
    assert!(full.attention.is_empty());
}

#[test]
fn a_resolution_survives_a_resync_window_that_leaves_the_event_out() {
    let mut projector = BoardProjector::new();
    projector
        .reset(
            &scope(),
            snapshot(vec![event(1, BoardEventKind::Ask), progress(2)], 2),
        )
        .expect("reset");
    projector
        .apply(&scope(), receipt(1, "bmb_w", BoardDeliveryState::Resolved))
        .expect("resolve");
    // A newer latest-window read no longer holds the ask.
    projector
        .reset(&scope(), snapshot((2..=5).map(progress).collect(), 5))
        .expect("resync");
    // The ask loads again as an older event: it stays resolved.
    projector
        .apply(&scope(), ev(event(1, BoardEventKind::Ask)))
        .expect("older ask");
    let full = projector.full_patch(&scope()).expect("attached");
    assert!(full.attention.is_empty());
}

#[test]
fn answer_markers_beyond_the_bound_drop_oldest_first() {
    let (mut projector, _) = attached(Vec::new(), 0);
    let answers = (BOARD_MAX_SETTLED_MARKERS + BOARD_MAX_SETTLED_MARKERS / 8 + 10) as u64;
    for seq in 1..=answers {
        let mut answer = event(seq, BoardEventKind::Answer);
        answer.reply_to = Some(format!("ask_{seq}"));
        answer.root_event_id = format!("ask_{seq}");
        projector.apply(&scope(), ev(answer)).expect("answer");
    }
    // Seq 1 and 2 were evicted; older asks fill those holes. This ask's answer is among the newest
    // BOARD_MAX_SETTLED_MARKERS but came before the bound was first passed.
    let mut recent = event(1, BoardEventKind::Ask);
    recent.event_id = format!("ask_{}", answers - 4_000);
    recent.root_event_id = recent.event_id.clone();
    projector.apply(&scope(), ev(recent)).expect("recent ask");
    let full = projector.full_patch(&scope()).expect("attached");
    assert!(
        full.attention.is_empty(),
        "the newest answers still resolve"
    );

    let mut oldest = event(2, BoardEventKind::Ask);
    oldest.event_id = "ask_1".into();
    oldest.root_event_id = "ask_1".into();
    projector.apply(&scope(), ev(oldest)).expect("oldest ask");
    let full = projector.full_patch(&scope()).expect("attached");
    let roots: Vec<&str> = full
        .attention
        .iter()
        .map(|g| g.root_event_id.as_str())
        .collect();
    assert_eq!(
        roots,
        vec!["ask_1"],
        "only the oldest markers past the bound are gone"
    );
}

#[test]
fn channels_track_unread_attention_and_outcome_resolution() {
    use goat2_client_core::projection::board::{BoardChannelRecord, BoardOutcomeStatus};
    let mut projector = BoardProjector::new();
    let mut ask = event(1, BoardEventKind::Ask);
    ask.channel = Some("release".into());
    let mut snap = snapshot(vec![ask], 1);
    let mut target = plan(1, &[("o", "Ship")]);
    target.outcomes[0].channel = Some("release".into());
    snap.plan = Some(target);
    snap.channels = vec![BoardChannelRecord {
        name: "release".into(),
        ..Default::default()
    }];
    let full = projector.reset(&scope(), snap).unwrap();
    assert_eq!(full.outcomes[0].status, BoardOutcomeStatus::NeedsYou);
    assert_eq!(full.channels[0].attention_count, 1);
    assert_eq!(full.channels[0].unread_count, 1);
    projector.mark_read_up_to(&scope(), 1).unwrap();
    projector
        .apply(&scope(), receipt(1, "bmb_a", BoardDeliveryState::Resolved))
        .unwrap();
    let delta = projector.drain(&scope(), full.revision).unwrap();
    assert_eq!(delta.channels[0].attention_count, 0);
    assert_eq!(delta.channels[0].unread_count, 0);
    let mut done = event(2, BoardEventKind::Done);
    done.outcome_id = Some("o".into());
    projector
        .apply(&scope(), BoardUpdateInput::Event(Box::new(done)))
        .unwrap();
    let delta = projector.drain(&scope(), delta.revision).unwrap();
    assert_eq!(delta.outcomes[0].status, BoardOutcomeStatus::Done);
    assert_eq!(delta.outcomes[0].latest_seq, Some(2));
}

#[test]
fn same_channel_outcomes_do_not_share_explicit_posts_or_replay_stale_lists() {
    use goat2_client_core::projection::board::{BoardChannelRecord, BoardOutcomeStatus};
    let mut projector = BoardProjector::new();
    let mut snap = snapshot(vec![], 0);
    let mut target = plan(1, &[("a", "Ship"), ("b", "Verify")]);
    for entry in &mut target.outcomes {
        entry.channel = Some("release".into());
    }
    snap.plan = Some(target.clone());
    let first = projector.reset(&scope(), snap).unwrap();
    let channels = |revision| BoardUpdateInput::Channels {
        board_id: BOARD.into(),
        revision,
        channels: vec![BoardChannelRecord {
            name: "release".into(),
            ..Default::default()
        }],
    };
    projector.apply(&scope(), channels(3)).unwrap();
    let mut update = progress(1);
    update.channel = Some("release".into());
    update.outcome_id = Some("a".into());
    projector.apply(&scope(), ev(update)).unwrap();
    let next = projector.drain(&scope(), first.revision).unwrap();
    assert_eq!(next.outcomes.len(), 1);
    assert_eq!(next.outcomes[0].id, "a");
    assert_eq!(next.outcomes[0].status, BoardOutcomeStatus::Working);
    assert_eq!(next.channels[0].event_count, 1);
    for revision in [2, 3] {
        assert!(matches!(
            projector.apply(&scope(), channels(revision)).unwrap(),
            BoardApplyOutcome::Ignored { .. }
        ));
    }
    target.revision = 2;
    projector
        .apply(&scope(), BoardUpdateInput::Plan(target))
        .unwrap();
    assert!(
        projector
            .drain(&scope(), next.revision)
            .unwrap()
            .has_no_rows()
    );
}

#[test]
fn the_persons_posts_never_ask_and_done_or_decision_replies_settle_like_the_web() {
    let mut own = event(1, BoardEventKind::Ask);
    own.author = BoardAuthor::Person;
    let events = vec![
        own,
        event(2, BoardEventKind::Blocked),
        event(3, BoardEventKind::Ask),
    ];
    let (mut projector, _) = attached(events, 3);
    let full = projector.full_patch(&scope()).expect("attached");
    assert_eq!(
        full.summary.attention_count, 2,
        "the person's own ask is not counted"
    );
    projector
        .apply(&scope(), ev(reply(4, BoardEventKind::Done, 2, 2)))
        .expect("done");
    projector
        .apply(&scope(), ev(reply(5, BoardEventKind::DecisionRef, 3, 3)))
        .expect("decision");
    let full = projector.full_patch(&scope()).expect("attached");
    assert!(full.attention.is_empty(), "{:?}", full.attention);
    assert_eq!(full.summary.attention_count, 0);
}
