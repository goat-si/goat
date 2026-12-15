use goat2_contracts::{
    BoardMemberId, BoardMembership, BoardMembershipOrigin, BoardTrustPartition, ThreadId,
};

use super::BoardState;

#[test]
fn f16_state_snapshot_preserves_membership_indexes() {
    let mut state = BoardState::default();
    let member = BoardMembership {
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
