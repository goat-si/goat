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
        live_heads: Some(goat2_mesh::live_heads::LiveHeadTracker::new("dev-1", 7, 64).poke()),
        tailscale_ipv4: Some("100.64.10.20".to_owned()),
        tailscale_dns_name: Some("dev-1.tail1234.ts.net".to_owned()),
    };

    let raw = serde_json::to_value(&sample).unwrap();
    assert_eq!(raw["drainState"], "draining");
    assert_eq!(raw["liveHeads"]["nodeId"], "dev-1");
    assert_eq!(
        raw["liveHeads"]["contentHash"].as_str().map(str::len),
        Some(64)
    );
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

    // An older peer sends no announcement or tailscale identity; unknown/absent fields default cleanly.
    let mut old = serde_json::to_value(&sample).unwrap();
    old.as_object_mut().unwrap().remove("liveHeads");
    old.as_object_mut().unwrap().remove("tailscaleIpv4");
    old.as_object_mut().unwrap().remove("tailscaleDnsName");
    let old_decoded = serde_json::from_value::<PeerHostStatus>(old).unwrap();
    assert_eq!(old_decoded.live_heads, None);
    assert_eq!(old_decoded.tailscale_ipv4, None);
    assert_eq!(old_decoded.tailscale_dns_name, None);
    let mut bad = serde_json::to_value(&sample).unwrap();
    bad["liveHeads"]["contentHash"] = json!("not-hex");
    let read: PeerHostStatus = serde_json::from_value(bad).unwrap();
    assert_eq!(read.live_heads, None);
    assert_eq!(read.drain_state, Some(DrainState::Draining));
}
