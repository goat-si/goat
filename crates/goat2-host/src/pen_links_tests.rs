use super::*;
use goat2_contracts::MeshHello;

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const T: &str = "2026-11-30T00:00:00Z";

#[test]
fn host_holds_fold_with_ui_and_survive_disconnect() {
    let mut state = InterestState::default();
    state.host_holds.insert("held".into());
    state.set_interest(1, "held", MachineInterest::Focus);
    state.set_interest(1, "other", MachineInterest::Visible);
    assert_eq!(state.folded().get("held"), Some(&MachineInterest::Focus));
    assert!(state.disconnect(1));
    assert_eq!(state.folded().get("held"), Some(&MachineInterest::Visible));
    assert!(!state.folded().contains_key("other"));
    state.host_holds.remove("held");
    assert!(state.folded().is_empty());
}

fn hello(device: &str) -> PeerHello {
    PeerHello {
        hello: MeshHello {
            protocol_version: 1,
            min_protocol_version: 1,
            capabilities: vec!["cards".into()],
            host_version: "1".into(),
        },
        machine: serde_json::from_value(
            serde_json::json!({"nodeId": device, "name": "Peer's chosen name"}),
        )
        .unwrap(),
    }
}

/// decide with this host's member list naming node A "Mac mini".
fn d(bindings: &Bindings, alerts: &IdentityAlerts, node: &str, device: &str) -> Decision {
    decide(bindings, alerts, node, &hello(device), T, |n| {
        (n == A).then(|| "Mac mini".to_owned())
    })
}

fn links(bindings: Arc<Bindings>, alerts: Arc<IdentityAlerts>) -> Arc<PenLinks> {
    PenLinks::new(
        PenNode::locate(
            Some("/nonexistent/pen"),
            Path::new("/"),
            Path::new("/"),
            PenChannel::Dev,
        ),
        PathBuf::from("/nonexistent/goat2-dev-pen"),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        alerts,
    )
}

/// Owner rule: a hello whose device id is bound to another Pen node is refused (no link) and raises an identity
/// alert naming the refused node with fixed text and the host-known holder, never the peer's name; nothing rebinds.
#[test]
fn a_device_id_held_by_another_node_is_refused_with_an_identity_alert() {
    let (bindings, alerts) = (Bindings::in_memory(), IdentityAlerts::default());
    assert_eq!(
        d(&bindings, &alerts, A, "device-x"),
        Decision::Link(hello("device-x").machine)
    );
    assert_eq!(
        d(&bindings, &alerts, B, "device-x"),
        Decision::Refused(Refusal::DeviceHeld { holder: A.into() })
    );
    assert_eq!(
        bindings.device_of(A).as_deref(),
        Some("device-x"),
        "never rebound"
    );
    assert_eq!(bindings.device_of(B), None);
    let list = alerts.list();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].kind, FleetAlertKind::Identity);
    assert_eq!(
        (
            list[0].machine.node_id.as_str(),
            list[0].machine.name.as_str()
        ),
        (B, UNKNOWN_MACHINE)
    );
    assert_eq!(list[0].key, format!("{B}:identity"));
    let holder = list[0].holder.as_ref().unwrap();
    assert_eq!(
        (holder.node_id.as_str(), holder.name.as_str()),
        ("device-x", "Mac mini"),
        "from this host's list"
    );
    assert!(!serde_json::to_string(&list[0]).unwrap().contains("chosen"));
    // a node that comes back with another device id is refused too (no holder: that id is unbound)
    assert_eq!(
        d(&bindings, &alerts, A, "device-y"),
        Decision::Refused(Refusal::NodeChanged {
            before: "device-x".into()
        })
    );
}

