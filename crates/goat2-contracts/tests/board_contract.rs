//! Board wire contract: owner-anchored ids, forward-compatible kinds, safe integers, and the
//! parent link's wake policy left as it was.

use goat2_contracts::{
    BoardErrorBody, BoardErrorCode, BoardEvent, BoardEventKind, BoardId, BoardPostInput,
    BoardWaitResult, ParentRef, ParentWakePolicy, ThreadId,
};
use serde_json::json;

#[test]
fn f01_board_id_is_anchored_to_the_owner_thread() {
    let owner = ThreadId::new("thr_owner_1");
    let board = BoardId::for_owner(&owner);
    assert_eq!(board.as_str(), "brd_thr_owner_1");
    assert_eq!(board.owner_thread_id(), Some(owner));
    assert_eq!(BoardId::new("brd_").owner_thread_id(), None);
    assert_eq!(BoardId::new("thr_owner_1").owner_thread_id(), None);
}

#[test]
fn event_kind_from_a_newer_build_round_trips_and_is_not_postable() {
    let kind: BoardEventKind = serde_json::from_value(json!("vote")).unwrap();
    assert_eq!(kind, BoardEventKind::Unknown("vote".into()));
    assert_eq!(serde_json::to_value(&kind).unwrap(), json!("vote"));
    assert!(!kind.is_member_postable());
    assert!(!BoardEventKind::System.is_member_postable());
    assert!(BoardEventKind::DecisionRef.is_member_postable());
}

#[test]
fn sequence_numbers_stay_within_safe_wire_integers() {
    let mut event: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/board_event/basic.json")).unwrap();
    event["seq"] = json!(9_007_199_254_740_991_u64);
    assert!(serde_json::from_value::<BoardEvent>(event.clone()).is_ok());
    event["seq"] = json!(9_007_199_254_740_992_u64);
    assert!(serde_json::from_value::<BoardEvent>(event).is_err());
}

#[test]
fn post_input_has_no_author_provenance_or_hop_fields() {
    let base =
        json!({"boardId": "brd_thr_owner_1", "kind": "ask", "text": "hi", "clientRequestId": "r1"});
    assert!(serde_json::from_value::<BoardPostInput>(base.clone()).is_ok());
    for (field, value) in [
        ("author", json!({"kind": "person"})),
        ("provenance", json!({"kind": "trusted"})),
        ("hop", json!(0)),
        ("seq", json!(1)),
    ] {
        let mut forged = base.clone();
        forged[field] = value;
        assert!(
            serde_json::from_value::<BoardPostInput>(forged).is_err(),
            "{field} must be refused"
        );
    }
}

#[test]
fn wait_result_is_tagged_by_status() {
    let value = json!({"status": "timed_out", "highWater": 7});
    let result: BoardWaitResult = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(result, BoardWaitResult::TimedOut { high_water: 7 });
    assert_eq!(serde_json::to_value(&result).unwrap(), value);
}

#[test]
fn error_body_carries_only_ids_and_counters() {
    let body = BoardErrorBody::new(BoardErrorCode::CrossedDeadlock, "crossed");
    let value = serde_json::to_value(&body).unwrap();
    assert_eq!(
        value,
        json!({"code": "crossed_deadlock", "message": "crossed"})
    );
}

#[test]
fn parent_wake_policy_wire_is_unchanged() {
    for (policy, wire) in [
        (ParentWakePolicy::Always, "always"),
        (ParentWakePolicy::EscalationOnly, "escalation_only"),
    ] {
        assert_eq!(serde_json::to_value(&policy).unwrap(), json!(wire));
    }
    let link: ParentRef =
        serde_json::from_value(json!({"threadId": "thr_p", "byItemId": "item_1"})).unwrap();
    assert_eq!(link.wake_policy, ParentWakePolicy::Always);
    assert_eq!(
        serde_json::to_value(&link).unwrap(),
        json!({"threadId": "thr_p", "byItemId": "item_1"})
    );
}

#[test]
fn ws_actions_refuse_unknown_fields_at_every_level() {
    use goat2_contracts::BoardWsAction;
    let ok = json!({"action": "summary", "boardId": "brd_thr_owner_1"});
    assert!(serde_json::from_value::<BoardWsAction>(ok).is_ok());
    for forged in [
        json!({"action": "summary", "boardId": "brd_thr_owner_1", "author": "person"}),
        json!({"action": "join_thread", "boardId": "brd_thr_owner_1", "threadId": "thr_b", "joinedAtSeq": 1}),
        json!({"action": "post", "input": {"boardId": "brd_thr_owner_1", "kind": "ask", "text": "hi",
               "clientRequestId": "r1"}, "hop": 0}),
    ] {
        assert!(
            serde_json::from_value::<BoardWsAction>(forged.clone()).is_err(),
            "{forged} must be refused"
        );
    }
}

#[test]
fn board_v2_opt_in_is_a_closed_boolean_and_sequences_are_safe() {
    use goat2_contracts::{BoardReadInput, ClientFrame};
    let mut frame = json!({"type":"subscribe_board","boardId":"brd_thr_a","reqId":"r","v2":true});
    let decoded: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
    frame["v2"] = json!("true");
    assert!(serde_json::from_value::<ClientFrame>(frame).is_err());
    let too_big = 9_007_199_254_740_992_u64;
    assert!(
        serde_json::from_value::<BoardReadInput>(json!({"boardId":"brd_a","seqs":[too_big]}))
            .is_err()
    );
    let mut input: BoardReadInput = serde_json::from_value(json!({"boardId":"brd_a"})).unwrap();
    assert_eq!(
        serde_json::to_value(&input).unwrap(),
        json!({"boardId":"brd_a"})
    );
    input.seqs.push(too_big);
    assert!(serde_json::to_value(input).is_err());
}

#[test]
fn channel_listing_is_read_only_and_channel_inputs_are_closed() {
    use goat2_contracts::BoardWsAction;
    let mut frame = json!({"action":"channel","input":{"boardId":"brd_a","op":"list"}});
    let list: BoardWsAction = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(list.board_id(), Some(&BoardId::new("brd_a")));
    assert!(!list.is_mutation());
    frame["input"]["op"] = json!("subscribe");
    assert!(
        serde_json::from_value::<BoardWsAction>(frame.clone())
            .unwrap()
            .is_mutation()
    );
    frame["input"]["alias"] = json!("owner");
    assert!(serde_json::from_value::<BoardWsAction>(frame).is_err());
}

#[test]
fn status_is_read_only_and_wake_is_mutation_with_closed_inputs() {
    use goat2_contracts::BoardWsAction;
    let status: BoardWsAction =
        serde_json::from_value(json!({"action": "status", "boardId": "brd_a"})).unwrap();
    assert_eq!(status.board_id(), Some(&BoardId::new("brd_a")));
    assert!(!status.is_mutation());

    let wake: BoardWsAction = serde_json::from_value(json!({
        "action": "wake",
        "input": { "boardId": "brd_a", "member": "@owner", "urgent": true }
    }))
    .unwrap();
    assert_eq!(wake.board_id(), Some(&BoardId::new("brd_a")));
    assert!(wake.is_mutation());

    let bad = json!({
        "action": "wake",
        "input": { "boardId": "brd_a", "unknownField": true }
    });
    assert!(serde_json::from_value::<BoardWsAction>(bad).is_err());
}
