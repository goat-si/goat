//! Deterministic zero-sleep tests for ConnectionGovernor, OPT-4, OPT-8, route racing,
//! sticky winner hysteresis, fast failover, 1:1 socket_id fencing, and circuit breaker.

use crate::contracts::{AppLifecyclePhase, ClientSurface};

use super::{
    CatalogHostInput, ConnectionStatus, ConnectionSupervisor, DIRECT_HEAD_START_MS,
    DIRECT_SOCKET_BACKGROUND_CLOSE_MS, DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS,
    DIRECT_SOCKET_SWITCH_GRACE_MS, DirectAddressHint, DrainState, GovernorHostState, HostRole,
    KEEPALIVE_MOBILE_QUIET_INTERVAL_MS, MOBILE_RESUME_SETTLE_MS, MachineConnectionKind,
    NetworkConnectivity, PEN_OVER_CAP_BACKOFF_MS, PEN_OVER_CAP_CLOSE_CODE, PeerReachability,
    RouteCandidate, RouteKind, RoutePreference, STICKY_WINNER_HYSTERESIS_MS,
    SocketEventDisposition, SocketEvictionReason, SubscriptionFreezeReason, SupervisorCommand,
    SupervisorConfig, SupervisorEvent,
};

fn seed_host(sup: &mut ConnectionSupervisor, id: &str, with_direct: bool) {
    let direct_addresses = if with_direct {
        vec![DirectAddressHint {
            address: "192.168.1.25".into(),
            port: 8443,
            route_kind: RouteKind::DirectLan,
            observed_at_ms: 1_000,
        }]
    } else {
        vec![]
    };
    sup.upsert_host(CatalogHostInput {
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
        direct_addresses,
        last_seen_ms: Some(1_000),
    })
    .expect("upsert host");
}

#[test]
fn opt4_zero_background_redials_and_quiet_keepalive_piggybacking() {
    let mut sup = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup, "home", false);

    // 1. Backgrounded app must emit ZERO dial commands on connect, drop, or timer ticks.
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 1_000);
    let _ = sup.take_commands();

    let dialed = sup
        .request_connect("home", vec![], 1_100)
        .expect("connect request");
    assert!(dialed.is_empty());
    assert!(sup.take_commands().is_empty());
    assert_eq!(sup.connection_status("home"), ConnectionStatus::Suspended);

    // Even advancing clocks by hours in Background produces 0 dial commands.
    sup.tick(500_000);
    assert!(sup.take_commands().is_empty());
    assert!(sup.stats().background_redials_suppressed >= 1);

    // 2. Returning to Active resumes the suspended desired host immediately.
    sup.set_lifecycle_phase(AppLifecyclePhase::Active, 501_000);
    let cmds = sup.take_commands();
    let dial_socket_id = cmds
        .iter()
        .find_map(|cmd| match cmd {
            SupervisorCommand::DialSocket { socket_id, .. } => Some(socket_id.clone()),
            _ => None,
        })
        .expect("resumed dial command");

    assert_eq!(
        sup.on_socket_connected("home", &dial_socket_id, Some(25), 501_100),
        SocketEventDisposition::Applied
    );
    let _ = sup.take_commands();

    // 3. OPT-4 quiet keepalive: traffic inside the 45s interval suppresses pings completely.
    sup.on_socket_activity("home", &dial_socket_id, 520_000);
    sup.tick(540_000);
    assert!(sup.take_commands().is_empty());
    assert_eq!(sup.stats().keepalive_pings_sent, 0);
    assert_eq!(sup.stats().keepalive_pings_skipped, 1);

    // Silence >= 45s sends exactly one keepalive ping per interval.
    sup.tick(520_000 + KEEPALIVE_MOBILE_QUIET_INTERVAL_MS);
    let ping_cmds = sup.take_commands();
    assert_eq!(
        ping_cmds,
        vec![SupervisorCommand::SendKeepalivePing {
            environment_id: "home".into(),
            socket_id: dial_socket_id.clone(),
        }]
    );
    assert_eq!(sup.stats().keepalive_pings_sent, 1);

    // Socket drop in Background suspends with 0 redials.
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 600_000);
    let _ = sup.take_commands();
    assert_eq!(
        sup.on_socket_closed("home", &dial_socket_id, None, "os killed".into(), 601_000),
        SocketEventDisposition::Applied
    );
    assert!(sup.take_commands().is_empty());
    assert_eq!(sup.connection_status("home"), ConnectionStatus::Suspended);
}