/// Owner rule: "Forget device" clears the binding and the machine pairs again on its next hello; only its own node
/// may take it back during the hold. forget never moves a device id; a refused node id is not a device id.
#[tokio::test]
async fn forget_then_the_next_hello_pairs_again() {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    let pen = links(bindings.clone(), alerts.clone());
    d(&bindings, &alerts, A, "device-x");
    d(&bindings, &alerts, B, "device-x");
    assert!(!pen.forget(B), "a refused Pen node id is not a device id");
    assert!(pen.forget("device-x"));
    assert_eq!(bindings.device_of(A), None);
    assert_eq!(
        d(&bindings, &alerts, B, "device-x"),
        Decision::Refused(Refusal::DeviceHeld { holder: A.into() })
    );
    assert_eq!(
        d(&bindings, &alerts, A, "device-x"),
        Decision::Link(hello("device-x").machine),
        "re-paired"
    );
    assert!(!pen.forget("never-seen"));
}

/// trust_machine: moves the device id the person saw to the refused node, only while that is still what the node
/// claims and another node still holds it; the former holder is refused afterwards.
#[tokio::test]
async fn trust_moves_the_device_only_on_current_information() {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    let pen = links(bindings.clone(), alerts.clone());
    d(&bindings, &alerts, A, "device-x");
    d(&bindings, &alerts, B, "device-x");
    assert_eq!(
        pen.trust(B, "device-other"),
        Trust::Changed,
        "not what it claims"
    );
    assert_eq!(pen.trust(A, "device-x"), Trust::NoAlert);
    assert_eq!(pen.trust(B, "device-x"), Trust::Done);
    assert!(pen.alerts().is_empty());
    assert_eq!(bindings.device_of(B).as_deref(), Some("device-x"));
    assert_eq!(
        d(&bindings, &alerts, A, "device-x"),
        Decision::Refused(Refusal::DeviceHeld { holder: B.into() })
    );
    assert_eq!(pen.trust(B, "device-x"), Trust::NoAlert, "already trusted");
}

/// The table lives in the mesh cache file: a binding survives a restart, unknown fields of the file are kept.
#[test]
fn bindings_persist_in_the_mesh_cache_and_keep_unknown_fields() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
    std::fs::write(
        dir.path().join("mesh/cache.json"),
        r#"{"machines":[],"future":1}"#,
    )
    .unwrap();
    let bindings = Bindings::load(dir.path());
    bindings.check_and_bind("device-x", A, T).unwrap();
    let again = Bindings::load(dir.path());
    assert_eq!(again.device_of(A).as_deref(), Some("device-x"));
    let raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("mesh/cache.json")).unwrap())
            .unwrap();
    assert_eq!(raw["future"], 1);
}

fn member(node: &str) -> SnapshotMember {
    SnapshotMember {
        node_id: node.into(),
        noise_pub: "x".into(),
        name: "member".into(),
        online: true,
    }
}

/// Lane E P2-1: a member that leaves the mesh loses its link and alert at once, but its binding stays (identity
/// memory, not access): another node claiming its device id is still refused, the former node rebinds on its return.
#[tokio::test]
async fn a_member_leaving_keeps_its_binding_and_loses_its_alert() {
    const C: &str = "cccccccccccccccccccccccccc";
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    let pen = links(bindings.clone(), alerts.clone());
    pen.sync(&[member(A), member(B)]);
    d(&bindings, &alerts, A, "device-x");
    d(&bindings, &alerts, B, "device-x");
    assert_eq!(pen.alerts().len(), 1);
    pen.sync(&[member(A)]);
    assert!(pen.alerts().is_empty(), "B left: its alert goes");
    pen.sync(&[member(C)]);
    assert_eq!(
        bindings.device_of(A).as_deref(),
        Some("device-x"),
        "A left: its binding stays"
    );
    assert_eq!(
        d(&bindings, &alerts, C, "device-x"),
        Decision::Refused(Refusal::DeviceHeld { holder: A.into() })
    );
    pen.sync(&[member(A), member(C)]);
    assert_eq!(
        d(&bindings, &alerts, A, "device-x"),
        Decision::Link(hello("device-x").machine),
        "the former node rebinds"
    );
    drop(pen);
    assert_eq!(
        bindings.device_of(A).as_deref(),
        Some("device-x"),
        "dropping the links (a session restart) keeps bindings"
    );
}

