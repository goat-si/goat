//! Deterministic red-first regression tests for BlindSpot-Audit-3 R-P1-10, R-P1-11, and R-P1-12.

use crate::contracts::AppLifecyclePhase;

use super::{
    CatalogHostInput, ConnectionStatus, ConnectionSupervisor, DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS,
    DrainState, GovernorHostState, HostRole, KEEPALIVE_ACTIVE_INTERVAL_MS,
    KEEPALIVE_MOBILE_QUIET_INTERVAL_MS, KEEPALIVE_PONG_TIMEOUT_MS, MachineConnectionKind,
    PeerReachability, QUIET_RESUME_MS, RouteCandidate, RouteKind, RoutePreference,
    STICKY_WINNER_HYSTERESIS_MS, SocketEventDisposition, SocketEvictionReason,
    SubscriptionFreezeReason, SupervisorCommand, SupervisorConfig, SupervisorEvent,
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
fn r_p1_11_activity_clamps_last_activity_monotonically_and_never_evicts_direct_after_sleep() {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.set_home_host(Some("home".into()));
    sup.upsert_host(host("home")).expect("home");
    sup.upsert_host(host("peer-direct")).expect("peer");

    let home = sup.request_connect("home", vec![], 1_000).expect("home");
    sup.on_socket_connected("home", &home[0], Some(10), 1_050);

    let direct = sup
        .request_connect("peer-direct", vec![], 1_100)
        .expect("direct");
    sup.on_socket_connected("peer-direct", &direct[0], Some(20), 1_200);
    sup.focus_host(Some("peer-direct".into()), 1_250);
    let _ = sup.take_commands();

    // Advance activity to t=50_000.
    assert_eq!(
        sup.on_socket_activity("peer-direct", &direct[0], 50_000),
        SocketEventDisposition::Applied
    );

    // A lagging/stale timestamp (e.g. from sleep-paused clock) must NOT regress last_activity_at_ms
    // or pull the Direct idle close deadline backwards.
    assert_eq!(
        sup.on_socket_activity("peer-direct", &direct[0], 5_000),
        SocketEventDisposition::Applied
    );
    match sup.host_state("peer-direct") {
        GovernorHostState::Connected {
            last_activity_at_ms,
            ..
        } => {
            assert_eq!(
                last_activity_at_ms, 50_000,
                "last_activity_at_ms must clamp monotonically and never regress"
            );
        }
        other => panic!("expected Connected, got {other:?}"),
    }

    // Tick at 50_000 + 59_999 (well past 5_000 + 60_000 = 65_000, but before 50_000 + 60_000):
    // Direct socket must NOT be evicted as Idle.
    sup.tick(50_000 + DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS - 1);
    assert_eq!(
        sup.connection_status("peer-direct"),
        ConnectionStatus::Connected,
        "stale activity timestamp must not pull Direct idle timer backwards"
    );

    // Now simulate OS sleep: Background at 110_000, wake to Active at 700_000 (10m sleep).
    // Active re-arms Direct idle timer to 700_000 + 60_000 = 760_000.
    // A lagging pre-sleep activity timestamp (e.g. 111_000) arriving right after wake must NOT
    // regress the idle deadline to 171_000 and cause immediate Idle eviction at 701_000!
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 110_000);
    sup.set_lifecycle_phase(AppLifecyclePhase::Active, 700_000);
    let _ = sup.take_commands();
    assert_eq!(
        sup.on_socket_activity("peer-direct", &direct[0], 111_000),
        SocketEventDisposition::Applied
    );
    sup.tick(701_000);
    assert_eq!(
        sup.connection_status("peer-direct"),
        ConnectionStatus::Connected,
        "post-sleep lagged activity must not cause false Direct Idle eviction"
    );
    assert!(
        !sup.take_commands().iter().any(|c| matches!(
            c,
            SupervisorCommand::CloseSocket {
                environment_id,
                reason: SocketEvictionReason::Idle,
                ..
            } if environment_id == "peer-direct"
        )),
        "Direct socket must not receive Idle CloseSocket right after wake"
    );
}