#[test]
fn opt8_hidden_tab_and_background_surface_subscription_freeze_parity() {
    let mut sup = ConnectionSupervisor::with_default_config();
    assert!(!sup.subscriptions_frozen());

    // Hiding the tab freezes subscriptions once.
    sup.set_tab_visible(false);
    assert!(sup.subscriptions_frozen());
    let cmds = sup.take_commands();
    assert_eq!(
        cmds,
        vec![SupervisorCommand::FreezeSubscriptions {
            reason: SubscriptionFreezeReason::HiddenTab
        }]
    );

    // Transitioning to Background while already frozen emits zero duplicate freeze commands.
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 2_000);
    assert!(sup.take_commands().is_empty());
    assert!(sup.subscriptions_frozen());

    // Returning to Active while tab is STILL hidden stays frozen.
    sup.set_lifecycle_phase(AppLifecyclePhase::Active, 3_000);
    assert!(sup.subscriptions_frozen());
    assert!(sup.take_commands().is_empty());

    // Making tab visible again unfreezes cleanly once.
    sup.set_tab_visible(true);
    assert!(!sup.subscriptions_frozen());
    assert_eq!(
        sup.take_commands(),
        vec![SupervisorCommand::UnfreezeSubscriptions]
    );

    // Background client surface also freezes subscriptions.
    sup.set_client_surface(ClientSurface::Background, 4_000);
    assert!(sup.subscriptions_frozen());
    assert_eq!(
        sup.take_commands(),
        vec![SupervisorCommand::FreezeSubscriptions {
            reason: SubscriptionFreezeReason::BackgroundSurface
        }]
    );
}

