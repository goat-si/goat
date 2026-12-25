//! Link health and recovery through the handle: what an app relies on.

use super::*;

const HOST: &str = "h1";

fn host(id: &str) -> FfiSupervisorHostInput {
    FfiSupervisorHostInput {
        environment_id: id.into(),
        display_name: id.into(),
        role: FfiSupervisorHostRole::Linked,
        connection_kind: FfiSupervisorConnectionKind::Pen,
        is_hub: false,
        enabled: true,
        reachability: FfiSupervisorPeerReachability::Reachable,
        server_version: None,
        drain_state: FfiSupervisorDrainState::Active,
        route_preference: FfiSupervisorRoutePreference::Auto,
        direct_addresses: vec![],
        last_seen_ms: None,
    }
}

fn relay() -> FfiSupervisorRouteCandidate {
    FfiSupervisorRouteCandidate {
        route_id: "relay".into(),
        route_kind: FfiSupervisorRouteKind::PenRelay,
        endpoint: "wss://relay".into(),
        rtt_estimate_ms: Some(40),
    }
}

/// A handle with one connected socket.
fn connected(now_ms: u64) -> (std::sync::Arc<SupervisorHandle>, String) {
    let handle = SupervisorHandle::new();
    handle.upsert_host(host(HOST)).expect("host");
    let sockets = handle
        .request_connect(HOST.into(), vec![relay()], now_ms)
        .expect("connect");
    let socket = sockets.first().expect("a dial").clone();
    handle
        .on_socket_connected(HOST.into(), socket.clone(), Some(40), now_ms)
        .expect("connected");
    handle.take_commands().expect("commands");
    (handle, socket)
}

fn phase(handle: &SupervisorHandle, now_ms: u64) -> FfiLinkPhase {
    handle
        .link_health(HOST.into(), now_ms)
        .expect("health")
        .phase
}

fn closes(handle: &SupervisorHandle) -> bool {
    handle
        .take_commands()
        .expect("commands")
        .iter()
        .any(|c| matches!(c, FfiSupervisorCommand::CloseSocket { .. }))
}

#[test]
fn a_dead_socket_ends_three_and_a_half_seconds_after_a_path_change_and_a_frame_does_not_save_it() {
    let (handle, socket) = connected(1_000);
    let report = handle.on_network_path_change(10_000).expect("path change");
    assert_eq!(report.sockets_probed, 1);
    assert_eq!(phase(&handle, 10_000), FfiLinkPhase::Probing);
    // A frame that waited in a local buffer when the path died.
    handle
        .on_socket_activity(HOST.into(), socket.clone(), 10_005)
        .expect("frame");
    assert_eq!(phase(&handle, 10_005), FfiLinkPhase::Probing);
    let deadline = handle.next_deadline_ms(10_005).expect("read").expect("due");
    assert_eq!(deadline, 13_505);
    handle
        .on_inbound_progress(HOST.into(), socket, deadline - 10_005, false, deadline)
        .expect("progress");
    handle.tick(deadline).expect("tick");
    assert!(closes(&handle));
    assert_eq!(phase(&handle, deadline), FfiLinkPhase::Reconnecting);
}

#[test]
fn an_answer_ends_the_check_and_a_busy_upload_gets_thirty_seconds() {
    let (handle, socket) = connected(1_000);
    handle.on_foreground_wake(10_000).expect("wake");
    for now_ms in [13_500, 20_000, 39_999] {
        handle
            .on_inbound_progress(HOST.into(), socket.clone(), now_ms - 10_000, true, now_ms)
            .expect("progress");
        handle.tick(now_ms).expect("tick");
        assert!(!closes(&handle), "the upload goes on at {now_ms}");
    }
    handle
        .on_keepalive_pong(HOST.into(), socket, 39_999)
        .expect("pong");
    assert_eq!(phase(&handle, 39_999), FfiLinkPhase::Connected);
    assert!(
        !handle
            .link_health(HOST.into(), 39_999)
            .expect("health")
            .show_slow_notice
    );
}

/// Android answers the core's own ping with an activity at the time of the tick, and waits by itself.
#[test]
fn activity_in_the_millisecond_of_a_routine_ping_ends_its_wait() {
    let (handle, socket) = connected(1_000);
    let ping_at = handle.next_deadline_ms(1_000).expect("read").expect("due");
    handle.tick(ping_at).expect("tick");
    handle
        .on_socket_activity(HOST.into(), socket, ping_at)
        .expect("activity");
    handle.take_commands().expect("commands");
    handle.tick(ping_at + 10_000).expect("tick");
    assert!(!closes(&handle));
}

#[test]
fn an_app_that_dials_itself_gets_the_floor_of_the_data_cap() {
    let handle = SupervisorHandle::new();
    handle.upsert_host(host(HOST)).expect("host");
    let report = |socket: &str, observation, now_ms| {
        handle
            .report_link_observation(HOST.into(), socket.into(), observation, now_ms)
            .expect("report")
    };
    report("s1", FfiLinkObservation::Connecting, 1_000);
    let up = FfiLinkObservation::Connected {
        route_kind: FfiSupervisorRouteKind::PenRelay,
        rtt_ms: Some(50),
    };
    assert_eq!(report("s1", up, 1_100).phase, FfiLinkPhase::Connected);
    let capped = FfiLinkObservation::Closed {
        close_code: Some(4430),
        retry_at_ms: Some(3_000),
    };
    let health = report("s1", capped, 2_000);
    assert_eq!(health.phase, FfiLinkPhase::Reconnecting);
    assert_eq!(health.dial_blocked_until_ms, Some(62_000));
    handle.on_network_path_change(5_000).expect("path change");
    handle.on_foreground_wake(6_000).expect("wake");
    let health = handle.link_health(HOST.into(), 6_000).expect("health");
    assert_eq!(
        health.dial_blocked_until_ms,
        Some(62_000),
        "nothing lifts it"
    );
    assert!(
        handle.take_commands().expect("commands").is_empty(),
        "it starts nothing"
    );
    let other = FfiLinkObservation::Closed {
        close_code: Some(4429),
        retry_at_ms: None,
    };
    let open = handle.link_health(HOST.into(), 62_000).expect("health");
    assert_eq!(open.dial_blocked_until_ms, None);
    assert_eq!(report("s1", other, 63_000).dial_blocked_until_ms, None);
}

#[test]
fn unknown_hosts_and_sockets_change_nothing() {
    let (handle, _) = connected(1_000);
    let missing = Err(FfiSupervisorError::MachineNotFound {
        environment_id: "x".into(),
    });
    assert_eq!(handle.link_health("x".into(), 1).map(|_| ()), missing);
    assert_eq!(handle.set_host_syncing("x".into(), true, 1), missing);
    assert_eq!(
        handle.on_keepalive_pong(HOST.into(), "old".into(), 2_000),
        Ok(FfiSupervisorSocketEventDisposition::StaleDropped)
    );
    assert_eq!(handle.all_link_health(2_000).expect("all").len(), 1);
}
