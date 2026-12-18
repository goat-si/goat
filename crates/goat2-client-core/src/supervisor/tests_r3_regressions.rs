//! Deterministic regression tests proving every R3 and R4 P1/P2 finding is fixed.

use crate::contracts::{AppLifecyclePhase, DEFAULT_DRAIN_BATCH_BYTES};

use super::{
    CatalogHostInput, ConnectionStatus, ConnectionSupervisor, DIRECT_SOCKET_SWITCH_GRACE_MS,
    DirectAddressHint, DrainState, GovernorHostState, HostRole, KEEPALIVE_MOBILE_QUIET_INTERVAL_MS,
    MachineConnectionKind, NetworkConnectivity, PEN_OVER_CAP_CLOSE_CODE, PeerReachability,
    RouteCandidate, RouteKind, RoutePreference, STICKY_WINNER_HYSTERESIS_MS,
    SocketEventDisposition, SupervisorCommand, SupervisorEvent,
};

fn host(id: &str) -> CatalogHostInput {
    CatalogHostInput {
        environment_id: id.into(),
        display_name: format!("Host {id}"),
        role: HostRole::Linked,
        connection_kind: MachineConnectionKind::Pen,
        is_hub: id == "home",
        enabled: true,
        reachability: PeerReachability::Reachable,
        server_version: Some("0.2.0".into()),
        drain_state: DrainState::Active,
        route_preference: RoutePreference::Auto,
        direct_addresses: vec![],
        last_seen_ms: Some(1_000),
    }
}

#[test]
fn r3_p1_1_deferred_focused_peer_dials_once_slot_vacates_after_switch_grace() {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.set_home_host(Some("home".into()));
    for id in ["home", "peer-b", "peer-c"] {
        sup.upsert_host(host(id)).expect("seed");
    }
    let h = sup.request_connect("home", vec![], 1_000).expect("home");
    sup.on_socket_connected("home", &h[0], Some(10), 1_050);
    let pc = sup.request_connect("peer-c", vec![], 1_100).expect("c");
    sup.on_socket_connected("peer-c", &pc[0], Some(20), 1_150);
    let _ = sup.take_commands();

    // Backgrounded: peer-b requests connect and takes focus while peer-c holds Direct.
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 2_000);
    sup.focus_host(Some("peer-b".into()), 2_050);
    let _ = sup.request_connect("peer-b", vec![], 2_100).expect("b bg");
    let _ = sup.take_commands();

    // Resume: peer-c still holds Direct (15s switch-grace armed), so peer-b stays deferred.
    sup.set_lifecycle_phase(AppLifecyclePhase::Active, 3_000);
    let _ = sup.take_commands();
    assert_eq!(sup.connection_status("peer-c"), ConnectionStatus::Connected);
    assert_eq!(sup.connection_status("peer-b"), ConnectionStatus::Suspended);

    // At switch-grace expiry (15s), peer-c vacates Direct and deferred peer-b dials immediately!
    sup.tick(3_000 + DIRECT_SOCKET_SWITCH_GRACE_MS);
    let cmds = sup.take_commands();
    assert!(cmds.iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { environment_id, .. } if environment_id == "peer-b"
    )));
    assert_eq!(
        sup.connection_status("peer-b"),
        ConnectionStatus::Connecting
    );
}

#[test]
fn r3_p1_2_empty_replacement_preserves_pending_race_and_direct_only_ip_swap_redials() {
    // 1. RelayOnly host with pending relay ignores direct-only probe without killing the relay.
    let mut sup = ConnectionSupervisor::with_default_config();
    let mut h = host("env-ro");
    h.route_preference = RoutePreference::RelayOnly;
    sup.upsert_host(h).expect("seed");
    let r = sup.request_connect("env-ro", vec![], 1_000).expect("relay");
    let _ = sup.take_commands();

    let empty = sup
        .request_connect(
            "env-ro",
            vec![RouteCandidate {
                route_id: "lan-only".into(),
                route_kind: RouteKind::DirectLan,
                endpoint: "192.168.1.10:8443".into(),
                rtt_estimate_ms: Some(5),
            }],
            1_100,
        )
        .expect("direct probe on RelayOnly");
    assert!(empty.is_empty());
    assert!(sup.take_commands().is_empty());
    assert_eq!(
        sup.on_socket_connected("env-ro", &r[0], Some(40), 1_200),
        SocketEventDisposition::Applied
    );
    assert_eq!(sup.connection_status("env-ro"), ConnectionStatus::Connected);

    // 2. DirectOnly IP swap mid-connect cancels old IP and immediately dials the new IP.
    let mut sup2 = ConnectionSupervisor::with_default_config();
    let mut d = host("env-do");
    d.route_preference = RoutePreference::DirectOnly;
    d.direct_addresses = vec![DirectAddressHint {
        address: "192.168.1.10".into(),
        port: 8443,
        route_kind: RouteKind::DirectLan,
        observed_at_ms: 1_000,
    }];
    sup2.upsert_host(d).expect("seed do");
    let _old = sup2.request_connect("env-do", vec![], 1_000).expect("dial");
    let _ = sup2.take_commands();

    sup2.update_direct_addresses(
        "env-do",
        vec![DirectAddressHint {
            address: "192.168.1.20".into(),
            port: 8443,
            route_kind: RouteKind::DirectLan,
            observed_at_ms: 1_100,
        }],
        None,
    )
    .expect("swap IP");
    let cmds = sup2.take_commands();
    assert!(cmds.iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { endpoint, .. } if endpoint == "192.168.1.20:8443"
    )));
    assert_eq!(
        sup2.connection_status("env-do"),
        ConnectionStatus::Connecting
    );
}

