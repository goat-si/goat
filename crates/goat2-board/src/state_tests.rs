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