#[test]
fn r_p1_10_resume_purges_pending_background_close_and_freeze_commands() {
    for resume_phase in [AppLifecyclePhase::Active, AppLifecyclePhase::Foregrounding] {
        let mut sup = ConnectionSupervisor::with_default_config();
        sup.set_home_host(Some("home".into()));
        sup.upsert_host(host("home")).expect("home");
        sup.upsert_host(host("peer-bg")).expect("peer");

        let home = sup.request_connect("home", vec![], 1_000).expect("home");
        sup.on_socket_connected("home", &home[0], Some(10), 1_050);
        // Leave peer-bg as a pending dial (dispatched, not yet connected).
        let _peer = sup.request_connect("peer-bg", vec![], 1_100).expect("peer");
        let _ = sup.take_commands();

        // Background queues CloseSocket { reason: Background } and FreezeSubscriptions { AppBackground }.
        sup.set_lifecycle_phase(AppLifecyclePhase::Background, 2_000);

        // Immediately resume BEFORE take_commands() drains the background commands!
        sup.set_lifecycle_phase(resume_phase, 2_050);
        let cmds = sup.take_commands();

        assert!(
            !cmds.iter().any(|c| matches!(
                c,
                SupervisorCommand::CloseSocket {
                    reason: SocketEvictionReason::Background,
                    ..
                }
            )),
            "stale Background CloseSocket must be purged on {resume_phase:?}: {cmds:?}"
        );
        assert!(
            !cmds.iter().any(|c| matches!(
                c,
                SupervisorCommand::FreezeSubscriptions {
                    reason: SubscriptionFreezeReason::AppBackground
                        | SubscriptionFreezeReason::AppResigning
                }
            )),
            "stale AppBackground/AppResigning FreezeSubscriptions must be purged on {resume_phase:?}: {cmds:?}"
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, SupervisorCommand::UnfreezeSubscriptions)),
            "resume to {resume_phase:?} must still emit UnfreezeSubscriptions: {cmds:?}"
        );
    }

    // HiddenTab freeze must NOT be purged by lifecycle Active transition while tab stays hidden.
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.set_tab_visible(false);
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 1_000);
    sup.set_lifecycle_phase(AppLifecyclePhase::Active, 1_100);
    let cmds = sup.take_commands();
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            SupervisorCommand::FreezeSubscriptions {
                reason: SubscriptionFreezeReason::HiddenTab
            }
        )),
        "HiddenTab freeze must remain intact when tab is still hidden: {cmds:?}"
    );
}