#[test]
fn route_racing_sticky_hysteresis_fast_failover_and_socket_id_fencing() {
    let mut sup = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup, "env-1", true);

    let candidates = vec![
        RouteCandidate {
            route_id: "lan-1".into(),
            route_kind: RouteKind::DirectLan,
            endpoint: "192.168.1.25:8443".into(),
            rtt_estimate_ms: Some(12),
        },
        RouteCandidate {
            route_id: "relay-1".into(),
            route_kind: RouteKind::PenRelay,
            endpoint: "wss://relay.goat.si".into(),
            rtt_estimate_ms: Some(80),
        },
    ];

    let sock_ids = sup
        .request_connect("env-1", candidates.clone(), 1_000)
        .expect("start race");
    assert_eq!(sock_ids.len(), 2);
    let cmds = sup.take_commands();

    // Direct leg starts at 0ms; relay leg gets DIRECT_HEAD_START_MS head start.
    match (&cmds[0], &cmds[1]) {
        (
            SupervisorCommand::DialSocket {
                route_kind: RouteKind::DirectLan,
                delay_ms: 0,
                ..
            },
            SupervisorCommand::DialSocket {
                route_kind: RouteKind::PenRelay,
                delay_ms,
                ..
            },
        ) => assert_eq!(*delay_ms, DIRECT_HEAD_START_MS),
        other => panic!("unexpected race dial commands: {other:?}"),
    }

    let direct_sock = sock_ids[0].clone();
    let relay_sock = sock_ids[1].clone();

    // Relay answers first -> wins race and fences out direct loser.
    assert_eq!(
        sup.on_socket_connected("env-1", &relay_sock, Some(75), 1_200),
        SocketEventDisposition::Applied
    );
    let close_cmds = sup.take_commands();
    assert_eq!(
        close_cmds,
        vec![SupervisorCommand::CloseSocket {
            environment_id: "env-1".into(),
            socket_id: direct_sock.clone(),
            reason: SocketEvictionReason::RaceLost,
        }]
    );

    // Late/stale events from the fenced-out loser socket are deterministically dropped!
    assert_eq!(
        sup.on_socket_connected("env-1", &direct_sock, Some(5), 1_250),
        SocketEventDisposition::StaleDropped
    );
    assert_eq!(
        sup.on_socket_activity("env-1", &direct_sock, 1_260),
        SocketEventDisposition::StaleDropped
    );
    assert_eq!(
        sup.on_socket_closed("env-1", &direct_sock, None, "late close".into(), 1_270),
        SocketEventDisposition::StaleDropped
    );
    assert_eq!(sup.stats().stale_socket_events_dropped, 3);
    assert_eq!(sup.connection_status("env-1"), ConnectionStatus::Connected);

    // Sticky hysteresis: inside STICKY_WINNER_HYSTERESIS_MS, a new direct candidate is rejected to prevent flapping.
    let probe_ids = sup
        .request_connect("env-1", vec![candidates[0].clone()], 5_000)
        .expect("probe inside hysteresis");
    let _ = sup.take_commands();
    assert_eq!(
        sup.on_socket_connected("env-1", &probe_ids[0], Some(10), 5_100),
        SocketEventDisposition::Applied
    );
    assert!(sup.take_commands().iter().any(|cmd| matches!(
        cmd,
        SupervisorCommand::CloseSocket {
            socket_id,
            reason: SocketEvictionReason::RaceLost,
            ..
        } if socket_id == &probe_ids[0]
    )));

    // After STICKY_WINNER_HYSTERESIS_MS, strictly better DirectLan upgrades and closes old relay socket.
    let upgrade_at = 1_200 + STICKY_WINNER_HYSTERESIS_MS + 100;
    let upgrade_ids = sup
        .request_connect("env-1", vec![candidates[0].clone()], upgrade_at)
        .expect("upgrade after hysteresis");
    let _ = sup.take_commands();
    assert_eq!(
        sup.on_socket_connected("env-1", &upgrade_ids[0], Some(10), upgrade_at + 50),
        SocketEventDisposition::Applied
    );
    assert!(sup.take_commands().iter().any(|cmd| matches!(
        cmd,
        SupervisorCommand::CloseSocket {
            socket_id,
            reason: SocketEvictionReason::RaceLost,
            ..
        } if socket_id == &relay_sock
    )));

    // Re-register both candidates, then drop active DirectLan -> immediate fast failover to PenRelay!
    let _ = sup.update_direct_addresses("env-1", vec![], None);
    let active_direct = upgrade_ids[0].clone();
    // Register both routes again on router via catalog + candidates, then drop active.
    let mut sup_failover = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup_failover, "env-f", true);
    let ids = sup_failover
        .request_connect("env-f", candidates, 1_000)
        .expect("race");
    let _ = sup_failover.take_commands();
    assert_eq!(
        sup_failover.on_socket_connected("env-f", &ids[0], Some(10), 1_050),
        SocketEventDisposition::Applied
    );
    let _ = sup_failover.take_commands();
    assert_eq!(
        sup_failover.on_socket_closed("env-f", &ids[0], None, "lan drop".into(), 2_000),
        SocketEventDisposition::Applied
    );
    let failover_cmds = sup_failover.take_commands();
    assert_eq!(sup_failover.stats().failovers_triggered, 1);
    assert!(failover_cmds.iter().any(|cmd| matches!(
        cmd,
        SupervisorCommand::DialSocket {
            route_id,
            route_kind: RouteKind::PenRelay,
            delay_ms: 0,
            ..
        } if route_id == "relay-1"
    )));
    assert!(!active_direct.is_empty());
}

