use goat2_contracts::{ClientFrame, HostFrame, codegen};
use serde_json::json;

#[test]
fn cleanup_requests_are_closed_and_selection_is_bounded_and_unique() {
    let schema = jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).unwrap();
    for good in [
        json!({"type":"storage_cleanup_candidates","reqId":"r","clientRequestId":"c"}),
        json!({"type":"storage_cleanup_request","reqId":"r","clientRequestId":"c","itemIds":["i"]}),
        json!({"type":"storage_cleanup_execute","reqId":"r","clientRequestId":"c","approvalToken":"t"}),
    ] {
        assert!(serde_json::from_value::<ClientFrame>(good.clone()).is_ok());
        assert!(schema.is_valid(&good));
    }
    for bad in [
        json!({"type":"storage_cleanup_request","reqId":"r","clientRequestId":"c","itemIds":[]}),
        json!({"type":"storage_cleanup_request","reqId":"r","clientRequestId":"c","itemIds":["i","i"]}),
        json!({"type":"storage_cleanup_request","reqId":"r","clientRequestId":"c","itemIds":[""]}),
        json!({"type":"storage_cleanup_request","reqId":"r","clientRequestId":"c","itemIds":(0..101).map(|i| format!("i{i}")).collect::<Vec<_>>()}),
        json!({"type":"storage_cleanup_request","reqId":"r","clientRequestId":"c","itemIds":["i"],"planHash":"h"}),
        json!({"type":"storage_cleanup_request","reqId":"r","clientRequestId":"c","itemIds":["i"],"approved":true}),
        json!({"type":"storage_cleanup_candidates","reqId":"r","clientRequestId":"c","path":"/p"}),
        json!({"type":"storage_cleanup_execute","reqId":"r","clientRequestId":"c","approvalToken":"t","path":"/tmp"}),
        json!({"type":"storage_cleanup_execute","reqId":"r","clientRequestId":"c","approvalToken":""}),
        json!({"type":"storage_cleanup_execute","reqId":"r","clientRequestId":"c","approvalToken":"t","threadId":null}),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(bad.clone()).is_err(),
            "{bad}"
        );
        assert!(!schema.is_valid(&bad), "{bad}");
    }
}

#[test]
fn response_values_are_typed_bounded_and_safe() {
    let schema = jsonschema::validator_for(&codegen::schema_value::<HostFrame>()).unwrap();
    for fixture in [
        include_str!("fixtures/host_frame/storage_cleanup_candidates.json"),
        include_str!("fixtures/host_frame/storage_cleanup_approval.json"),
        include_str!("fixtures/host_frame/storage_cleanup_approved.json"),
        include_str!("fixtures/host_frame/storage_cleanup_execution.json"),
    ] {
        let value: serde_json::Value = serde_json::from_str(fixture).unwrap();
        let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(frame).unwrap(), value);
        assert!(schema.is_valid(&value));
    }
    let mut unknown: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/host_frame/storage_cleanup_approved.json"
    ))
    .unwrap();
    unknown["value"]["storageCleanupApproval"]["status"] = json!("future");
    assert!(serde_json::from_value::<HostFrame>(unknown.clone()).is_err());
    assert!(!schema.is_valid(&unknown));
    let mut value: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/host_frame/storage_cleanup_candidates.json"
    ))
    .unwrap();
    let mut empty_id = value.clone();
    empty_id["value"]["storageCleanupCandidates"]["items"][0]["itemId"] = json!("");
    assert!(serde_json::from_value::<HostFrame>(empty_id.clone()).is_err());
    assert!(!schema.is_valid(&empty_id));
    value["value"]["storageCleanupCandidates"]["items"][0]["bytes"] = json!(9007199254740992u64);
    assert!(serde_json::from_value::<HostFrame>(value.clone()).is_err());
    assert!(!schema.is_valid(&value));
    value["value"]["storageCleanupCandidates"]["items"] = json!(vec![
        json!({"itemId":"i","kind":"k","path":"/p","bytes":null,"eligible":true,"reason":"ok"});
        101
    ]);
    assert!(serde_json::from_value::<HostFrame>(value.clone()).is_err());
    assert!(!schema.is_valid(&value));
}

#[test]
fn capability_defaults_to_absent() {
    let old: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    let frame: HostFrame = serde_json::from_value(old.clone()).unwrap();
    assert!(matches!(
        frame,
        HostFrame::HostStatus {
            storage_cleanup_approval: false,
            ..
        }
    ));
    assert!(
        serde_json::to_value(frame)
            .unwrap()
            .get("storageCleanupApproval")
            .is_none()
    );
    let mut current = old;
    current["storageCleanupApproval"] = json!(true);
    let frame: HostFrame = serde_json::from_value(current.clone()).unwrap();
    assert!(matches!(
        frame,
        HostFrame::HostStatus {
            storage_cleanup_approval: true,
            ..
        }
    ));
    assert!(
        jsonschema::validator_for(&codegen::schema_value::<HostFrame>())
            .unwrap()
            .is_valid(&current)
    );
}
