use goat2_contracts::{ClientFrame, HostFrame, codegen};
use serde_json::{Value, json};

#[test]
fn workspace_commands_accept_only_closed_nonnull_machine() {
    let validator = jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).unwrap();
    for extra in [
        json!({"type":"get_thread_workspace_status"}),
        json!({"type":"restore_thread_workspace","mode":"restore"}),
        json!({"type":"handoff_worktree","branch":"topic"}),
    ] {
        let mut frame = json!({"reqId":"r", "clientRequestId":"c", "threadId":"t"});
        frame
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert!(validator.is_valid(&frame), "{frame}");
        assert!(
            serde_json::from_value::<ClientFrame>(frame.clone()).is_ok(),
            "{frame}"
        );
        frame["machine"] = json!({"nodeId":"node-1","name":"Desk"});
        assert!(validator.is_valid(&frame), "{frame}");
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
        frame["machine"] = json!(null);
        assert!(!validator.is_valid(&frame));
        frame.as_object_mut().unwrap().remove("machine");
        frame["extra"] = json!(true);
        assert!(!validator.is_valid(&frame));
        assert!(serde_json::from_value::<ClientFrame>(frame).is_err());
    }
}

#[test]
fn host_workspace_capability_is_additive() {
    let validator = jsonschema::validator_for(&codegen::schema_value::<HostFrame>()).unwrap();
    let mut frame: Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    let old: HostFrame = serde_json::from_value(frame.clone()).unwrap();
    assert!(
        serde_json::to_value(old)
            .unwrap()
            .get("remoteThreadWorkspace")
            .is_none()
    );
    assert!(validator.is_valid(&frame));
    frame["remoteThreadWorkspace"] = json!(false);
    let disabled: HostFrame = serde_json::from_value(frame.clone()).unwrap();
    assert!(
        serde_json::to_value(disabled)
            .unwrap()
            .get("remoteThreadWorkspace")
            .is_none()
    );
    frame["remoteThreadWorkspace"] = json!(null);
    assert!(!validator.is_valid(&frame));
    assert!(serde_json::from_value::<HostFrame>(frame.clone()).is_err());
    frame["remoteThreadWorkspace"] = json!(true);
    assert!(validator.is_valid(&frame));
    let new: HostFrame = serde_json::from_value(frame).unwrap();
    assert_eq!(
        serde_json::to_value(new).unwrap()["remoteThreadWorkspace"],
        true
    );
}