#[test]
fn socket_cap_eviction_direct_timers_and_background_settle() {
    let mut sup = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup, "home", false);
    seed_host(&mut sup, "peer-a", false);
    seed_host(&mut sup, "peer-b", false);
    sup.set_home_host(Some("home".into()));

    let home_ids = sup.request_connect("home", vec![], 1_000).expect("home");
    sup.on_socket_connected("home", &home_ids[0], Some(20), 1_100);
    let peer_a_ids = sup
        .request_connect("peer-a", vec![], 1_200)
        .expect("peer-a");
    sup.on_socket_connected("peer-a", &peer_a_ids[0], Some(30), 1_300);
    assert_eq!(sup.active_socket_count(), 2);
    let _ = sup.take_commands();

    // Opening peer-b evicts peer-a to preserve MAX_ACTIVE_MOBILE_SOCKETS == 2.
    let peer_b_ids = sup
        .request_connect("peer-b", vec![], 1_400)
        .expect("peer-b");
    let cmds = sup.take_commands();
    assert!(cmds.iter().any(|cmd| matches!(
        cmd,
        SupervisorCommand::CloseSocket {
            environment_id,
            socket_id,
            reason: SocketEvictionReason::Replaced,
        } if environment_id == "peer-a" && socket_id == &peer_a_ids[0]
    )));
    sup.on_socket_connected("peer-b", &peer_b_ids[0], Some(30), 1_500);
    assert_eq!(sup.active_socket_count(), 2);

    // Switching focus away from peer-b schedules 15s switch-grace close.
    sup.focus_host(Some("home".into()), 2_000);
    sup.tick(2_000 + DIRECT_SOCKET_SWITCH_GRACE_MS - 1);
    assert_eq!(sup.active_socket_count(), 2);
    sup.tick(2_000 + DIRECT_SOCKET_SWITCH_GRACE_MS);
    assert_eq!(sup.active_socket_count(), 1);
    assert!(sup.take_commands().iter().any(|cmd| matches!(
        cmd,
        SupervisorCommand::CloseSocket {
            environment_id,
            reason: SocketEvictionReason::SwitchGrace,
            ..
        } if environment_id == "peer-b"
    )));

    // Reconnect peer-b and verify relay 60s idle expiry with strictly monotonic timestamps.
    sup.focus_host(Some("peer-b".into()), 20_000);
    let b2 = sup.request_connect("peer-b", vec![], 20_000).expect("b2");
    sup.on_socket_connected("peer-b", &b2[0], Some(30), 20_100);
    let _ = sup.take_commands();

    sup.tick(20_100 + DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS - 1);
    assert_eq!(sup.active_socket_count(), 2);
    sup.tick(20_100 + DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS);
    assert_eq!(sup.active_socket_count(), 1);
    assert!(sup.take_commands().iter().any(|cmd| matches!(
        cmd,
        SupervisorCommand::CloseSocket {
            environment_id,
            reason: SocketEvictionReason::Idle,
            ..
        } if environment_id == "peer-b"
    )));

    // Reconnect peer-b and verify background close 30s + 3s resume settle confirmation.
    let b3 = sup.request_connect("peer-b", vec![], 90_000).expect("b3");
    sup.on_socket_connected("peer-b", &b3[0], Some(30), 90_100);
    let _ = sup.take_commands();

    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 100_000);
    sup.tick(100_000 + DIRECT_SOCKET_BACKGROUND_CLOSE_MS);
    assert_eq!(sup.active_socket_count(), 2); // still confirming settle window
    sup.tick(100_000 + DIRECT_SOCKET_BACKGROUND_CLOSE_MS + MOBILE_RESUME_SETTLE_MS);
    assert_eq!(sup.active_socket_count(), 1);
}

