//! A `thread_created` item names the machine its thread runs on when that is another machine
//! (lane goat2_p0_remote_dispatch_visible): `targetMachine` is the R-E device id and name, the same
//! [MachineRef] as `ThreadCard.machine` and `set_machine_interest`; `targetPeerNodeId` is its Pen node.
//! Both are optional and additive: older lines without them stay readable and unchanged.
use goat2_contracts::{LogEvent, LogLine, MachineRef, TurnItemBody};
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/log_line/item_thread_created.json")).unwrap()
}

fn body(line: &LogLine) -> &TurnItemBody {
    match &line.event {
        LogEvent::ItemCompleted(done) => &done.item.body,
        other => panic!("expected item.completed, got {other:?}"),
    }
}

#[test]
fn old_thread_created_lines_read_without_a_machine_and_round_trip_unchanged() {
    let base = fixture();
    let line: LogLine = serde_json::from_value(base.clone()).unwrap();
    match body(&line) {
        TurnItemBody::ThreadCreated {
            target_machine,
            target_peer_node_id,
            ..
        } => {
            assert_eq!(target_machine, &None);
            assert_eq!(target_peer_node_id, &None);
        }
        other => panic!("expected thread_created, got {other:?}"),
    }
    assert_eq!(serde_json::to_value(&line).unwrap(), base);
}

#[test]
fn remote_thread_created_keeps_its_machine_through_a_round_trip() {
    let mut base = fixture();
    base["item"]["targetMachine"] = json!({"nodeId": "dev-cc-02", "name": "cc-02"});
    base["item"]["targetPeerNodeId"] = json!("abcdefghijklmnopqrstuvwxyz");
    let line: LogLine = serde_json::from_value(base.clone()).unwrap();
    match body(&line) {
        TurnItemBody::ThreadCreated {
            target_machine,
            target_peer_node_id,
            ..
        } => {
            assert_eq!(
                target_machine,
                &Some(MachineRef {
                    node_id: "dev-cc-02".into(),
                    name: "cc-02".into(),
                })
            );
            assert_eq!(
                target_peer_node_id.as_deref(),
                Some("abcdefghijklmnopqrstuvwxyz")
            );
        }
        other => panic!("expected thread_created, got {other:?}"),
    }
    assert_eq!(serde_json::to_value(&line).unwrap(), base);
    let schema = serde_json::to_value(schemars::schema_for!(LogLine)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&base));
}
