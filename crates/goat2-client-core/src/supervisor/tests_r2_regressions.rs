//! Deterministic regression tests proving every R2 P1 and P2 finding is fixed.

use crate::contracts::AppLifecyclePhase;

use super::{
    CatalogHostInput, ConnectionStatus, ConnectionSupervisor, DirectAddressHint, DrainState,
    GovernorHostState, HostRole, MachineConnectionKind, NetworkConnectivity,
    PEN_OVER_CAP_BACKOFF_MS, PEN_OVER_CAP_CLOSE_CODE, PeerReachability, RouteCandidate, RouteKind,
    RoutePreference, STICKY_WINNER_HYSTERESIS_MS, SocketEventDisposition, SupervisorCommand,
    SupervisorError,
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
fn r2_p1_1_rejected_last_handshake_exits_connecting_and_recovers() {
    // Case A: Relay hits 4430 at 200ms, direct handshake arrives at 250ms -> rejected -> enters Backoff
    // with 4430 deadline and dials once the 60s floor expires (never stranded in Connecting).
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.upsert_host(host("env-a")).expect("seed");
    let legs = sup
        .request_connect(
            "env-a",
            vec![
                RouteCandidate {
                    route_id: "lan".into(),
                    route_kind: RouteKind::DirectLan,
                    endpoint: "192.168.1.10:8443".into(),
                    rtt_estimate_ms: Some(10),
                },
                RouteCandidate {
                    route_id: "relay".into(),
                    route_kind: RouteKind::PenRelay,
                    endpoint: "wss://relay.goat.si".into(),
                    rtt_estimate_ms: Some(60),
                },
            ],
            100,
        )
        .expect("race");
    let _ = sup.take_commands();

    sup.on_socket_closed(
        "env-a",
        &legs[1],
        Some(PEN_OVER_CAP_CLOSE_CODE),
        "ERR_PEN_OVER_CAP".into(),
        200,
    );
    assert_eq!(
        sup.on_socket_connected("env-a", &legs[0], Some(10), 250),
        SocketEventDisposition::Applied
    );
    match sup.host_state("env-a") {
        GovernorHostState::Backoff { retry_at_ms, .. } => {
            assert_eq!(retry_at_ms, 200 + PEN_OVER_CAP_BACKOFF_MS);
        }
        other => panic!("expected Backoff after 4430-rejected handshake, got {other:?}"),
    }
    let _ = sup.take_commands();
    sup.tick(200 + PEN_OVER_CAP_BACKOFF_MS);
    assert!(sup.take_commands().iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { environment_id, .. } if environment_id == "env-a"
    )));

    // Case B: Offline transition while Connecting interrupts pending dial and recovers when Online.
    let mut sup2 = ConnectionSupervisor::with_default_config();
    sup2.upsert_host(host("env-b")).expect("seed b");
    let _ = sup2.request_connect("env-b", vec![], 1_000).expect("dial");
    let _ = sup2.take_commands();
    sup2.set_network_connectivity(NetworkConnectivity::Offline, 1_100);
    assert_eq!(
        sup2.connection_status("env-b"),
        ConnectionStatus::Disconnected
    );
    let _ = sup2.take_commands();
    sup2.set_network_connectivity(NetworkConnectivity::Online, 1_200);
    assert!(sup2.take_commands().iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { environment_id, .. } if environment_id == "env-b"
    )));
}