/// Lane E P2-2: a cache file that does not parse is moved aside, never overwritten; the new file holds only new
/// bindings.
#[test]
fn an_unparsable_cache_is_kept_aside() {
    let dir = tempfile::tempdir().unwrap();
    let mesh = dir.path().join("mesh");
    std::fs::create_dir_all(&mesh).unwrap();
    std::fs::write(mesh.join("cache.json"), b"{not json").unwrap();
    let bindings = Bindings::load(dir.path());
    assert_eq!(bindings.device_of(A), None);
    bindings.check_and_bind("device-y", B, T).unwrap();
    let aside: Vec<_> = std::fs::read_dir(&mesh)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("cache.json.unreadable-"))
        .collect();
    assert_eq!(aside.len(), 1, "{aside:?}");
    assert_eq!(std::fs::read(mesh.join(&aside[0])).unwrap(), b"{not json");
    let raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(mesh.join("cache.json")).unwrap()).unwrap();
    assert_eq!(raw["bindings"].as_array().unwrap().len(), 1);
    assert_eq!(raw["bindings"][0]["deviceId"], "device-y");
}

/// Pool cc-03 P2-2: a new binding that cannot be written is not made (no alert, table unchanged), so a restart can
/// never hand its device id to whichever node says it first; it binds once the file can be written.
#[test]
fn a_binding_that_cannot_be_written_is_not_made() {
    let dir = tempfile::tempdir().unwrap();
    let bindings = Bindings::load(dir.path());
    std::fs::write(dir.path().join("mesh"), b"a file where the folder goes").unwrap();
    let alerts = IdentityAlerts::default();
    assert_eq!(
        d(&bindings, &alerts, A, "device-x"),
        Decision::Refused(Refusal::NotSaved)
    );
    assert_eq!(bindings.device_of(A), None);
    assert!(alerts.list().is_empty(), "not an identity problem");
    std::fs::remove_file(dir.path().join("mesh")).unwrap();
    assert_eq!(
        d(&bindings, &alerts, A, "device-x"),
        Decision::Link(hello("device-x").machine)
    );
    assert_eq!(
        Bindings::load(dir.path()).device_of(A).as_deref(),
        Some("device-x")
    );
}

