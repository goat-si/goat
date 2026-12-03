use goat2_contracts::{ClientFrame, CommandValue, ThreadDeleteReceipt};
use serde_json::json;

#[test]
fn delete_frame_is_closed_and_does_not_echo_bad_input() {
    let input = json!({"type":"delete_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"});
    let parsed: ClientFrame = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), input);
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&input));
    let mut bad = input;
    bad["extra"] = json!("SECRET_SENTINEL");
    let err = serde_json::from_value::<ClientFrame>(bad.clone())
        .unwrap_err()
        .to_string();
    assert_eq!(err, "invalid client frame");
    assert!(!validator.is_valid(&bad));
}

#[test]
fn soft_delete_recovery_frames_are_closed_and_round_trip() {
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();

    for input in [
        json!({"type":"list_delete_receipts", "reqId":"r1", "clientRequestId":"c1"}),
        json!({"type":"restore_deleted_thread", "reqId":"r2", "clientRequestId":"c2", "receiptId":"del_abc"}),
        json!({"type":"purge_delete_receipt", "reqId":"r3", "clientRequestId":"c3", "receiptId":"del_abc"}),
    ] {
        let parsed: ClientFrame = serde_json::from_value(input.clone()).unwrap();
        assert!(parsed.client_request_id().is_some());
        assert_eq!(serde_json::to_value(parsed).unwrap(), input);
        assert!(
            validator.is_valid(&input),
            "valid frame failed schema: {input}"
        );

        let mut bad = input.clone();
        bad["extra"] = json!("SECRET_SENTINEL");
        let err = serde_json::from_value::<ClientFrame>(bad.clone())
            .unwrap_err()
            .to_string();
        assert_eq!(err, "invalid client frame");
        assert!(!validator.is_valid(&bad));
    }

    // Empty receiptId is rejected.
    let empty_id = json!({"type":"restore_deleted_thread", "reqId":"r4", "clientRequestId":"c4", "receiptId":""});
    assert!(serde_json::from_value::<ClientFrame>(empty_id).is_err());

    // ThreadDeleteReceipt & CommandValue additive fields round-trip cleanly.
    let receipt = ThreadDeleteReceipt {
        receipt_id: "del_123".into(),
        thread_id: goat2_contracts::ThreadId::new("thr_1"),
        title: Some("Deleted thread".into()),
        project_id: None,
        branch: Some("main".into()),
        deleted_at: "2026-12-03T06:00:00Z".into(),
        expires_at: "2026-12-10T06:00:00Z".into(),
        restored_at: None,
    };
    let val = CommandValue {
        delete_receipt: Some(Box::new(receipt.clone())),
        delete_receipts: Some(Box::new(vec![receipt])),
        purged_delete_receipt_id: Some(Box::new("del_123".into())),
        ..CommandValue::default()
    };
    let encoded = serde_json::to_value(&val).unwrap();
    assert_eq!(encoded["deleteReceipt"]["receiptId"], "del_123");
    assert_eq!(encoded["deleteReceipts"][0]["threadId"], "thr_1");
    assert_eq!(encoded["purgedDeleteReceiptId"], "del_123");
    let decoded: CommandValue = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded, val);
}
