use goat2_contracts::ClientFrame;
use serde_json::json;

#[test]
fn browse_and_open_accept_only_closed_machine_refs() {
    for mut frame in [
        json!({"type":"browse_directory","reqId":"r","clientRequestId":"c","partialPath":"/"}),
        json!({"type":"open_project_folder","reqId":"r","clientRequestId":"c","workspaceRoot":"/repo"}),
    ] {
        frame["machine"] = json!({"nodeId":"remote","name":"Remote"});
        let decoded: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
        for bad in [
            json!(null),
            json!({"nodeId":"remote","name":"Remote","extra":true}),
        ] {
            let mut invalid = frame.clone();
            invalid["machine"] = bad;
            assert!(serde_json::from_value::<ClientFrame>(invalid).is_err());
        }
        frame["extra"] = json!(true);
        assert!(serde_json::from_value::<ClientFrame>(frame).is_err());
    }
}

#[test]
fn project_opened_preserves_remote_owner_and_omits_local_owner() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/host_frame/command_result_project_opened.json"
    ))
    .unwrap();
    let local = fixture["value"]["projectOpened"].clone();
    let decoded: goat2_contracts::ProjectOpened = serde_json::from_value(local.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), local);
    let mut remote = local;
    remote["machine"] = json!({"nodeId":"remote","name":"Remote"});
    let decoded: goat2_contracts::ProjectOpened = serde_json::from_value(remote.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), remote);
}
