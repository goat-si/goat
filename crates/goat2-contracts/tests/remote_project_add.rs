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