#[test]
fn circuit_breaker_over_cap_and_revocation_semantics() {
    let config = SupervisorConfig {
        circuit_failure_threshold: 2,
        circuit_cooldown_ms: 10_000,
        ..SupervisorConfig::default()
    };
    let mut sup = ConnectionSupervisor::new(config).expect("valid config");
    seed_host(&mut sup, "env-cb", false);

    // Failure 1 -> Backoff.
    let s1 = sup
        .request_connect("env-cb", vec![], 1_000)
        .expect("dial 1");
    let _ = sup.take_commands();
    sup.on_socket_closed("env-cb", &s1[0], None, "timeout".into(), 1_500);
    let retry_at = match sup.host_state("env-cb") {
        GovernorHostState::Backoff { retry_at_ms, .. } => retry_at_ms,
        other => panic!("expected Backoff, got {other:?}"),
    };

    // Failure 2 -> CircuitOpen.
    sup.tick(retry_at);
    let s2_id = sup
        .take_commands()
        .into_iter()
        .find_map(|c| match c {
            SupervisorCommand::DialSocket { socket_id, .. } => Some(socket_id),
            _ => None,
        })
        .expect("retry dial");
    sup.on_socket_closed("env-cb", &s2_id, None, "refused".into(), retry_at + 100);
    let cooldown_until = match sup.host_state("env-cb") {
        GovernorHostState::CircuitOpen {
            cooldown_until_ms,
            consecutive_failures,
            ..
        } => {
            assert_eq!(consecutive_failures, 2);
            cooldown_until_ms
        }
        other => panic!("expected CircuitOpen, got {other:?}"),
    };
    assert_eq!(sup.stats().circuit_opens, 1);

    // Before cooldown expires: 0 dial commands.
    sup.tick(cooldown_until - 1);
    assert!(sup.take_commands().is_empty());

    // At cooldown expiry: half-open probe fires.
    sup.tick(cooldown_until);
    assert!(sup.take_commands().iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { environment_id, .. } if environment_id == "env-cb"
    )));

    // Over-cap close code 4430 enforces >= 60s backoff on a fresh host.
    seed_host(&mut sup, "env-cap", false);
    let cap_ids = sup
        .request_connect("env-cap", vec![], 50_000)
        .expect("dial cap");
    let _ = sup.take_commands();
    sup.on_socket_closed(
        "env-cap",
        &cap_ids[0],
        Some(PEN_OVER_CAP_CLOSE_CODE),
        "ERR_PEN_OVER_CAP".into(),
        50_100,
    );
    match sup.host_state("env-cap") {
        GovernorHostState::Backoff { retry_at_ms, .. } => {
            assert!(retry_at_ms >= 50_100 + PEN_OVER_CAP_BACKOFF_MS);
        }
        other => panic!("expected over-cap Backoff, got {other:?}"),
    }

    // Revoked host never redials, even on network path change or explicit connect.
    sup.revoke_host("env-cb").expect("revoke");
    assert_eq!(sup.connection_status("env-cb"), ConnectionStatus::Revoked);
    let _ = sup.take_commands();
    sup.set_network_connectivity(NetworkConnectivity::Offline, 60_000);
    sup.set_network_connectivity(NetworkConnectivity::Online, 61_000);
    assert!(sup.take_commands().is_empty());
    let revoked_dial = sup
        .request_connect("env-cb", vec![], 62_000)
        .expect("connect revoked");
    assert!(revoked_dial.is_empty());

    // Drain events captures monotonic revisions cleanly.
    let batch = sup.drain_events(0);
    assert!(!batch.events.is_empty());
    assert!(batch.events.iter().any(|e| matches!(
        e,
        SupervisorEvent::HostStateChanged {
            environment_id,
            status: ConnectionStatus::Revoked,
            ..
        } if environment_id == "env-cb"
    )));
}