#[test]
fn r_p1_12_keepalive_ping_pong_timeout_closes_zombie_and_activity_clears_deadline() {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.upsert_host(host("home")).expect("home");
    let h = sup.request_connect("home", vec![], 1_000).expect("home");
    sup.on_socket_connected("home", &h[0], Some(15), 1_050);
    let _ = sup.take_commands();

    // 1. Healthy socket: ping sent at t = 1_050 + 45_000 = 46_050; pong/activity arrives before +10s.
    let ping_at = 1_050 + KEEPALIVE_MOBILE_QUIET_INTERVAL_MS;
    sup.tick(ping_at);
    assert_eq!(
        sup.take_commands(),
        vec![SupervisorCommand::SendKeepalivePing {
            environment_id: "home".into(),
            socket_id: h[0].clone(),
        }]
    );
    // Pong arrives at +9_999ms -> clears awaiting_pong_deadline_ms.
    assert_eq!(
        sup.on_socket_activity("home", &h[0], ping_at + 9_999),
        SocketEventDisposition::Applied
    );
    sup.tick(ping_at + 10_000);
    assert!(
        sup.take_commands().is_empty(),
        "activity before 10s deadline must prevent zombie timeout close"
    );
    assert_eq!(sup.connection_status("home"), ConnectionStatus::Connected);

    // 2. Zombie half-open socket: next ping sent after 45s silence; NO activity arrives for 10s.
    let ping2_at = (ping_at + 9_999) + KEEPALIVE_MOBILE_QUIET_INTERVAL_MS;
    sup.tick(ping2_at);
    assert_eq!(
        sup.take_commands(),
        vec![SupervisorCommand::SendKeepalivePing {
            environment_id: "home".into(),
            socket_id: h[0].clone(),
        }]
    );
    // 1ms before deadline: still connected.
    sup.tick(ping2_at + 9_999);
    assert!(sup.take_commands().is_empty());
    assert_eq!(sup.connection_status("home"), ConnectionStatus::Connected);

    // At +10_000ms: zombie detected -> emits CloseSocket { reason: KeepaliveTimeout } and
    // transitions out of Connected for reconnect.
    sup.tick(ping2_at + KEEPALIVE_PONG_TIMEOUT_MS);
    let cmds = sup.take_commands();
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            SupervisorCommand::CloseSocket {
                environment_id,
                socket_id,
                reason: SocketEvictionReason::KeepaliveTimeout,
            } if environment_id == "home" && socket_id == &h[0]
        )),
        "expired keepalive pong deadline must emit CloseSocket(KeepaliveTimeout): {cmds:?}"
    );
    let events = sup.drain_events(0).events;
    assert!(
        events.iter().any(|e| matches!(
            e,
            SupervisorEvent::SocketEvicted {
                environment_id,
                socket_id,
                reason: SocketEvictionReason::KeepaliveTimeout,
                ..
            } if environment_id == "home" && socket_id == &h[0]
        )),
        "expired keepalive pong deadline must emit SocketEvicted(KeepaliveTimeout): {events:?}"
    );
    assert_eq!(
        sup.connection_status("home"),
        ConnectionStatus::Reconnecting,
        "zombie close must enter Reconnecting backoff so host auto-recovers"
    );
    assert_eq!(sup.active_socket_count(), 0);
    // Late transport on_socket_closed for the already-evicted zombie socket is StaleDropped
    // (never double-increments backoff/circuit failures).
    assert_eq!(
        sup.on_socket_closed(
            "home",
            &h[0],
            Some(1000),
            "KeepaliveTimeout".into(),
            ping2_at + KEEPALIVE_PONG_TIMEOUT_MS + 10
        ),
        SocketEventDisposition::StaleDropped
    );
}