#[test]
fn r3_p1_3_failed_upgrade_4430_preserves_connected_incumbent_and_keepalive() {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.upsert_host(host("env-inc")).expect("seed");
    let r = sup
        .request_connect(
            "env-inc",
            vec![RouteCandidate {
                route_id: "relay".into(),
                route_kind: RouteKind::PenRelay,
                endpoint: "wss://relay.goat.si".into(),
                rtt_estimate_ms: Some(50),
            }],
            1_000,
        )
        .expect("relay");
    sup.on_socket_connected("env-inc", &r[0], Some(50), 1_050);

    let upg = sup
        .request_connect(
            "env-inc",
            vec![RouteCandidate {
                route_id: "lan".into(),
                route_kind: RouteKind::DirectLan,
                endpoint: "192.168.1.9:8443".into(),
                rtt_estimate_ms: Some(5),
            }],
            1_050 + STICKY_WINNER_HYSTERESIS_MS + 100,
        )
        .expect("upgrade");
    let _ = sup.take_commands();
    // Upgrade leg fails with 4430 while incumbent stays live.
    sup.on_socket_closed(
        "env-inc",
        &upg[0],
        Some(PEN_OVER_CAP_CLOSE_CODE),
        "ERR_PEN_OVER_CAP".into(),
        20_000,
    );
    // Repeat connect request under active 4430 must reject the extra dial WITHOUT corrupting Connected!
    let extra = sup.request_connect("env-inc", vec![], 20_100).expect("req");
    assert!(extra.is_empty());
    assert_eq!(
        sup.connection_status("env-inc"),
        ConnectionStatus::Connected
    );

    // Keepalive schedule remains intact for the live incumbent!
    let _ = sup.take_commands();
    sup.tick(1_050 + KEEPALIVE_MOBILE_QUIET_INTERVAL_MS);
    assert!(sup.take_commands().iter().any(|c| matches!(
        c,
        SupervisorCommand::SendKeepalivePing { socket_id, .. } if socket_id == &r[0]
    )));
}