#[test]
fn circuit_breaker_escalates_with_jitter_and_resets_on_recovery() {
    let config = SupervisorConfig {
        circuit_failure_threshold: 2,
        circuit_cooldown_ms: 10_000,
        rng_seed: 0x1234_5678_9ABC_DEF0,
        ..SupervisorConfig::default()
    };
    let mut sup = ConnectionSupervisor::new(config).expect("valid config");
    seed_host(&mut sup, "env-offline", false);

    // Failure 1 -> Backoff.
    let s1 = sup
        .request_connect("env-offline", vec![], 1_000)
        .expect("dial 1");
    let _ = sup.take_commands();
    sup.on_socket_closed("env-offline", &s1[0], None, "timeout".into(), 1_500);
    let retry_1 = match sup.host_state("env-offline") {
        GovernorHostState::Backoff { retry_at_ms, .. } => retry_at_ms,
        other => panic!("expected Backoff, got {other:?}"),
    };

    // Failure 2 -> CircuitOpen trip #1: [10_000, 12_500] ms.
    sup.tick(retry_1);
    let d2 = sup
        .take_commands()
        .into_iter()
        .find_map(|c| match c {
            SupervisorCommand::DialSocket { socket_id, .. } => Some(socket_id),
            _ => None,
        })
        .expect("dial 2");
    let t2 = retry_1 + 100;
    sup.on_socket_closed("env-offline", &d2, None, "offline".into(), t2);
    let cooldown_1 = match sup.host_state("env-offline") {
        GovernorHostState::CircuitOpen {
            cooldown_until_ms, ..
        } => cooldown_until_ms - t2,
        other => panic!("expected CircuitOpen #1, got {other:?}"),
    };
    assert!(
        (10_000..=12_500).contains(&cooldown_1),
        "trip #1 cooldown should be in [10_000, 12_500], got {cooldown_1}"
    );

    // Failure 3 -> CircuitOpen trip #2: escalated 2x [20_000, 25_000] ms.
    let wake_2 = t2 + cooldown_1;
    sup.tick(wake_2);
    let d3 = sup
        .take_commands()
        .into_iter()
        .find_map(|c| match c {
            SupervisorCommand::DialSocket { socket_id, .. } => Some(socket_id),
            _ => None,
        })
        .expect("dial 3");
    let t3 = wake_2 + 100;
    sup.on_socket_closed("env-offline", &d3, None, "offline".into(), t3);
    let cooldown_2 = match sup.host_state("env-offline") {
        GovernorHostState::CircuitOpen {
            cooldown_until_ms, ..
        } => cooldown_until_ms - t3,
        other => panic!("expected CircuitOpen #2, got {other:?}"),
    };
    assert!(
        (20_000..=25_000).contains(&cooldown_2),
        "trip #2 cooldown should escalate to [20_000, 25_000], got {cooldown_2}"
    );

    // Failure 4 -> CircuitOpen trip #3: capped at 4x [40_000, 50_000] ms.
    let wake_3 = t3 + cooldown_2;
    sup.tick(wake_3);
    let d4 = sup
        .take_commands()
        .into_iter()
        .find_map(|c| match c {
            SupervisorCommand::DialSocket { socket_id, .. } => Some(socket_id),
            _ => None,
        })
        .expect("dial 4");
    let t4 = wake_3 + 100;
    sup.on_socket_closed("env-offline", &d4, None, "offline".into(), t4);
    let cooldown_3 = match sup.host_state("env-offline") {
        GovernorHostState::CircuitOpen {
            cooldown_until_ms, ..
        } => cooldown_until_ms - t4,
        other => panic!("expected CircuitOpen #3, got {other:?}"),
    };
    assert!(
        (40_000..=50_000).contains(&cooldown_3),
        "trip #3 cooldown should escalate to [40_000, 50_000], got {cooldown_3}"
    );

    // Failure 5 -> CircuitOpen trip #4: stays bounded at 4x [40_000, 50_000] ms.
    let wake_4 = t4 + cooldown_3;
    sup.tick(wake_4);
    let d5 = sup
        .take_commands()
        .into_iter()
        .find_map(|c| match c {
            SupervisorCommand::DialSocket { socket_id, .. } => Some(socket_id),
            _ => None,
        })
        .expect("dial 5");
    let t5 = wake_4 + 100;
    sup.on_socket_closed("env-offline", &d5, None, "offline".into(), t5);
    let cooldown_4 = match sup.host_state("env-offline") {
        GovernorHostState::CircuitOpen {
            cooldown_until_ms, ..
        } => cooldown_until_ms - t5,
        other => panic!("expected CircuitOpen #4, got {other:?}"),
    };
    assert!(
        (40_000..=50_000).contains(&cooldown_4),
        "trip #4 cooldown should stay bounded in [40_000, 50_000], got {cooldown_4}"
    );

    // Network path change immediately clears circuit escalation and dials.
    sup.on_network_path_changed(t5 + 1_000);
    let recovery_dials = sup.take_commands();
    assert!(
        recovery_dials.iter().any(|c| matches!(
            c,
            SupervisorCommand::DialSocket { environment_id, .. } if environment_id == "env-offline"
        )),
        "network recovery must immediately redial an offline host"
    );
}
