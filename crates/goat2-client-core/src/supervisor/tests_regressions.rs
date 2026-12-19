//! Deterministic regression tests proving every R1 P1, P2, and P3 finding is fixed.

use crate::contracts::{AppLifecyclePhase, ClientSurface, DEFAULT_DRAIN_BATCH_BYTES};

use super::{
    CatalogHostInput, ConnectionStatus, ConnectionSupervisor, DirectAddressHint, DrainState,
    GovernorHostState, HostCatalog, HostRole, MAX_ACTIVE_MOBILE_SOCKETS, MAX_CATALOG_HOSTS,
    MAX_DIRECT_ADDRESSES_PER_HOST, MachineConnectionKind, NetworkConnectivity,
    PEN_OVER_CAP_BACKOFF_MS, PEN_OVER_CAP_CLOSE_CODE, PeerReachability, RouteCandidate, RouteKind,
    RoutePreference, STICKY_WINNER_HYSTERESIS_MS, SocketEventDisposition, SupervisorCommand,
    SupervisorConfig, SupervisorError,
};

fn host(id: &str, enabled: bool) -> CatalogHostInput {
    CatalogHostInput {
        environment_id: id.into(),
        display_name: format!("Host {id}"),
        role: HostRole::Linked,
        connection_kind: MachineConnectionKind::Pen,
        is_hub: id == "home",
        enabled,
        reachability: PeerReachability::Reachable,
        server_version: Some("0.2.0".into()),
        drain_state: DrainState::Active,
        route_preference: RoutePreference::Auto,
        direct_addresses: vec![],
        last_seen_ms: Some(1_000),
    }
}

#[test]
fn p1_1_concurrent_dials_reserve_slots_cap_global_racer_and_fence_superseded_peers() {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.set_home_host(Some("home".into()));
    for id in ["home", "peer-a", "peer-b", "peer-c", "peer-d"] {
        sup.upsert_host(host(id, true)).expect("seed");
    }
    let home_ids = sup.request_connect("home", vec![], 1_000).expect("home");
    sup.on_socket_connected("home", &home_ids[0], Some(10), 1_050);
    let _ = sup.take_commands();

    // Four peers request connections before any completes.
    let a = sup.request_connect("peer-a", vec![], 1_100).expect("a");
    assert_eq!(sup.active_socket_count(), MAX_ACTIVE_MOBILE_SOCKETS);
    let b = sup.request_connect("peer-b", vec![], 1_110).expect("b");
    assert_eq!(sup.active_socket_count(), MAX_ACTIVE_MOBILE_SOCKETS);
    let c = sup.request_connect("peer-c", vec![], 1_120).expect("c");
    assert_eq!(sup.active_socket_count(), MAX_ACTIVE_MOBILE_SOCKETS);
    let d = sup.request_connect("peer-d", vec![], 1_130).expect("d");
    assert_eq!(sup.active_socket_count(), MAX_ACTIVE_MOBILE_SOCKETS);

    // D completes cleanly; superseded A, B, C completions are StaleDropped and never evict D.
    assert_eq!(
        sup.on_socket_connected("peer-d", &d[0], Some(20), 1_200),
        SocketEventDisposition::Applied
    );
    assert_eq!(
        sup.on_socket_connected("peer-a", &a[0], Some(5), 1_210),
        SocketEventDisposition::StaleDropped
    );
    assert_eq!(
        sup.on_socket_connected("peer-b", &b[0], Some(5), 1_220),
        SocketEventDisposition::StaleDropped
    );
    assert_eq!(
        sup.on_socket_connected("peer-c", &c[0], Some(5), 1_230),
        SocketEventDisposition::StaleDropped
    );
    assert_eq!(sup.connection_status("peer-d"), ConnectionStatus::Connected);
    assert_eq!(sup.active_socket_count(), MAX_ACTIVE_MOBILE_SOCKETS);
}

#[test]
fn p1_2_evicted_peer_never_resurrects_on_resume_to_displace_intended_peer() {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.set_home_host(Some("home".into()));
    for id in ["home", "peer-b", "peer-c"] {
        sup.upsert_host(host(id, true)).expect("seed");
    }

    let home = sup.request_connect("home", vec![], 1_000).expect("home");
    sup.on_socket_connected("home", &home[0], Some(10), 1_050);
    let pb = sup.request_connect("peer-b", vec![], 1_100).expect("b");
    sup.on_socket_connected("peer-b", &pb[0], Some(20), 1_150);

    // Peer C replaces Peer B.
    let pc = sup.request_connect("peer-c", vec![], 1_200).expect("c");
    sup.on_socket_connected("peer-c", &pc[0], Some(20), 1_250);
    let _ = sup.take_commands();

    // Background and return to Active: Peer B must NOT redial or evict Peer C.
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 2_000);
    let _ = sup.take_commands();
    sup.set_lifecycle_phase(AppLifecyclePhase::Active, 3_000);
    let cmds = sup.take_commands();
    assert!(!cmds.iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { environment_id, .. } if environment_id == "peer-b"
    )));
    assert_eq!(sup.connection_status("peer-c"), ConnectionStatus::Connected);
    assert_eq!(
        sup.connection_status("peer-b"),
        ConnectionStatus::Disconnected
    );
}