#[tokio::test]
async fn relay_counters_drain_state_and_fleet_telemetry_projection() {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    let pen = links(bindings.clone(), alerts.clone());
    pen.sync(&[member(A), member(B)]);
    assert_eq!(
        d(&bindings, &alerts, A, "device-a"),
        Decision::Link(hello("device-a").machine)
    );
    assert_eq!(
        d(&bindings, &alerts, B, "device-b"),
        Decision::Link(hello("device-b").machine)
    );

    // Record relayed traffic on A and direct traffic on B.
    pen.record_relay_traffic(
        A,
        1024,
        512,
        Some("https://relay-a.example.invalid".to_owned()),
    );
    pen.record_relay_traffic(A, 256, 128, None);
    pen.record_connection_path(B, false, None);
    pen.record_relay_traffic(B, 64, 32, None);

    let ca = pen.relay_counters_for_device("device-a");
    assert_eq!(ca.bytes_in, 1280);
    assert_eq!(ca.bytes_out, 640);
    assert_eq!(ca.total_bytes(), 1920);
    assert_eq!(ca.relayed_connections, 1);
    assert_eq!(
        ca.active_relay_url.as_deref(),
        Some("https://relay-a.example.invalid")
    );
    assert!(ca.is_relayed());

    let cb = pen.relay_counters_for_device("device-b");
    assert_eq!(cb.bytes_in, 64);
    assert_eq!(cb.bytes_out, 32);
    assert_eq!(cb.direct_connections, 1);
    assert!(!cb.is_relayed());

    let agg = pen.aggregate_relay_counters();
    assert_eq!(agg.bytes_in, 1344);
    assert_eq!(agg.bytes_out, 672);
    assert_eq!(agg.total_bytes(), 2016);
    assert_eq!(agg.relayed_connections, 1);
    assert_eq!(agg.direct_connections, 1);
    assert_eq!(
        agg.active_relay_url.as_deref(),
        Some("https://relay-a.example.invalid")
    );

    // Drain state defaults to Active and updates cleanly per device.
    assert_eq!(pen.machine_drain_state("device-a"), DrainState::Active);
    pen.set_machine_drain_state("device-a", DrainState::Cordoned);
    assert_eq!(pen.machine_drain_state("device-a"), DrainState::Cordoned);
    assert_eq!(pen.machine_drain_state("device-b"), DrainState::Active);

    // fleet_machine_telemetry projects FleetMachine + DrainState + RelayTrafficCounters.
    let telemetry = pen.fleet_machine_telemetry();
    assert_eq!(telemetry.len(), 2);
    assert_eq!(telemetry[0].machine.status.machine.node_id, "device-a");
    assert_eq!(telemetry[0].drain_state, DrainState::Cordoned);
    assert_eq!(telemetry[0].relay, Some(ca));
    assert_eq!(telemetry[1].machine.status.machine.node_id, "device-b");
    assert_eq!(telemetry[1].drain_state, DrainState::Active);
    assert_eq!(telemetry[1].relay, Some(cb));

    // Resetting back to Active removes the override.
    pen.set_machine_drain_state("device-a", DrainState::Active);
    assert_eq!(pen.machine_drain_state("device-a"), DrainState::Active);
}