#[test]
fn r3_p1_4_slot_confirmation_respects_reservation_and_duplicate_incumbent_keeps_racer() {
    // 1. Changing Home from A to B while A is dialing does NOT let A evict connected Direct C.
    let mut sup = ConnectionSupervisor::with_default_config();
    for id in ["a", "b", "c"] {
        sup.upsert_host(host(id)).expect("seed");
    }
    sup.set_home_host(Some("a".into()));
    let a = sup.request_connect("a", vec![], 1_000).expect("a");
    let c = sup.request_connect("c", vec![], 1_010).expect("c");
    sup.on_socket_connected("c", &c[0], Some(20), 1_020);

    sup.set_home_host(Some("b".into()));
    sup.on_socket_connected("a", &a[0], Some(10), 1_050);
    assert_eq!(sup.connection_status("c"), ConnectionStatus::Connected);
    assert_eq!(sup.connection_status("a"), ConnectionStatus::Connected);
    assert_eq!(sup.active_socket_count(), 2);

    let b = sup.request_connect("b", vec![], 1_100).expect("b");
    sup.on_socket_connected("b", &b[0], Some(10), 1_120);
    assert_eq!(sup.connection_status("b"), ConnectionStatus::Connected);
    assert_eq!(sup.connection_status("c"), ConnectionStatus::Connected);
    assert_eq!(sup.active_socket_count(), 2);

    // 2. Duplicate on_socket_connected for incumbent during an upgrade keeps the upgrade reservation!
    let upg = sup
        .request_connect(
            "b",
            vec![RouteCandidate {
                route_id: "lan-b".into(),
                route_kind: RouteKind::DirectLan,
                endpoint: "192.168.1.33:8443".into(),
                rtt_estimate_ms: Some(4),
            }],
            1_120 + STICKY_WINNER_HYSTERESIS_MS + 100,
        )
        .expect("upg");
    assert_eq!(sup.active_socket_count(), 3);
    let _ = sup.take_commands();
    assert_eq!(
        sup.on_socket_connected(
            "b",
            &b[0],
            Some(9),
            1_120 + STICKY_WINNER_HYSTERESIS_MS + 120
        ),
        SocketEventDisposition::Applied
    );
    assert_eq!(sup.active_socket_count(), 3);
    sup.set_lifecycle_phase(
        AppLifecyclePhase::Background,
        1_120 + STICKY_WINNER_HYSTERESIS_MS + 150,
    );
    assert!(sup.take_commands().iter().any(|c| matches!(
        c,
        SupervisorCommand::CloseSocket { socket_id, .. } if socket_id == &upg[0]
    )));
    assert_eq!(sup.active_socket_count(), 2);

    // 3. P2-1: Failing direct leg in a 2-leg race updates Connecting.socket_id to the surviving relay.
    let mut sup3 = ConnectionSupervisor::with_default_config();
    sup3.upsert_host(host("race")).expect("seed");
    let legs = sup3
        .request_connect(
            "race",
            vec![
                RouteCandidate {
                    route_id: "lan".into(),
                    route_kind: RouteKind::DirectLan,
                    endpoint: "192.168.1.44:8443".into(),
                    rtt_estimate_ms: Some(5),
                },
                RouteCandidate {
                    route_id: "relay".into(),
                    route_kind: RouteKind::PenRelay,
                    endpoint: "wss://relay.goat.si".into(),
                    rtt_estimate_ms: Some(50),
                },
            ],
            1_000,
        )
        .expect("race");
    sup3.on_socket_closed("race", &legs[0], None, "timeout".into(), 1_050);
    match sup3.host_state("race") {
        GovernorHostState::Connecting {
            socket_id,
            route_kind,
            ..
        } => {
            assert_eq!(socket_id, legs[1]);
            assert_eq!(route_kind, RouteKind::PenRelay);
        }
        other => panic!("expected Connecting on surviving relay, got {other:?}"),
    }
    // R4 P2-1: Surviving racer promotion emits a HostStateChanged event on drain_events.
    let batch = sup3.drain_events(DEFAULT_DRAIN_BATCH_BYTES);
    assert!(batch.events.iter().any(|ev| matches!(
        ev,
        SupervisorEvent::HostStateChanged {
            environment_id,
            state: GovernorHostState::Connecting { socket_id, route_kind: RouteKind::PenRelay, .. },
            status: ConnectionStatus::Connecting,
        } if environment_id == "race" && socket_id == &legs[1]
    )));
}

#[test]
fn r4_p1_1_unroutable_first_candidate_does_not_starve_routable_peer() {
    for occupied_home in [false, true] {
        for kind in [
            MachineConnectionKind::Pen,
            MachineConnectionKind::CloudRelay,
            MachineConnectionKind::DirectLan,
            MachineConnectionKind::Tailscale,
        ] {
            let mut sup = ConnectionSupervisor::with_default_config();
            if occupied_home {
                sup.set_home_host(Some("home".into()));
                sup.upsert_host(host("home")).expect("seed home");
                let h = sup.request_connect("home", vec![], 500).expect("home");
                sup.on_socket_connected("home", &h[0], Some(10), 550);
                let _ = sup.take_commands();
            }

            let mut a = host("a-direct-only");
            a.connection_kind = kind;
            a.route_preference = RoutePreference::DirectOnly;
            a.direct_addresses = vec![DirectAddressHint {
                address: "192.168.1.10".into(),
                port: 8443,
                route_kind: RouteKind::DirectLan,
                observed_at_ms: 1_000,
            }];
            let b = host("b-pen");
            sup.upsert_host(a).expect("seed a");
            sup.upsert_host(b).expect("seed b");

            // Offline: both A (DirectOnly) and B (Pen) request connections.
            sup.set_network_connectivity(NetworkConnectivity::Offline, 1_000);
            assert!(
                sup.request_connect("a-direct-only", vec![], 1_010)
                    .expect("req a")
                    .is_empty()
            );
            assert!(
                sup.request_connect("b-pen", vec![], 1_020)
                    .expect("req b")
                    .is_empty()
            );

            // Remove A's final direct hint while offline, then return online.
            sup.update_direct_addresses("a-direct-only", vec![], None)
                .expect("clear a hints");
            let _ = sup.take_commands();

            sup.set_network_connectivity(NetworkConnectivity::Online, 2_000);
            let cmds = sup.take_commands();
            assert!(
                !cmds.iter().any(|c| matches!(
                    c,
                    SupervisorCommand::DialSocket { environment_id, .. }
                        if environment_id == "a-direct-only"
                )),
                "unroutable A ({kind:?}, occupied_home={occupied_home}) must never synthesize a fake relay:// dial: {cmds:?}"
            );
            assert!(
                cmds.iter().any(|c| matches!(
                    c,
                    SupervisorCommand::DialSocket { environment_id, .. } if environment_id == "b-pen"
                )),
                "B must dial immediately for kind={kind:?} occupied_home={occupied_home}: {cmds:?}"
            );
            assert_eq!(sup.connection_status("b-pen"), ConnectionStatus::Connecting);
            assert_eq!(sup.active_socket_count(), if occupied_home { 2 } else { 1 });
        }
    }
}

