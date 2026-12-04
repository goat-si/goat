// Wire-format tests of the moved peer protocol types (from goat2-host ws/peer_tests.rs).
use serde_json::json;

#[test]
fn peer_host_status_roundtrips_drain_state_and_relay_telemetry() {
    use crate::peer::PeerHostStatus;
    use goat2_fleet::RelayTrafficCounters;
    use goat2_fleet::admission::DrainState;

    let sample = PeerHostStatus {
        machine: serde_json::from_value(json!({"nodeId": "dev-1", "name": "Dev 1"})).unwrap(),
        server_version: "0.0.0".to_owned(),
        platform: "linux".to_owned(),
        arch: "x86_64".to_owned(),
        collected_at: "2026-12-01T00:00:00Z".to_owned(),
        protocol_version: 1,
        min_protocol_version: 1,
        capabilities: vec!["host_status".to_owned()],
        pressure: None,
        disk: None,
        admission: None,
        sample: None,
        work: None,
        threads: Default::default(),
        providers: Vec::new(),
        provider_routes: Vec::new(),
        relay_telemetry: Some(Box::new(RelayTrafficCounters {
            bytes_in: 4096,
            bytes_out: 2048,
            relayed_connections: 1,
            direct_connections: 2,
            active_relay_url: Some("https://relay.example.invalid".to_owned()),
        })),
        drain_state: Some(DrainState::Draining),
        auto_update: None,
    };

    let raw = serde_json::to_value(&sample).unwrap();
    assert_eq!(raw["drainState"], "draining");
    assert_eq!(raw["relayTelemetry"]["bytesIn"], 4096);
    assert_eq!(raw["relayTelemetry"]["bytesOut"], 2048);
    assert_eq!(raw["relayTelemetry"]["relayedConnections"], 1);
    assert_eq!(raw["relayTelemetry"]["directConnections"], 2);
    assert_eq!(
        raw["relayTelemetry"]["activeRelayUrl"],
        "https://relay.example.invalid"
    );

    let decoded: PeerHostStatus = serde_json::from_value(raw).unwrap();
    assert_eq!(decoded, sample);
}
