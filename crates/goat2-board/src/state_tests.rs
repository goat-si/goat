use goat2_contracts::{
    BoardMemberId, BoardMembership, BoardMembershipOrigin, BoardTrustPartition, ThreadId,
};

use super::{BoardState, EventIndex};

#[test]
fn an_event_index_from_an_older_snapshot_never_gains_the_fast_path() {
    let old: EventIndex =
        serde_json::from_value(serde_json::json!({"seq": 3, "urgent": true, "receipts": {}}))
            .unwrap();
    assert!(old.urgent);
    assert!(
        !old.fast_path,
        "raw urgency of an old snapshot is not a typed fast path"
    );
}

#[test]
fn f16_state_snapshot_preserves_membership_indexes() {
    let mut state = BoardState::default();
    let member = BoardMembership {
        alias: None,
        host_name: None,
        channels: vec![],
        muted: false,
        status: None,
        last_post_seq: None,
        member_id: BoardMemberId::new("bmb_1"),
        thread_key: ThreadId::new("thread_1"),
        origin: BoardMembershipOrigin::ExplicitJoin,
        membership_generation: 2,
        joined_at_seq: 17,
        active: true,
        last_read_seq: 16,
        trust_partition: BoardTrustPartition::Personal,
    };
    state.apply_membership(member.clone());
    let encoded = serde_json::to_vec(&state).unwrap();
    let restored: BoardState = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(restored.members.get(&member.member_id), Some(&member));
    assert_eq!(
        restored.thread_members.get(&member.thread_key),
        Some(&member.member_id)
    );
    assert!(restored.active_members.contains(&member.member_id));
    assert!(restored.recent_events.is_empty());
}

#[test]
fn backfill_last_post_seq_from_recent_populates_max_seq_per_author() {
    use goat2_contracts::{
        BoardEpoch, BoardEvent, BoardEventId, BoardEventKind, BoardId, BoardPrincipal,
        BoardProvenance,
    };

    let board_id = BoardId::for_owner(&ThreadId::new("thr_owner"));
    let m1 = BoardMemberId::new("bmb_1");
    let m2 = BoardMemberId::new("bmb_2");
    let make = |seq: u64, author: BoardPrincipal| BoardEvent {
        board_id: board_id.clone(),
        epoch: BoardEpoch::new("ep_1"),
        seq,
        event_id: BoardEventId::new(format!("bev_{seq}")),
        author,
        kind: BoardEventKind::Progress,
        text: "hi".into(),
        to: Vec::new(),
        broadcast: false,
        reply_to: None,
        root_event_id: BoardEventId::new(format!("bev_{seq}")),
        hop: 0,
        membership_generation: 1,
        urgent: false,
        attachment_ids: Vec::new(),
        provenance: BoardProvenance::Trusted,
        created_at: "2026-12-20T00:00:00Z".into(),
        client_request_id: None,
        system: None,
        channel: None,
        outcome_id: None,
    };

    let mut state = BoardState::default();
    state.recent_events.push_back(make(
        3,
        BoardPrincipal::Member {
            member_id: m1.clone(),
        },
    ));
    state
        .recent_events
        .push_back(make(5, BoardPrincipal::Person));
    state.recent_events.push_back(make(
        6,
        BoardPrincipal::Member {
            member_id: m2.clone(),
        },
    ));
    state.recent_events.push_back(make(
        7,
        BoardPrincipal::Member {
            member_id: m1.clone(),
        },
    ));

    assert!(state.backfill_last_post_seq_from_recent());
    assert_eq!(state.last_post_seq_by_member.get(&m1), Some(&7));
    assert_eq!(state.last_post_seq_by_member.get(&m2), Some(&6));
    assert_eq!(state.last_post_seq_by_member.len(), 2);

    // Second pass is a no-op once populated.
    assert!(!state.backfill_last_post_seq_from_recent());

    // Direct apply_event also advances last_post_seq_by_member monotonically.
    state.apply_event(make(
        8,
        BoardPrincipal::Member {
            member_id: m2.clone(),
        },
    ));
    assert_eq!(state.last_post_seq_by_member.get(&m2), Some(&8));
}
