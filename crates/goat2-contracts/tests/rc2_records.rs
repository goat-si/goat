use goat2_contracts::{CardFile, DecisionItem};
use serde_json::{Value, json};

#[test]
fn forwarded_thread_frames_preserve_machine() {
    for raw in [
        include_str!("fixtures/host_frame/card_removed.json"),
        include_str!("fixtures/host_frame/thread_reset.json"),
        include_str!("fixtures/host_frame/thread_event.json"),
        include_str!("fixtures/host_frame/thread_event_batch.json"),
        include_str!("fixtures/host_frame/thread_usage.json"),
        include_str!("fixtures/host_frame/thread_caught_up.json"),
        include_str!("fixtures/host_frame/agent_cursor.json"),
        include_str!("fixtures/host_frame/text_append.json"),
        include_str!("fixtures/host_frame/page.json"),
        include_str!("fixtures/host_frame/vcs_diff.json"),
        include_str!("fixtures/host_frame/vcs_patch.json"),
    ] {
        let mut value: Value = serde_json::from_str(raw).unwrap();
        let machine = json!({"nodeId":"remote","name":"Remote"});
        value["machine"] = machine.clone();
        let frame: goat2_contracts::HostFrame = serde_json::from_value(value).unwrap();
        assert_eq!(serde_json::to_value(frame).unwrap()["machine"], machine);
    }
}

#[test]
fn forwarded_card_and_inbox_machine_survive_wire_roundtrip() {
    let mut card: Value =
        serde_json::from_str(include_str!("fixtures/card_file/example.json")).unwrap();
    let machine = json!({"nodeId":"remote", "name":"Remote"});
    card["card"]["machine"] = machine.clone();
    let parsed: CardFile = serde_json::from_value(card.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(parsed).unwrap()["card"]["machine"],
        machine
    );
    card["card"]["machine"] = Value::Null;
    let schema = goat2_contracts::codegen::schema_value::<CardFile>();
    assert!(!jsonschema::validator_for(&schema).unwrap().is_valid(&card));
    assert!(serde_json::from_value::<CardFile>(card).is_err());
    let mut item: Value =
        serde_json::from_str(include_str!("fixtures/decision_item/pending_request.json")).unwrap();
    item["machine"] = machine.clone();
    let parsed: DecisionItem = serde_json::from_value(item.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap()["machine"], machine);
    item["machine"] = Value::Null;
    let schema = goat2_contracts::codegen::schema_value::<DecisionItem>();
    assert!(!jsonschema::validator_for(&schema).unwrap().is_valid(&item));
    assert!(serde_json::from_value::<DecisionItem>(item).is_err());
}