#[test]
fn p1_3_over_cap_4430_and_circuit_deadlines_hold_across_resume_races_and_upgrades() {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.upsert_host(host("env-1", true)).expect("seed");

    // 1. 4430 at 10ms followed by Background -> Active at 15ms must NOT dial early.
    let s1 = sup.request_connect("env-1", vec![], 5).expect("dial");
    let _ = sup.take_commands();
    sup.on_socket_closed(
        "env-1",
        &s1[0],
        Some(PEN_OVER_CAP_CLOSE_CODE),
        "ERR_PEN_OVER_CAP".into(),
        10,
    );
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 12);
    let _ = sup.take_commands();
    sup.set_lifecycle_phase(AppLifecyclePhase::Active, 15);
    assert!(
        !sup.take_commands()
            .iter()
            .any(|c| matches!(c, SupervisorCommand::DialSocket { .. }))
    );
    assert!(matches!(
        sup.host_state("env-1"),
        GovernorHostState::Backoff { retry_at_ms, .. } if retry_at_ms >= 10 + PEN_OVER_CAP_BACKOFF_MS
    ));

    // 2. Racing relay gets 4430 while direct is still pending -> when direct fails, 4430 floor holds.
    sup.upsert_host(host("env-2", true)).expect("seed 2");
    let legs = sup
        .request_connect(
            "env-2",
            vec![
                RouteCandidate {
                    route_id: "lan".into(),
                    route_kind: RouteKind::DirectLan,
                    endpoint: "192.168.1.2:8443".into(),
                    rtt_estimate_ms: Some(10),
                },
                RouteCandidate {
                    route_id: "relay".into(),
                    route_kind: RouteKind::PenRelay,
                    endpoint: "wss://relay.goat.si".into(),
                    rtt_estimate_ms: Some(60),
                },
            ],
            1_000,
        )
        .expect("race");
    let _ = sup.take_commands();
    sup.on_socket_closed(
        "env-2",
        &legs[1],
        Some(PEN_OVER_CAP_CLOSE_CODE),
        "ERR_PEN_OVER_CAP".into(),
        1_100,
    );
    sup.on_socket_closed("env-2", &legs[0], None, "lan timeout".into(), 1_200);
    match sup.host_state("env-2") {
        GovernorHostState::Backoff { retry_at_ms, .. } => {
            assert!(retry_at_ms >= 1_100 + PEN_OVER_CAP_BACKOFF_MS);
        }
        other => panic!("expected 4430 Backoff, got {other:?}"),
    }

    // 3. Pending upgrade leg cannot promote after incumbent gets 4430.
    sup.upsert_host(host("env-3", true)).expect("seed 3");
    let r3 = sup
        .request_connect(
            "env-3",
            vec![RouteCandidate {
                route_id: "relay".into(),
                route_kind: RouteKind::PenRelay,
                endpoint: "wss://relay.goat.si".into(),
                rtt_estimate_ms: Some(60),
            }],
            2_000,
        )
        .expect("relay");
    sup.on_socket_connected("env-3", &r3[0], Some(60), 2_050);
    let upg = sup
        .request_connect(
            "env-3",
            vec![RouteCandidate {
                route_id: "lan".into(),
                route_kind: RouteKind::DirectLan,
                endpoint: "192.168.1.3:8443".into(),
                rtt_estimate_ms: Some(5),
            }],
            2_050 + STICKY_WINNER_HYSTERESIS_MS + 100,
        )
        .expect("upgrade");
    let _ = sup.take_commands();
    sup.on_socket_closed(
        "env-3",
        &r3[0],
        Some(PEN_OVER_CAP_CLOSE_CODE),
        "ERR_PEN_OVER_CAP".into(),
        20_000,
    );
    assert_eq!(
        sup.on_socket_connected("env-3", &upg[0], Some(5), 20_050),
        SocketEventDisposition::StaleDropped
    );
    assert_ne!(sup.connection_status("env-3"), ConnectionStatus::Connected);
}