#[test]
fn r4_p1_2_duplicate_active_incumbent_connected_is_idempotent_under_4430_bg_and_offline() {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.upsert_host(host("env-inc")).expect("seed");
    let r = sup
        .request_connect(
            "env-inc",
            vec![RouteCandidate {
                route_id: "relay".into(),
                route_kind: RouteKind::PenRelay,
                endpoint: "wss://relay.goat.si".into(),
                rtt_estimate_ms: Some(50),
            }],
            1_000,
        )
        .expect("relay");
    sup.on_socket_connected("env-inc", &r[0], Some(50), 1_050);

    // Upgrade leg fails with 4430 at t=20_000; repeat connect preserves incumbent.
    let upg = sup
        .request_connect(
            "env-inc",
            vec![RouteCandidate {
                route_id: "lan".into(),
                route_kind: RouteKind::DirectLan,
                endpoint: "192.168.1.9:8443".into(),
                rtt_estimate_ms: Some(5),
            }],
            1_050 + STICKY_WINNER_HYSTERESIS_MS + 100,
        )
        .expect("upgrade");
    sup.on_socket_closed(
        "env-inc",
        &upg[0],
        Some(PEN_OVER_CAP_CLOSE_CODE),
        "ERR_PEN_OVER_CAP".into(),
        20_000,
    );
    let _ = sup.request_connect("env-inc", vec![], 20_100).expect("req");
    let _ = sup.take_commands();

    // Duplicate connected notification for the live incumbent under 4430 must NOT close it!
    assert_eq!(
        sup.on_socket_connected("env-inc", &r[0], Some(45), 20_200),
        SocketEventDisposition::Applied
    );
    assert!(sup.take_commands().is_empty());
    assert_eq!(
        sup.connection_status("env-inc"),
        ConnectionStatus::Connected
    );

    // Same in Background!
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 21_000);
    let _ = sup.take_commands();
    assert_eq!(
        sup.on_socket_connected("env-inc", &r[0], Some(44), 21_100),
        SocketEventDisposition::Applied
    );
    assert!(sup.take_commands().is_empty());
    assert_eq!(
        sup.connection_status("env-inc"),
        ConnectionStatus::Connected
    );

    // Same while Offline!
    sup.set_lifecycle_phase(AppLifecyclePhase::Active, 22_000);
    sup.set_network_connectivity(NetworkConnectivity::Offline, 22_100);
    let _ = sup.take_commands();
    assert_eq!(
        sup.on_socket_connected("env-inc", &r[0], Some(43), 22_200),
        SocketEventDisposition::Applied
    );
    assert!(sup.take_commands().is_empty());
    assert_eq!(
        sup.connection_status("env-inc"),
        ConnectionStatus::Connected
    );
}

#[test]
fn r4_p2_2_catalog_replacement_stamps_monotonic_timestamp_not_zero() {
    let mut sup = ConnectionSupervisor::with_default_config();
    let mut d = host("env-ts");
    d.route_preference = RoutePreference::DirectOnly;
    d.direct_addresses = vec![DirectAddressHint {
        address: "192.168.1.10".into(),
        port: 8443,
        route_kind: RouteKind::DirectLan,
        observed_at_ms: 5_000,
    }];
    sup.upsert_host(d).expect("seed");
    let _ = sup.request_connect("env-ts", vec![], 5_000).expect("dial");
    sup.tick(5_500);

    sup.update_direct_addresses(
        "env-ts",
        vec![DirectAddressHint {
            address: "192.168.1.20".into(),
            port: 8443,
            route_kind: RouteKind::DirectLan,
            observed_at_ms: 5_500,
        }],
        None,
    )
    .expect("swap ip");

    match sup.host_state("env-ts") {
        GovernorHostState::Connecting { started_at_ms, .. } => {
            assert_eq!(started_at_ms, 5_500);
        }
        other => panic!("expected Connecting with started_at_ms=5500, got {other:?}"),
    }
}