#[test]
fn r2_p1_2_undispatched_dials_are_purged_on_replacement_revocation_and_4430() {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.upsert_host(host("env-1")).expect("seed");

    // Two consecutive connects followed by revoke BEFORE take_commands -> zero DialSockets!
    let _ = sup.request_connect("env-1", vec![], 1_000).expect("req 1");
    let _ = sup.request_connect("env-1", vec![], 1_010).expect("req 2");
    sup.revoke_host("env-1").expect("revoke");
    let cmds = sup.take_commands();
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, SupervisorCommand::DialSocket { .. })),
        "unexpected undispatched DialSocket after revoke: {cmds:?}"
    );
    assert!(
        cmds.is_empty(),
        "expected clean command queue, got {cmds:?}"
    );

    // Undispatched upgrade DialSocket is purged when incumbent receives 4430.
    sup.upsert_host(host("env-2")).expect("seed 2");
    let r = sup
        .request_connect(
            "env-2",
            vec![RouteCandidate {
                route_id: "relay".into(),
                route_kind: RouteKind::PenRelay,
                endpoint: "wss://relay.goat.si".into(),
                rtt_estimate_ms: Some(50),
            }],
            2_000,
        )
        .expect("relay");
    let _ = sup.take_commands();
    sup.on_socket_connected("env-2", &r[0], Some(50), 2_050);
    let _ = sup.take_commands();

    let _upg = sup
        .request_connect(
            "env-2",
            vec![RouteCandidate {
                route_id: "lan".into(),
                route_kind: RouteKind::DirectLan,
                endpoint: "192.168.1.9:8443".into(),
                rtt_estimate_ms: Some(5),
            }],
            2_050 + STICKY_WINNER_HYSTERESIS_MS + 100,
        )
        .expect("upgrade");
    // Do NOT take_commands() yet; incumbent closes with 4430.
    sup.on_socket_closed(
        "env-2",
        &r[0],
        Some(PEN_OVER_CAP_CLOSE_CODE),
        "ERR_PEN_OVER_CAP".into(),
        2_050 + STICKY_WINNER_HYSTERESIS_MS + 110,
    );
    let cmds2 = sup.take_commands();
    assert!(
        !cmds2
            .iter()
            .any(|c| matches!(c, SupervisorCommand::DialSocket { .. })),
        "undispatched upgrade survived 4430: {cmds2:?}"
    );
}

#[test]
fn r2_p1_3_active_drop_during_upgrade_cancels_upgrade_before_failover() {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.set_home_host(Some("home".into()));
    sup.upsert_host(host("home")).expect("home");
    sup.upsert_host(host("peer-b")).expect("peer-b");

    let h = sup
        .request_connect(
            "home",
            vec![
                RouteCandidate {
                    route_id: "lan-h".into(),
                    route_kind: RouteKind::DirectLan,
                    endpoint: "192.168.1.10:8443".into(),
                    rtt_estimate_ms: Some(5),
                },
                RouteCandidate {
                    route_id: "relay-h".into(),
                    route_kind: RouteKind::PenRelay,
                    endpoint: "wss://relay.goat.si".into(),
                    rtt_estimate_ms: Some(50),
                },
            ],
            1_000,
        )
        .expect("home race");
    let _ = sup.take_commands();
    sup.on_socket_connected("home", &h[1], Some(50), 1_050);
    let _ = sup.take_commands();

    // Start an upgrade probe beside active relay socket.
    let upg = sup
        .request_connect(
            "home",
            vec![RouteCandidate {
                route_id: "lan-h".into(),
                route_kind: RouteKind::DirectLan,
                endpoint: "192.168.1.10:8443".into(),
                rtt_estimate_ms: Some(5),
            }],
            1_050 + STICKY_WINNER_HYSTERESIS_MS + 100,
        )
        .expect("upgrade");
    let _ = sup.take_commands(); // upgrade is now in-flight on transport

    // Active relay drops -> MUST cancel/close the old upgrade BEFORE launching failover leg.
    sup.on_socket_closed(
        "home",
        &h[1],
        None,
        "drop".into(),
        1_050 + STICKY_WINNER_HYSTERESIS_MS + 150,
    );
    let cmds = sup.take_commands();
    assert!(cmds.iter().any(|c| matches!(
        c,
        SupervisorCommand::CloseSocket { socket_id, .. } if socket_id == &upg[0]
    )));
    // Old upgrade socket is now fenced out!
    assert_eq!(
        sup.on_socket_connected(
            "home",
            &upg[0],
            Some(5),
            1_050 + STICKY_WINNER_HYSTERESIS_MS + 160
        ),
        SocketEventDisposition::StaleDropped
    );
    // Active socket count reflects only the single new failover leg (1), leaving room for peer-b (2+1 racer = 3 max).
    assert_eq!(sup.active_socket_count(), 1);
}

