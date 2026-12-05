use goat2_contracts::ClientFrame;
use serde_json::json;

#[test]
fn remote_clone_frames_are_closed_and_keep_the_target() {
    let machine = json!({"nodeId":"remote", "name":"Remote"});
    for frame in [
        json!({"type":"clone_project", "reqId":"r", "clientRequestId":"c", "remoteUrl":"owner/repo", "destinationPath":"/repo", "machine":machine}),
        json!({"type":"cancel_project_clone", "reqId":"r", "clientRequestId":"c", "cloneId":"clone", "machine":machine}),
        json!({"type":"get_project_clone", "reqId":"r", "clientRequestId":"c", "cloneId":"clone", "machine":machine}),
        json!({"type":"subscribe_project_clones", "subId":"s", "cloneId":"clone", "machine":machine}),
    ] {
        let decoded: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
        let mut invalid = frame.clone();
        invalid["machine"] = serde_json::Value::Null;
        assert!(serde_json::from_value::<ClientFrame>(invalid).is_err());
        let mut invalid = frame;
        invalid["unexpected"] = true.into();
        assert!(serde_json::from_value::<ClientFrame>(invalid).is_err());
    }
    for clone_id in [json!(null), json!(""), json!("x".repeat(257))] {
        let invalid = json!({"type":"subscribe_project_clones", "subId":"s", "cloneId":clone_id});
        assert!(serde_json::from_value::<ClientFrame>(invalid).is_err());
    }
}