#[tokio::test]
async fn relay_telemetry_tracks_active_links_without_reconnect_inflation_or_unverified_override() {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    let pen = links(bindings.clone(), alerts.clone());
    pen.sync(&[member(A), member(B)]);
    assert_eq!(
        d(&bindings, &alerts, A, "device-a"),
        Decision::Link(hello("device-a").machine)
    );
    assert_eq!(
        d(&bindings, &alerts, B, "device-b"),
        Decision::Link(hello("device-b").machine)
    );

    // Repeated reconnects on the same peer must NOT inflate direct_connections / relayed_connections.
    for _ in 0..5 {
        pen.record_connection_path(A, false, None);
    }
    pen.record_relay_traffic(A, 100, 50, None);
    let ca = pen.relay_counters_for_node(A);
    assert_eq!(ca.direct_connections, 1);
    assert_eq!(ca.relayed_connections, 0);
    assert_eq!(ca.active_relay_url, None);
    assert!(!ca.is_relayed());
    assert_eq!(pen.active_path_for_node(A), Some(MachinePath::Direct));

    // Unverified remote self-report must NOT mark a locally direct link as relayed.
    pen.record_reported_relay_url(A, Some("https://spoofed-relay.example.invalid".to_owned()));
    pen.record_relay_traffic(
        A,
        200,
        25,
        Some("https://spoofed-relay.example.invalid".to_owned()),
    );
    let ca_after_report = pen.relay_counters_for_node(A);
    assert_eq!(ca_after_report.direct_connections, 1);
    assert_eq!(ca_after_report.relayed_connections, 0);
    assert_eq!(ca_after_report.active_relay_url, None);
    assert!(!ca_after_report.is_relayed());
    assert_eq!(ca_after_report.bytes_in, 300);
    assert_eq!(ca_after_report.bytes_out, 75);
    assert_eq!(pen.active_path_for_node(A), Some(MachinePath::Direct));
    assert_eq!(
        pen.reported_relay_url_for_node(A).as_deref(),
        Some("https://spoofed-relay.example.invalid")
    );

    // Repeated relayed reconnects on B stay at relayed_connections = 1.
    for _ in 0..4 {
        pen.record_connection_path(B, true, Some("https://relay-b.example.invalid".to_owned()));
    }
    pen.record_relay_traffic(B, 512, 256, None);
    let cb = pen.relay_counters_for_node(B);
    assert_eq!(cb.direct_connections, 0);
    assert_eq!(cb.relayed_connections, 1);
    assert_eq!(
        cb.active_relay_url.as_deref(),
        Some("https://relay-b.example.invalid")
    );
    assert!(cb.is_relayed());

    // Aggregate reflects exactly 1 direct + 1 relayed active link.
    let agg = pen.aggregate_relay_counters();
    assert_eq!(agg.direct_connections, 1);
    assert_eq!(agg.relayed_connections, 1);
    assert_eq!(agg.bytes_in, 812);
    assert_eq!(agg.bytes_out, 331);

    // Disconnecting B clears its active path and active_relay_url while preserving monotonic bytes.
    pen.record_connection_disconnected(B);
    let cb_disc = pen.relay_counters_for_node(B);
    assert_eq!(cb_disc.direct_connections, 0);
    assert_eq!(cb_disc.relayed_connections, 0);
    assert_eq!(cb_disc.active_relay_url, None);
    assert!(!cb_disc.is_relayed());
    assert_eq!(cb_disc.bytes_in, 512);
    assert_eq!(cb_disc.bytes_out, 256);
    assert_eq!(pen.active_path_for_node(B), None);

    // Aggregate now reports 1 direct and 0 relayed, with preserved monotonic bytes.
    let agg_after_disc = pen.aggregate_relay_counters();
    assert_eq!(agg_after_disc.direct_connections, 1);
    assert_eq!(agg_after_disc.relayed_connections, 0);
    assert_eq!(agg_after_disc.active_relay_url, None);
    assert_eq!(agg_after_disc.bytes_in, 812);
    assert_eq!(agg_after_disc.bytes_out, 331);

    // Reconnecting B as direct switches cleanly without stale relay URL.
    pen.record_connection_path(B, false, None);
    let cb_direct = pen.relay_counters_for_node(B);
    assert_eq!(cb_direct.direct_connections, 1);
    assert_eq!(cb_direct.relayed_connections, 0);
    assert_eq!(cb_direct.active_relay_url, None);
    assert!(!cb_direct.is_relayed());
    let agg_both_direct = pen.aggregate_relay_counters();
    assert_eq!(agg_both_direct.direct_connections, 2);
    assert_eq!(agg_both_direct.relayed_connections, 0);
}

#[tokio::test]
async fn unlinked_fleet_machines_state_reflects_pen_online_flag() {
    assert_eq!(
        PenLinksConfig::default().max_active_links,
        DEFAULT_MAX_ACTIVE_LINKS
    );
    assert_eq!(
        PenLinksConfig::default().idle_evict_after,
        DEFAULT_IDLE_EVICT_AFTER
    );

    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    bindings.check_and_bind("device-a", A, T).unwrap();
    bindings.check_and_bind("device-b", B, T).unwrap();
    let pen = links(bindings, alerts);
    pen.sync(&[
        SnapshotMember {
            node_id: A.into(),
            noise_pub: "x".into(),
            name: "Online Peer".into(),
            online: true,
        },
        SnapshotMember {
            node_id: B.into(),
            noise_pub: "y".into(),
            name: "Offline Peer".into(),
            online: false,
        },
    ]);

    let machines = pen.fleet_machines();
    assert_eq!(machines.len(), 2);
    let a = machines
        .iter()
        .find(|m| m.status.machine.node_id == "device-a")
        .unwrap();
    let b = machines
        .iter()
        .find(|m| m.status.machine.node_id == "device-b")
        .unwrap();
    assert_eq!(a.status.state, MachineState::Online);
    assert!(a.status.path.is_none());
    assert_eq!(b.status.state, MachineState::Offline);
    assert!(b.status.path.is_none());
    pen.stop();
}
