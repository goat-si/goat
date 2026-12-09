//! This tailnet's machines not in this fleet yet (lane goat2_pen_connection_path_join slice 2, Part 10 #2a):
//! `tailnet_peers_list`, its result and the `tailnetPeers` host capability. GOAT 1 had no tailnet peer list
//! (packages/tailscale/src/tailscale.ts:210-235 @ 916b5ccc1b2).

use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, MAX_TAILNET_PEERS, TailnetPeer, TailnetPeerList,
    TailscaleState,
};
use serde_json::{Value, json};

fn validator_for<T: schemars::JsonSchema>() -> jsonschema::Validator {
    let schema = serde_json::to_value(schemars::schema_for!(T)).unwrap();
    jsonschema::validator_for(&schema).unwrap()
}

#[test]
fn the_list_frame_is_closed_and_roundtrips() {
    let validator = validator_for::<ClientFrame>();
    let mut frame = json!({"type": "tailnet_peers_list", "reqId": "r1", "clientRequestId": "c1"});
    assert!(validator.is_valid(&frame));
    let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(parsed.client_request_id(), Some("c1"));
    assert_eq!(serde_json::to_value(&parsed).unwrap(), frame);
    frame["unknown_sentinel"] = json!("secret_sentinel");
    assert!(!validator.is_valid(&frame));
    let err = serde_json::from_value::<ClientFrame>(frame)
        .unwrap_err()
        .to_string();
    assert_eq!(err, "invalid client frame");
}

fn list() -> Value {
    json!({
        "tailscale": "running",
        "peers": [
            {"name": "studio", "address": "100.64.0.20", "goat": true},
            {"name": "nas", "address": "fd7a:115c:a1e0::30", "goat": false}
        ]
    })
}

#[test]
fn the_result_roundtrips_in_command_value_and_matches_its_schema() {
    let value = CommandValue {
        tailnet_peers: Some(Box::new(TailnetPeerList {
            tailscale: TailscaleState::Running,
            peers: vec![
                TailnetPeer {
                    name: "studio".into(),
                    address: "100.64.0.20".into(),
                    goat: true,
                    os: None,
                    dns_name: None,
                    fleet_node_id: None,
                },
                TailnetPeer {
                    name: "nas".into(),
                    address: "fd7a:115c:a1e0::30".into(),
                    goat: false,
                    os: None,
                    dns_name: None,
                    fleet_node_id: None,
                },
            ],
        })),
        ..CommandValue::default()
    };
    let wire = serde_json::to_value(&value).unwrap();
    assert_eq!(wire, json!({"tailnetPeers": list()}));
    assert_eq!(serde_json::from_value::<CommandValue>(wire).unwrap(), value);
    assert!(validator_for::<TailnetPeerList>().is_valid(&list()));
    let off = json!({"tailscale": "stopped", "peers": []});
    assert!(serde_json::from_value::<TailnetPeerList>(off).is_ok());
}

#[test]
fn bad_peers_are_refused_by_serde_and_the_schema() {
    let validator = validator_for::<TailnetPeerList>();
    let peer = |name: Value, address: Value| json!({"tailscale": "running", "peers": [{"name": name, "address": address, "goat": true}]});
    let too_many: Vec<Value> = (0..=MAX_TAILNET_PEERS)
        .map(
            |i| json!({"name": format!("m{i}"), "address": format!("100.64.1.{i}"), "goat": false}),
        )
        .collect();
    for bad in [
        peer(json!(""), json!("100.64.0.1")),
        peer(json!("a\u{0007}b"), json!("100.64.0.1")),
        peer(json!("x".repeat(257)), json!("100.64.0.1")),
        peer(json!("studio"), json!("studio.tailnet.ts.net")),
        peer(json!("studio"), json!("")),
        json!({"tailscale": "running", "peers": too_many}),
        json!({"tailscale": "running", "peers": [], "extra": 1}),
        json!({"tailscale": "running", "peers": [{"name": "a", "address": "100.64.0.1", "goat": true, "x": 1}]}),
    ] {
        assert!(
            serde_json::from_value::<TailnetPeerList>(bad.clone()).is_err(),
            "{bad}"
        );
        assert!(!validator.is_valid(&bad), "schema took {bad}");
    }
    // Serde takes only canonical IP literals; the schema checks only length and characters (documented on the field).
    for loose in ["100.064.0.1", ":::", "1.2.3", "FD7A::1"] {
        let frame = peer(json!("a"), json!(loose));
        assert!(
            validator.is_valid(&frame),
            "schema is looser on purpose: {loose}"
        );
        assert!(
            serde_json::from_value::<TailnetPeerList>(frame).is_err(),
            "serde took {loose}"
        );
    }
}

#[test]
fn host_status_names_the_tailnet_peers_switch() {
    let schema = serde_json::to_string(&schemars::schema_for!(HostFrame)).unwrap();
    assert!(schema.contains("\"tailnetPeers\""));
    assert!(schema.contains("\"machineInvite\""));
}

#[test]
fn machine_join_invite_validates_optional_name_without_echoing() {
    let ok_frame = json!({
        "type": "machine_join_invite",
        "reqId": "r1",
        "clientRequestId": "c1",
        "token": "goat2pen1_validToken1234",
        "name": "workout-box_01"
    });
    let parsed: ClientFrame = serde_json::from_value(ok_frame).unwrap();
    assert_eq!(parsed.client_request_id(), Some("c1"));

    for bad_name in [
        json!(""),
        json!("운동박스"),
        json!("BadName"),
        json!("-lead"),
        json!(null),
    ] {
        let bad = json!({
            "type": "machine_join_invite",
            "reqId": "r1",
            "clientRequestId": "c1",
            "token": "goat2pen1_validToken1234",
            "name": bad_name
        });
        let err = serde_json::from_value::<ClientFrame>(bad)
            .unwrap_err()
            .to_string();
        assert!(
            !err.contains("운동박스"),
            "error must not echo raw name: {err}"
        );
        assert!(
            !err.contains("BadName"),
            "error must not echo raw name: {err}"
        );
    }
}