#[test]
fn r_p1_12_probe_socket_on_quiet_resume_arms_pong_timeout_and_short_interval_does_not_extend() {
    // 1. Quiet resume ProbeSocket arms 10s deadline; silence closes zombie.
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.upsert_host(host("home")).expect("home");
    let h = sup.request_connect("home", vec![], 1_000).expect("home");
    sup.on_socket_connected("home", &h[0], Some(15), 1_050);
    let _ = sup.take_commands();

    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 2_000);
    let _ = sup.take_commands();

    let resume_at = 2_000 + QUIET_RESUME_MS + 1_000;
    sup.set_lifecycle_phase(AppLifecyclePhase::Active, resume_at);
    let resume_cmds = sup.take_commands();
    assert!(
        resume_cmds.iter().any(|c| matches!(
            c,
            SupervisorCommand::ProbeSocket {
                environment_id,
                socket_id,
            } if environment_id == "home" && socket_id == &h[0]
        )),
        "quiet resume must emit ProbeSocket: {resume_cmds:?}"
    );

    // No pong within 10s -> zombie closed with KeepaliveTimeout.
    sup.tick(resume_at + KEEPALIVE_PONG_TIMEOUT_MS);
    let cmds = sup.take_commands();
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            SupervisorCommand::CloseSocket {
                environment_id,
                socket_id,
                reason: SocketEvictionReason::KeepaliveTimeout,
            } if environment_id == "home" && socket_id == &h[0]
        )),
        "unanswered ProbeSocket must expire after 10s and emit CloseSocket(KeepaliveTimeout): {cmds:?}"
    );

    // 2. Desktop/active 5s keepalive interval (< 10s pong timeout) must NOT push deadline out forever!
    let mut sup_fast = ConnectionSupervisor::new(SupervisorConfig {
        keepalive_interval_ms: KEEPALIVE_ACTIVE_INTERVAL_MS,
        ..SupervisorConfig::default()
    })
    .expect("valid config");
    sup_fast.upsert_host(host("home")).expect("home");
    let hf = sup_fast
        .request_connect("home", vec![], 1_000)
        .expect("home");
    sup_fast.on_socket_connected("home", &hf[0], Some(10), 1_000);
    let _ = sup_fast.take_commands();

    // First ping at t=6_000 -> arms deadline 16_000.
    sup_fast.tick(6_000);
    let _ = sup_fast.take_commands();
    // Second ping at t=11_000 -> must NOT reset deadline to 21_000.
    sup_fast.tick(11_000);
    let _ = sup_fast.take_commands();
    // At t=16_000 -> must expire with KeepaliveTimeout!
    sup_fast.tick(16_000);
    let fast_cmds = sup_fast.take_commands();
    assert!(
        fast_cmds.iter().any(|c| matches!(
            c,
            SupervisorCommand::CloseSocket {
                environment_id,
                socket_id,
                reason: SocketEvictionReason::KeepaliveTimeout,
            } if environment_id == "home" && socket_id == &hf[0]
        )),
        "second keepalive ping must not extend original pong deadline: {fast_cmds:?}"
    );

    // 3. Entering Background clears pre-sleep pong deadline so waking gives ProbeSocket a fresh 10s.
    let mut sup_bg = ConnectionSupervisor::with_default_config();
    sup_bg.upsert_host(host("home")).expect("home");
    let hb = sup_bg.request_connect("home", vec![], 1_000).expect("home");
    sup_bg.on_socket_connected("home", &hb[0], Some(10), 1_000);
    let _ = sup_bg.take_commands();

    // Ping armed at 46_000 (deadline 56_000), then app backgrounds at 47_000 and sleeps 2 minutes.
    sup_bg.tick(1_000 + KEEPALIVE_MOBILE_QUIET_INTERVAL_MS);
    let _ = sup_bg.take_commands();
    sup_bg.set_lifecycle_phase(AppLifecyclePhase::Background, 47_000);
    let _ = sup_bg.take_commands();

    // Resume at 167_000 emits ProbeSocket with fresh deadline 177_000 (NOT instant kill at 167_001!).
    sup_bg.set_lifecycle_phase(AppLifecyclePhase::Active, 167_000);
    let _ = sup_bg.take_commands();
    sup_bg.tick(167_001);
    assert_eq!(
        sup_bg.connection_status("home"),
        ConnectionStatus::Connected,
        "pre-background pong deadline must not instant-kill socket on wake before ProbeSocket window"
    );
    // Still expires cleanly at fresh 177_000 if ProbeSocket gets no reply.
    sup_bg.tick(167_000 + KEEPALIVE_PONG_TIMEOUT_MS);
    assert!(sup_bg.take_commands().iter().any(|c| matches!(
        c,
        SupervisorCommand::CloseSocket {
            environment_id,
            socket_id,
            reason: SocketEvictionReason::KeepaliveTimeout,
        } if environment_id == "home" && socket_id == &hb[0]
    )));

    // 4. Post-KeepaliveTimeout backoff automatically redials a fresh socket when retry_at_ms elapses.
    let retry_at = match sup_bg.host_state("home") {
        GovernorHostState::Backoff { retry_at_ms, .. } => retry_at_ms,
        other => panic!("expected Backoff after KeepaliveTimeout, got {other:?}"),
    };
    sup_bg.tick(retry_at);
    assert!(
        sup_bg.take_commands().iter().any(|c| matches!(
            c,
            SupervisorCommand::DialSocket { environment_id, .. } if environment_id == "home"
        )),
        "host must automatically redial after KeepaliveTimeout backoff expires"
    );

    // 5. Foregrounding -> Active must NOT extend ProbeSocket's awaiting_pong_deadline_ms.
    let mut sup_fg = ConnectionSupervisor::with_default_config();
    sup_fg.upsert_host(host("home")).expect("home");
    let hfg = sup_fg.request_connect("home", vec![], 1_000).expect("home");
    sup_fg.on_socket_connected("home", &hfg[0], Some(10), 1_050);
    let _ = sup_fg.take_commands();

    sup_fg.set_lifecycle_phase(AppLifecyclePhase::Background, 2_000);
    let _ = sup_fg.take_commands();
    let fg_at = 2_000 + QUIET_RESUME_MS + 1_000;
    sup_fg.set_lifecycle_phase(AppLifecyclePhase::Foregrounding, fg_at);
    let _ = sup_fg.take_commands();
    // Active arrives 3s later; deadline MUST remain fg_at + 10_000 (not fg_at + 13_000).
    sup_fg.set_lifecycle_phase(AppLifecyclePhase::Active, fg_at + 3_000);
    let _ = sup_fg.take_commands();
    sup_fg.tick(fg_at + KEEPALIVE_PONG_TIMEOUT_MS);
    assert!(
        sup_fg.take_commands().iter().any(|c| matches!(
            c,
            SupervisorCommand::CloseSocket {
                environment_id,
                socket_id,
                reason: SocketEvictionReason::KeepaliveTimeout,
            } if environment_id == "home" && socket_id == &hfg[0]
        )),
        "Foregrounding -> Active must not extend ProbeSocket pong deadline"
    );

    // 6. KeepaliveTimeout also cancels/closes an in-flight upgrade racer via absorb_effects.
    let mut sup_upg = ConnectionSupervisor::with_default_config();
    sup_upg.upsert_host(host("home")).expect("home");
    let h_rel = sup_upg
        .request_connect(
            "home",
            vec![RouteCandidate {
                route_id: "relay".into(),
                route_kind: RouteKind::PenRelay,
                endpoint: "wss://relay.goat.si".into(),
                rtt_estimate_ms: Some(40),
            }],
            1_000,
        )
        .expect("relay");
    sup_upg.on_socket_connected("home", &h_rel[0], Some(40), 1_050);
    let upg = sup_upg
        .request_connect(
            "home",
            vec![RouteCandidate {
                route_id: "lan".into(),
                route_kind: RouteKind::DirectLan,
                endpoint: "192.168.1.9:8443".into(),
                rtt_estimate_ms: Some(5),
            }],
            1_050 + STICKY_WINNER_HYSTERESIS_MS + 100,
        )
        .expect("upgrade");
    let _ = sup_upg.take_commands();

    let ping_at = 1_050 + KEEPALIVE_MOBILE_QUIET_INTERVAL_MS;
    sup_upg.tick(ping_at);
    let _ = sup_upg.take_commands();
    sup_upg.tick(ping_at + KEEPALIVE_PONG_TIMEOUT_MS);
    let upg_cmds = sup_upg.take_commands();
    assert!(
        upg_cmds.iter().any(|c| matches!(
            c,
            SupervisorCommand::CloseSocket {
                socket_id,
                reason: SocketEvictionReason::KeepaliveTimeout,
                ..
            } if socket_id == &h_rel[0]
        )),
        "KeepaliveTimeout must close active socket: {upg_cmds:?}"
    );
    assert!(
        upg_cmds.iter().any(|c| matches!(
            c,
            SupervisorCommand::CloseSocket {
                socket_id,
                reason: SocketEvictionReason::KeepaliveTimeout,
                ..
            } if socket_id == &upg[0]
        )),
        "KeepaliveTimeout must also close in-flight upgrade racer via absorb_effects: {upg_cmds:?}"
    );
    assert_eq!(sup_upg.active_socket_count(), 0);
}
