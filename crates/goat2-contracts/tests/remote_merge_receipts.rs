use goat2_contracts::{ClientFrame, HostFrame, codegen};
use serde_json::{Value, json};

#[test]
fn remote_merge_and_receipt_frames_are_closed_and_compatible() {
    let schema = jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).unwrap();
    for fields in [
        json!({"type":"merge_back", "targetThreadId":"origin"}),
        json!({"type":"memory_turn_receipt", "turnId":"turn"}),
    ] {
        let mut frame = json!({"reqId":"r", "clientRequestId":"c", "threadId":"t"});
        frame
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        assert!(serde_json::from_value::<ClientFrame>(frame.clone()).is_ok());
        frame["machine"] = json!({"nodeId":"node-1", "name":"Desk"});
        assert!(schema.is_valid(&frame), "{frame}");
        let decoded: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
        for invalid in [
            json!(null),
            json!({"nodeId":"node-1","name":"Desk","extra":true}),
            json!({"nodeId":"","name":"Desk"}),
        ] {
            frame["machine"] = invalid;
            assert!(
                serde_json::from_value::<ClientFrame>(frame.clone()).is_err(),
                "{frame}"
            );
        }
        frame.as_object_mut().unwrap().remove("machine");
        frame["extra"] = json!(true);
        assert!(serde_json::from_value::<ClientFrame>(frame.clone()).is_err());
        assert!(!schema.is_valid(&frame));
    }
}

#[test]
fn receipt_turn_id_is_bounded_with_or_without_machine() {
    for machine in [None, Some(json!({"nodeId":"node-1", "name":"Desk"}))] {
        for turn in [json!(""), json!("x".repeat(257)), json!(null)] {
            let mut frame = json!({"type":"memory_turn_receipt", "reqId":"r", "clientRequestId":"c", "threadId":"t", "turnId":turn});
            if let Some(machine) = &machine {
                frame["machine"] = machine.clone();
            }
            assert!(
                serde_json::from_value::<ClientFrame>(frame.clone()).is_err(),
                "{frame}"
            );
        }
    }
}

#[test]
fn host_capability_is_additive() {
    let schema = jsonschema::validator_for(&codegen::schema_value::<HostFrame>()).unwrap();
    let mut frame: Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    let old: HostFrame = serde_json::from_value(frame.clone()).unwrap();
    assert!(
        serde_json::to_value(old)
            .unwrap()
            .get("remoteMergeAndReceipts")
            .is_none()
    );
    frame["remoteMergeAndReceipts"] = json!(true);
    assert!(schema.is_valid(&frame));
    let new: HostFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(new).unwrap()["remoteMergeAndReceipts"],
        true
    );
    frame["remoteMergeAndReceipts"] = json!(null);
    assert!(!schema.is_valid(&frame));
    assert!(serde_json::from_value::<HostFrame>(frame).is_err());
}