#[test]
fn p1_4_disabled_hosts_and_deleted_direct_ips_are_purged_from_retries() {
    let mut sup = ConnectionSupervisor::with_default_config();
    let mut h = host("env-1", true);
    h.direct_addresses = vec![DirectAddressHint {
        address: "192.168.1.55".into(),
        port: 8443,
        route_kind: RouteKind::DirectLan,
        observed_at_ms: 1_000,
    }];
    sup.upsert_host(h.clone()).expect("seed");

    let s1 = sup.request_connect("env-1", vec![], 1_000).expect("dial");
    let _ = sup.take_commands();
    // Delete the direct IP while in Backoff, then let retry fire -> deleted IP must NOT be dialed!
    sup.on_socket_closed("env-1", &s1[0], None, "drop".into(), 1_100);
    sup.on_socket_closed("env-1", &s1[1], None, "drop".into(), 1_150);
    sup.update_direct_addresses("env-1", vec![], None)
        .expect("remove direct ip");
    let retry_at = match sup.host_state("env-1") {
        GovernorHostState::Backoff { retry_at_ms, .. } => retry_at_ms,
        other => panic!("expected Backoff, got {other:?}"),
    };
    let _ = sup.take_commands();
    sup.tick(retry_at);
    let cmds = sup.take_commands();
    assert!(!cmds.is_empty());
    assert!(!cmds.iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { endpoint, .. } if endpoint.contains("192.168.1.55")
    )));

    // Disable host during active/backoff -> closes immediately and never dials on tick.
    let mut disabled = h;
    disabled.enabled = false;
    sup.upsert_host(disabled).expect("disable");
    let _ = sup.take_commands();
    sup.tick(retry_at + 100_000);
    assert!(sup.take_commands().is_empty());
    assert_eq!(
        sup.connection_status("env-1"),
        ConnectionStatus::Disconnected
    );
}

#[test]
fn p1_5_offline_and_surface_only_connects_recover_and_connected_is_not_overwritten() {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.upsert_host(host("env-off", true)).expect("seed off");
    sup.upsert_host(host("env-surf", true)).expect("seed surf");

    // 1. Offline connect request recovers automatically when connectivity turns Online.
    sup.set_network_connectivity(NetworkConnectivity::Offline, 1_000);
    assert!(
        sup.request_connect("env-off", vec![], 1_100)
            .expect("offline req")
            .is_empty()
    );
    let _ = sup.take_commands();
    sup.set_network_connectivity(NetworkConnectivity::Online, 2_000);
    assert!(sup.take_commands().iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { environment_id, .. } if environment_id == "env-off"
    )));

    // 2. Surface-only background connect recovers when surface returns to Workspace.
    sup.set_client_surface(ClientSurface::Background, 3_000);
    let _ = sup.take_commands();
    assert!(
        sup.request_connect("env-surf", vec![], 3_100)
            .expect("surface bg req")
            .is_empty()
    );
    sup.set_client_surface(ClientSurface::Workspace, 4_000);
    assert!(sup.take_commands().iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { environment_id, .. } if environment_id == "env-surf"
    )));

    // 3. Requesting connect while ALREADY Connected and Backgrounded must NOT overwrite Connected!
    let mut sup2 = ConnectionSupervisor::with_default_config();
    sup2.upsert_host(host("live", true)).expect("seed live");
    let live = sup2.request_connect("live", vec![], 1_000).expect("dial");
    sup2.on_socket_connected("live", &live[0], Some(15), 1_050);
    sup2.set_lifecycle_phase(AppLifecyclePhase::Background, 2_000);
    let _ = sup2.request_connect("live", vec![], 2_100);
    assert_eq!(sup2.connection_status("live"), ConnectionStatus::Connected);
}

#[test]
fn p1_7_strict_direct_address_allowlist_and_atomic_import_rollback() {
    let mut catalog = HostCatalog::new();
    catalog.upsert_host(host("env-1", true)).expect("seed 1");
    catalog.upsert_host(host("env-2", true)).expect("seed 2");

    // Credential-like `token=TEST` must be rejected by strict IP/RFC-1123 allowlist.
    let bad_payload = r#"{"schemaVersion":1,"hosts":[{"environmentId":"env-1","routePreference":"prefer_direct","directAddresses":[{"address":"token=TEST","port":8443,"routeKind":"direct_lan","observedAtMs":1}]}]}"#;
    assert!(matches!(
        catalog.import_direct_hints_json(bad_payload),
        Err(SupervisorError::InvalidInput { .. })
    ));

    // Partial-failure atomicity: valid host 1 + invalid host 2 must NOT commit host 1!
    let mixed = r#"{"schemaVersion":1,"hosts":[{"environmentId":"env-1","routePreference":"prefer_direct","directAddresses":[{"address":"192.168.1.10","port":8443,"routeKind":"direct_lan","observedAtMs":1}]},{"environmentId":"env-2","routePreference":"auto","directAddresses":[{"address":"192.168.1.20/bad","port":8443,"routeKind":"direct_lan","observedAtMs":2}]}]}"#;
    let rev_before = catalog.revision();
    assert!(matches!(
        catalog.import_direct_hints_json(mixed),
        Err(SupervisorError::InvalidInput { .. })
    ));
    assert_eq!(catalog.revision(), rev_before);
    assert!(
        catalog
            .get("env-1")
            .expect("env-1")
            .direct_addresses
            .is_empty()
    );
    assert_eq!(
        catalog.get("env-1").expect("env-1").route_preference,
        RoutePreference::Auto
    );
}

