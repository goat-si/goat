use goat2_contracts::{ClientFrame, ComposerContextRecord, HostFrame, MachineRef};
use serde_json::json;

#[test]
fn host_status_omits_remote_thread_context_when_false_and_emits_true_when_enabled() {
    let validator =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>()).unwrap();
    let mut base_status: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    let status_off: HostFrame = serde_json::from_value(base_status.clone()).unwrap();
    let off_wire = serde_json::to_value(&status_off).unwrap();
    assert!(off_wire.get("remoteThreadContext").is_none());
    assert!(validator.is_valid(&off_wire));

    base_status["remoteThreadContext"] = json!(true);
    assert!(validator.is_valid(&base_status));
    let status_on: HostFrame = serde_json::from_value(base_status).unwrap();
    let HostFrame::HostStatus {
        remote_thread_context,
        ..
    } = &status_on
    else {
        panic!("expected HostStatus");
    };
    assert!(*remote_thread_context);
    let on_wire = serde_json::to_value(&status_on).unwrap();
    assert_eq!(on_wire["remoteThreadContext"], json!(true));
}

#[test]
fn send_input_thread_context_record_machine_is_additive_and_absent_only() {
    let validator =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<ClientFrame>())
            .unwrap();
    let frame_with_machine = json!({
        "type": "send_input",
        "reqId": "req-1",
        "clientRequestId": "cr-1",
        "threadId": "t-local",
        "text": "check remote thread",
        "mode": "followup",
        "contextRecords": [
            {
                "kind": "thread",
                "mentionId": "thread_1",
                "threadId": "t-shared",
                "title": "Remote deploy",
                "machine": {
                    "nodeId": "mac-studio-1",
                    "name": "Mac Studio"
                }
            },
            {
                "kind": "thread",
                "mentionId": "thread_2",
                "threadId": "t-shared",
                "title": "Local deploy"
            }
        ]
    });
    assert!(validator.is_valid(&frame_with_machine));
    let decoded: ClientFrame = serde_json::from_value(frame_with_machine).unwrap();
    let ClientFrame::SendInput {
        context_records: Some(records),
        ..
    } = decoded
    else {
        panic!("expected SendInput with context_records");
    };
    assert_eq!(
        records,
        vec![
            ComposerContextRecord::Thread {
                mention_id: "thread_1".into(),
                thread_id: "t-shared".into(),
                title: Some("Remote deploy".into()),
                machine: Some(MachineRef {
                    node_id: "mac-studio-1".into(),
                    name: "Mac Studio".into(),
                }),
            },
            ComposerContextRecord::Thread {
                mention_id: "thread_2".into(),
                thread_id: "t-shared".into(),
                title: Some("Local deploy".into()),
                machine: None,
            },
        ]
    );

    // Explicit `machine: null` is refused by both serde and JSON Schema.
    let frame_with_null_machine = json!({
        "type": "send_input",
        "reqId": "req-2",
        "clientRequestId": "cr-2",
        "threadId": "t-local",
        "text": "bad",
        "mode": "followup",
        "contextRecords": [
            {
                "kind": "thread",
                "mentionId": "thread_1",
                "threadId": "t-shared",
                "machine": null
            }
        ]
    });
    assert!(!validator.is_valid(&frame_with_null_machine));
    assert!(serde_json::from_value::<ClientFrame>(frame_with_null_machine).is_err());
}
