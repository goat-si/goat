use goat2_host_peer::rpc::PeerRpcBody;
use serde_json::{Value, json};

#[test]
fn project_add_peer_wire_is_closed_and_local() {
    for frame in [
        json!({"type":"browse_directory","reqId":"r","clientRequestId":"c","partialPath":"/"}),
        json!({"type":"open_project_folder","reqId":"r","clientRequestId":"c","workspaceRoot":"/repo"}),
        json!({"type":"clone_project","reqId":"r","clientRequestId":"c","remoteUrl":"https://example.com/r","destinationPath":"/repo"}),
        json!({"type":"cancel_project_clone","reqId":"r","clientRequestId":"c","cloneId":"clone"}),
        json!({"type":"get_project_clone","reqId":"r","clientRequestId":"c","cloneId":"clone"}),
    ] {
        let wire = json!({"op":"ui_project_add","frame":frame});
        let decoded: PeerRpcBody = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), wire);
        for (key, value) in [
            ("machine", json!({"nodeId":"n","name":"N"})),
            ("extra", json!(true)),
        ] {
            let mut invalid = wire.clone();
            invalid["frame"][key] = value;
            assert!(serde_json::from_value::<PeerRpcBody>(invalid).is_err());
        }
    }
    let unsupported: Value =
        json!({"op":"ui_project_add","frame":{"type":"subscribe_project_clones","subId":"s"}});
    assert!(serde_json::from_value::<PeerRpcBody>(unsupported).is_err());
}