#[test]
fn p2_upgrade_preserves_failover_pool_full_catalog_roundtrip_and_single_close_on_remove() {
    // 1. P2-3: Direct-only upgrade probe preserves relay route in pool for subsequent fast failover.
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.upsert_host(host("env-u", true)).expect("seed");
    let r = sup
        .request_connect(
            "env-u",
            vec![RouteCandidate {
                route_id: "relay-1".into(),
                route_kind: RouteKind::PenRelay,
                endpoint: "wss://relay.goat.si".into(),
                rtt_estimate_ms: Some(50),
            }],
            1_000,
        )
        .expect("relay");
    sup.on_socket_connected("env-u", &r[0], Some(50), 1_050);
    let upg = sup
        .request_connect(
            "env-u",
            vec![RouteCandidate {
                route_id: "lan-1".into(),
                route_kind: RouteKind::DirectLan,
                endpoint: "192.168.1.9:8443".into(),
                rtt_estimate_ms: Some(5),
            }],
            1_050 + STICKY_WINNER_HYSTERESIS_MS + 100,
        )
        .expect("upgrade");
    sup.on_socket_connected(
        "env-u",
        &upg[0],
        Some(5),
        1_050 + STICKY_WINNER_HYSTERESIS_MS + 150,
    );
    let _ = sup.take_commands();
    // Dropping the upgraded DirectLan immediately fails over to the preserved relay-1!
    sup.on_socket_closed(
        "env-u",
        &upg[0],
        None,
        "lan lost".into(),
        1_050 + STICKY_WINNER_HYSTERESIS_MS + 500,
    );
    assert_eq!(sup.stats().failovers_triggered, 1);
    assert!(sup.take_commands().iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { route_id, .. } if route_id == "relay-1"
    )));

    // 2. P3-1: Removing a connected host emits exactly ONE CloseSocket per socket.
    let mut sup_rm = ConnectionSupervisor::with_default_config();
    sup_rm.upsert_host(host("rm-1", true)).expect("seed");
    let rm_ids = sup_rm.request_connect("rm-1", vec![], 1_000).expect("dial");
    sup_rm.on_socket_connected("rm-1", &rm_ids[0], Some(10), 1_050);
    let _ = sup_rm.take_commands();
    assert!(sup_rm.remove_host("rm-1"));
    let close_count = sup_rm
        .take_commands()
        .into_iter()
        .filter(|c| matches!(c, SupervisorCommand::CloseSocket { socket_id, .. } if socket_id == &rm_ids[0]))
        .count();
    assert_eq!(close_count, 1);

    // 3. P2-1 + P2-2: Full 256-host x 16-hint export round-trips cleanly AND default 64 KiB drain stays <= 64 KiB JSON!
    let mut full = ConnectionSupervisor::new(SupervisorConfig {
        max_queued_events: 1024,
        ..SupervisorConfig::default()
    })
    .expect("cfg");
    let mut entries = Vec::with_capacity(MAX_CATALOG_HOSTS);
    for h_idx in 0..MAX_CATALOG_HOSTS {
        let mut h = host(&format!("host-{h_idx:03}"), true);
        h.direct_addresses = (0..MAX_DIRECT_ADDRESSES_PER_HOST)
            .map(|a_idx| DirectAddressHint {
                address: format!("192.168.{}.{a_idx}", h_idx % 250),
                port: 8443 + a_idx as u16,
                route_kind: RouteKind::DirectLan,
                observed_at_ms: 1_000,
            })
            .collect();
        entries.push(h);
    }
    full.apply_catalog_snapshot(entries).expect("snapshot 256");
    let batch = full.drain_events(0);
    let serialized = serde_json::to_string(&batch).expect("serialize batch");
    assert!(
        (serialized.len() as u64) <= DEFAULT_DRAIN_BATCH_BYTES,
        "default drain serialized to {} bytes (> {})",
        serialized.len(),
        DEFAULT_DRAIN_BATCH_BYTES
    );

    let exported = full.export_direct_hints_json().expect("export 256x16");
    let mut restore = HostCatalog::new();
    for h_idx in 0..MAX_CATALOG_HOSTS {
        restore
            .upsert_host(host(&format!("host-{h_idx:03}"), true))
            .expect("seed restore");
    }
    let imported = restore
        .import_direct_hints_json(&exported)
        .expect("import 256x16 round-trip");
    assert_eq!(imported.len(), MAX_CATALOG_HOSTS);
}
