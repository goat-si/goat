use goat2_contracts::{ClientFrame, HostFrame, codegen};
use serde_json::json;

#[test]
fn remote_remove_frames_are_closed_and_select_a_thread() {
    let validator = jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).unwrap();
    let base = json!({"type":"remove_worktree","reqId":"r","clientRequestId":"c","threadId":"t","machine":{"nodeId":"node-1","name":"Desk"},"force":false});
    assert!(validator.is_valid(&base));
    let decoded: ClientFrame = serde_json::from_value(base.clone()).unwrap();
    assert_eq!(serde_json::to_value(&decoded).unwrap(), base);
    let mut invalid_write = decoded;
    if let ClientFrame::RemoveWorktree {
        path, thread_id, ..
    } = &mut invalid_write
    {
        *path = Some(goat2_contracts::ProjectText::parse("/a").unwrap());
        *thread_id = None;
    } else {
        panic!("wrong variant");
    }
    assert!(serde_json::to_value(invalid_write).is_err());
    for invalid in [
        json!({"type":"remove_worktree","reqId":"r","clientRequestId":"c","path":"/a","machine":{"nodeId":"node-1","name":"Desk"}}),
        json!({"type":"remove_worktree","reqId":"r","clientRequestId":"c","threadId":"t","machine":null}),
        json!({"type":"remove_worktree","reqId":"r","clientRequestId":"c","threadId":"t","machine":{"nodeId":"node-1","name":"Desk","extra":true}}),
    ] {
        assert!(!validator.is_valid(&invalid), "{invalid}");
        assert!(
            serde_json::from_value::<ClientFrame>(invalid.clone()).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn host_remove_capability_is_additive() {
    let validator = jsonschema::validator_for(&codegen::schema_value::<HostFrame>()).unwrap();
    let mut frame: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    for (value, valid) in [
        (json!(true), true),
        (json!(false), true),
        (json!(null), false),
    ] {
        frame["remoteRemoveWorktree"] = value;
        assert_eq!(validator.is_valid(&frame), valid);
        assert_eq!(
            serde_json::from_value::<HostFrame>(frame.clone()).is_ok(),
            valid
        );
    }
}