#[test]
fn r2_p1_4_deleted_direct_ip_and_relay_only_cancel_pending_direct_leg() {
    let mut sup = ConnectionSupervisor::with_default_config();
    let mut h = host("env-1");
    h.direct_addresses = vec![DirectAddressHint {
        address: "192.168.1.77".into(),
        port: 8443,
        route_kind: RouteKind::DirectLan,
        observed_at_ms: 1_000,
    }];
    sup.upsert_host(h).expect("seed");

    let legs = sup.request_connect("env-1", vec![], 1_000).expect("race");
    assert_eq!(legs.len(), 2);

    // Delete direct IP and switch to RelayOnly BEFORE taking commands.
    sup.update_direct_addresses("env-1", vec![], Some(RoutePreference::RelayOnly))
        .expect("switch relay only");
    let cmds = sup.take_commands();
    assert!(!cmds.iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { endpoint, .. } if endpoint.contains("192.168.1.77")
    )));
    assert_eq!(
        sup.on_socket_connected("env-1", &legs[0], Some(5), 1_050),
        SocketEventDisposition::StaleDropped
    );
    assert_eq!(
        sup.on_socket_connected("env-1", &legs[1], Some(50), 1_060),
        SocketEventDisposition::Applied
    );
    assert_eq!(sup.connection_status("env-1"), ConnectionStatus::Connected);
}

#[test]
fn r2_p1_5_resume_schedules_by_free_slot_role_and_never_evicts_focused_peer() {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.set_home_host(Some("home".into()));
    for id in ["home", "peer-b", "peer-c"] {
        sup.upsert_host(host(id)).expect("seed");
    }

    let h = sup.request_connect("home", vec![], 1_000).expect("home");
    sup.on_socket_connected("home", &h[0], Some(10), 1_050);
    let _ = sup.take_commands();

    // Backgrounded: both peer-b and peer-c request connect; peer-b is focused.
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 2_000);
    sup.focus_host(Some("peer-b".into()), 2_050);
    let _ = sup.request_connect("peer-b", vec![], 2_100).expect("b bg");
    let _ = sup.request_connect("peer-c", vec![], 2_110).expect("c bg");
    let _ = sup.take_commands();

    // On Active resume: ONLY focused peer-b is scheduled into the single free Direct slot; peer-c does NOT evict peer-b!
    sup.set_lifecycle_phase(AppLifecyclePhase::Active, 3_000);
    let cmds = sup.take_commands();
    let dialed: Vec<String> = cmds
        .iter()
        .filter_map(|c| match c {
            SupervisorCommand::DialSocket { environment_id, .. } => Some(environment_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(dialed, vec!["peer-b".to_owned()]);
    assert_eq!(
        sup.connection_status("peer-b"),
        ConnectionStatus::Connecting
    );
    assert_eq!(sup.connection_status("peer-c"), ConnectionStatus::Suspended);
}

#[test]
fn r2_p2_redacted_close_reasons_bounded_route_ids_and_ipv6_brackets() {
    let mut sup = ConnectionSupervisor::with_default_config();
    let mut h = host("env-v6");
    h.direct_addresses = vec![DirectAddressHint {
        address: "[2001:db8::1]".into(),
        port: 8443,
        route_kind: RouteKind::DirectLan,
        observed_at_ms: 1_000,
    }];
    sup.upsert_host(h).expect("seed v6");

    let ids = sup.request_connect("env-v6", vec![], 1_000).expect("dial");
    let cmds = sup.take_commands();
    assert!(cmds.iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { endpoint, .. } if endpoint == "[2001:db8::1]:8443"
    )));

    // Synthetic bearer-shaped close reason must be redacted to a fixed safe category.
    sup.on_socket_closed(
        "env-v6",
        &ids[0],
        None,
        "Bearer TOP_SECRET_TOKEN_XYZ".into(),
        1_100,
    );
    sup.on_socket_closed(
        "env-v6",
        &ids[1],
        None,
        "Bearer TOP_SECRET_TOKEN_XYZ".into(),
        1_110,
    );
    match sup.host_state("env-v6") {
        GovernorHostState::Backoff { last_error, .. } => {
            assert_eq!(last_error, "transport_closed");
            assert!(!last_error.contains("TOP_SECRET_TOKEN_XYZ"));
        }
        other => panic!("expected Backoff, got {other:?}"),
    }

    // Oversized explicit route_id is rejected at admission so default drain stays <= 64 KiB.
    let oversized = sup.request_connect(
        "env-v6",
        vec![RouteCandidate {
            route_id: "r".repeat(70_000),
            route_kind: RouteKind::DirectLan,
            endpoint: "192.168.1.1:8443".into(),
            rtt_estimate_ms: Some(5),
        }],
        2_000,
    );
    assert!(matches!(
        oversized,
        Err(SupervisorError::InvalidInput { .. })
    ));
}
