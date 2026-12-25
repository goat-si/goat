//! Link health, observations of an app that dials on its own, and the timer of `next_deadline_ms`.

use crate::contracts::AppLifecyclePhase;

use super::tests_link_recovery::{connected, host};
use super::{
    ConnectionSupervisor, DrainState, GovernorHostState, HubCandidate, HubHealth, LinkHealth,
    LinkObservation, LinkPhase, NetworkConnectivity, PEN_OVER_CAP_BACKOFF_MS, PeerReachability,
    RouteCandidate, RouteKind, RoutePreference, RttEstimator, SocketEvictionReason,
    SupervisorCommand, SupervisorConfig, SupervisorError,
};

fn health(sup: &ConnectionSupervisor, id: &str, now: u64) -> LinkHealth {
    sup.link_health(id, now).expect("host in the catalog")
}

fn report(
    sup: &mut ConnectionSupervisor,
    socket: &str,
    o: LinkObservation,
    now: u64,
) -> LinkHealth {
    sup.report_link_observation("home", socket, o, now)
        .expect("host in the catalog")
}

fn up(rtt_ms: Option<u64>) -> LinkObservation {
    LinkObservation::Connected {
        route_kind: RouteKind::PenRelay,
        rtt_ms,
    }
}

fn closed(code: Option<u16>, retry_at_ms: Option<u64>) -> LinkObservation {
    LinkObservation::Closed {
        close_code: code,
        retry_at_ms,
    }
}

/// An app as on iOS: the host is in the catalog, its sockets are not registered.
fn unregistered() -> ConnectionSupervisor {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.upsert_host(host("home")).expect("host");
    sup
}

#[test]
fn the_smoothed_round_trip_is_the_one_of_the_web_client() {
    let mut rtt = RttEstimator::default();
    rtt.record(100, 0);
    assert_eq!(rtt.smoothed_ms(), Some(100));
    rtt.record(900, 0);
    assert_eq!(rtt.smoothed_ms(), Some(200), "0.875 x 100 + 0.125 x 900");
    assert_eq!(rtt.last_ms(), Some(900));
}

#[test]
fn a_link_counts_as_slow_after_three_samples_and_until_it_is_clearly_better() {
    let mut rtt = RttEstimator::default();
    rtt.record(1_500, 1);
    rtt.record(1_500, 2);
    assert_eq!(rtt.degraded_since_ms(), None);
    rtt.record(1_500, 3);
    assert_eq!(rtt.degraded_since_ms(), Some(3));
    let mut now = 3;
    while rtt.smoothed_ms() >= Some(800) {
        assert_eq!(
            rtt.degraded_since_ms(),
            Some(3),
            "at {:?}",
            rtt.smoothed_ms()
        );
        now += 1;
        rtt.record(100, now);
    }
    assert_eq!(rtt.degraded_since_ms(), None);
}

#[test]
fn a_governed_host_goes_through_its_phases() {
    let (mut sup, socket) = connected(1_000);
    let h = health(&sup, "home", 3_000);
    assert_eq!((h.phase, h.phase_elapsed_ms), (LinkPhase::Connected, 2_000));
    assert_eq!(h.route_kind, Some(RouteKind::PenRelay));
    assert_eq!(h.last_inbound_age_ms, Some(2_000));

    sup.set_host_syncing("home", true, 3_000).expect("host");
    assert_eq!(health(&sup, "home", 3_500).phase, LinkPhase::Syncing);
    sup.set_host_syncing("home", false, 4_000).expect("host");
    assert_eq!(health(&sup, "home", 4_100).phase_elapsed_ms, 100);

    sup.on_foreground_wake(5_000);
    assert_eq!(health(&sup, "home", 5_200).phase, LinkPhase::Probing);
    sup.on_keepalive_pong("home", &socket, 5_300);
    let h = health(&sup, "home", 5_300);
    assert_eq!(
        (h.phase, h.smoothed_rtt_ms),
        (LinkPhase::Connected, Some(300))
    );

    sup.on_socket_closed("home", &socket, Some(1006), "gone".into(), 6_000);
    let h = health(&sup, "home", 6_100);
    assert_eq!(
        (h.phase, h.phase_elapsed_ms),
        (LinkPhase::Reconnecting, 100)
    );
    assert!(h.next_retry_at_ms.is_some());
}

#[test]
fn the_notice_waits_three_seconds_and_ignores_checks_and_syncs() {
    let (mut sup, socket) = connected(1_000);
    sup.set_parallel_replacement_enabled(false, 1_000);
    sup.set_host_syncing("home", true, 1_000).expect("host");
    assert!(!health(&sup, "home", 60_000).show_slow_notice);
    sup.on_foreground_wake(60_000);
    let h = health(&sup, "home", 69_000);
    assert_eq!(h.phase, LinkPhase::Probing);
    assert!(!h.show_slow_notice);
    sup.on_socket_closed("home", &socket, Some(1006), "gone".into(), 70_000);
    assert!(!health(&sup, "home", 72_999).show_slow_notice);
    assert!(health(&sup, "home", 73_000).show_slow_notice);
}

#[test]
fn several_failed_dials_are_one_outage_and_the_background_does_not_count() {
    let (mut sup, socket) = connected(1_000);
    sup.on_socket_closed("home", &socket, Some(1006), "gone".into(), 2_000);
    let GovernorHostState::Backoff { retry_at_ms, .. } = sup.host_state("home") else {
        panic!("backoff");
    };
    sup.tick(retry_at_ms);
    assert_eq!(
        health(&sup, "home", 6_000).phase_elapsed_ms,
        4_000,
        "since the loss"
    );
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 7_000);
    assert_eq!(health(&sup, "home", 8_000).phase, LinkPhase::Suspended);
    sup.on_foreground_wake(3_600_000);
    let h = health(&sup, "home", 3_600_100);
    assert_eq!(h.phase, LinkPhase::Reconnecting);
    assert!(!h.show_slow_notice, "an hour in the pocket is no wait");
}

#[test]
fn a_host_nobody_wants_or_without_a_network_is_offline() {
    let (mut sup, socket) = connected(1_000);
    sup.set_network_connectivity(NetworkConnectivity::Offline, 2_000);
    sup.on_socket_closed("home", &socket, Some(1006), "gone".into(), 2_100);
    let h = health(&sup, "home", 60_000);
    assert_eq!((h.phase, h.show_slow_notice), (LinkPhase::Offline, false));
    sup.request_disconnect("home").expect("host");
    assert_eq!(health(&sup, "home", 60_000).phase, LinkPhase::Offline);
    assert!(matches!(
        sup.link_health("nobody", 1),
        Err(SupervisorError::MachineNotFound { .. })
    ));
}

#[test]
fn a_peer_behind_the_hub_shows_the_hubs_link_unless_the_hub_cannot_reach_it() {
    let (mut sup, _) = connected(1_000);
    sup.set_home_host(Some("home".into()));
    sup.upsert_host(host("peer")).expect("peer");
    sup.on_foreground_wake(5_000);
    let h = health(&sup, "peer", 5_100);
    assert_eq!(h.environment_id, "peer");
    assert_eq!(h.phase, LinkPhase::Probing);
    assert_eq!(h.route_kind, Some(RouteKind::HubProxy));
    assert_eq!(h.via_hub_id.as_deref(), Some("home"));
    sup.update_host_health(
        "peer",
        PeerReachability::Unreachable,
        DrainState::Active,
        None,
        None,
    )
    .expect("health");
    assert_eq!(health(&sup, "peer", 5_200).phase, LinkPhase::Offline);
    assert_eq!(health(&sup, "home", 5_200).phase, LinkPhase::Probing);
    assert_eq!(sup.all_link_health(5_200).len(), 2);
}

// ---- Observations ----

#[test]
fn an_unregistered_host_goes_through_a_reconnect() {
    let mut sup = unregistered();
    assert_eq!(health(&sup, "home", 1).phase, LinkPhase::Offline);
    let h = report(&mut sup, "a", LinkObservation::Connecting, 1_000);
    assert_eq!(h.phase, LinkPhase::Reconnecting);
    let h = report(&mut sup, "a", up(Some(80)), 1_200);
    assert_eq!(
        (h.phase, h.smoothed_rtt_ms),
        (LinkPhase::Connected, Some(80))
    );
    report(&mut sup, "a", LinkObservation::ProbeSent, 9_000);
    assert_eq!(health(&sup, "home", 9_100).phase, LinkPhase::Probing);
    let h = report(
        &mut sup,
        "a",
        LinkObservation::Answered { rtt_ms: None },
        9_240,
    );
    assert_eq!((h.phase, h.last_rtt_ms), (LinkPhase::Connected, Some(240)));
    let h = report(&mut sup, "a", closed(Some(1006), Some(20_500)), 20_000);
    assert_eq!(h.next_retry_at_ms, Some(20_500));
    report(&mut sup, "b", LinkObservation::Connecting, 20_500);
    let h = health(&sup, "home", 23_000);
    assert_eq!(
        (h.phase, h.phase_elapsed_ms),
        (LinkPhase::Reconnecting, 3_000)
    );
    assert!(h.show_slow_notice);
    let h = report(&mut sup, "x", LinkObservation::Stopped, 24_000);
    assert_eq!(h.phase, LinkPhase::Offline);
    assert!(sup.take_commands().is_empty(), "observations start nothing");
}

#[test]
fn late_reports_of_an_older_socket_change_nothing() {
    let mut sup = unregistered();
    report(&mut sup, "old", LinkObservation::Connecting, 1_000);
    report(&mut sup, "old", up(None), 1_100);
    report(&mut sup, "old", closed(None, None), 2_000);
    report(&mut sup, "new", LinkObservation::Connecting, 2_100);
    assert_eq!(
        report(&mut sup, "old", up(None), 2_200).phase,
        LinkPhase::Reconnecting
    );
    report(&mut sup, "new", up(None), 2_300);
    for late in [
        LinkObservation::ProbeSent,
        LinkObservation::Answered {
            rtt_ms: Some(9_000),
        },
        closed(Some(1006), Some(99_000)),
        up(Some(9_000)),
    ] {
        let h = report(&mut sup, "old", late, 2_400);
        assert_eq!(
            (h.phase, h.last_rtt_ms),
            (LinkPhase::Connected, None),
            "{late:?}"
        );
    }
}

#[test]
fn a_dial_beside_an_open_socket_keeps_its_phase() {
    let mut sup = unregistered();
    report(&mut sup, "a", LinkObservation::Connecting, 1_000);
    report(&mut sup, "a", up(None), 1_100);
    let h = report(&mut sup, "b", LinkObservation::Connecting, 5_000);
    assert_eq!(h.phase, LinkPhase::Connected);
    let h = report(&mut sup, "b", closed(Some(4429), None), 5_100);
    assert_eq!(h.phase, LinkPhase::Connected);
    report(&mut sup, "c", LinkObservation::Connecting, 6_000);
    assert_eq!(
        report(&mut sup, "a", closed(None, None), 6_100).phase,
        LinkPhase::Reconnecting
    );
    assert_eq!(
        report(&mut sup, "c", up(None), 6_200).phase,
        LinkPhase::Connected
    );
}

#[test]
fn the_data_cap_holds_for_a_host_the_app_dials_itself() {
    let mut sup = unregistered();
    report(&mut sup, "a", LinkObservation::Connecting, 1_000);
    report(&mut sup, "b", LinkObservation::Connecting, 1_500);
    // From the older socket, with a shorter time to retry.
    let h = report(&mut sup, "a", closed(Some(4430), Some(3_000)), 2_000);
    let floor = 2_000 + PEN_OVER_CAP_BACKOFF_MS;
    assert_eq!(h.dial_blocked_until_ms, Some(floor));
    let h = report(&mut sup, "b", closed(Some(1006), Some(3_000)), 2_100);
    assert_eq!(h.next_retry_at_ms, Some(floor));
    sup.on_foreground_wake(5_000);
    sup.on_network_path_change(6_000);
    assert_eq!(
        health(&sup, "home", 7_000).dial_blocked_until_ms,
        Some(floor)
    );
    assert_eq!(health(&sup, "home", floor).dial_blocked_until_ms, None);
    assert!(sup.take_commands().is_empty());

    let mut sup = unregistered();
    report(&mut sup, "a", LinkObservation::Connecting, 1_000);
    let h = report(&mut sup, "a", closed(Some(4429), None), 2_000);
    assert_eq!(h.dial_blocked_until_ms, None, "a full node is no data cap");
    assert!(matches!(
        sup.report_link_observation("nobody", "a", closed(Some(4430), None), 1),
        Err(SupervisorError::MachineNotFound { .. })
    ));
}

#[test]
fn a_disconnect_alone_does_not_register_a_host_and_a_wanted_host_ignores_reports() {
    let mut sup = unregistered();
    sup.request_disconnect("home").expect("host");
    report(&mut sup, "a", LinkObservation::Connecting, 1_000);
    assert_eq!(
        report(&mut sup, "a", up(None), 1_100).phase,
        LinkPhase::Connected
    );

    let (mut sup, _) = connected(1_000);
    let h = report(&mut sup, "a", closed(Some(4430), None), 2_000);
    assert_eq!(
        (h.phase, h.dial_blocked_until_ms),
        (LinkPhase::Connected, None)
    );
}

// ---- next_deadline_ms ----

#[test]
fn a_host_without_a_free_slot_or_a_route_never_makes_the_timer_spin() {
    let (mut sup, _) = connected(1_000);
    sup.set_home_host(Some("home".into()));
    let mut unroutable = host("peer");
    unroutable.route_preference = RoutePreference::DirectOnly;
    sup.upsert_host(unroutable).expect("peer");
    let _ = sup.request_connect("peer", vec![], 1_100);
    let _ = sup.take_commands();
    assert_eq!(
        sup.next_deadline_ms(1_100),
        Some(1_100),
        "wanted and not dialed"
    );
    sup.tick(1_100);
    assert_eq!(
        sup.next_deadline_ms(1_100),
        Some(11_000),
        "the ping of home"
    );
    // A route appears: it is due again.
    sup.upsert_host(host("peer")).expect("peer");
    assert_eq!(sup.next_deadline_ms(1_200), Some(1_200));
    sup.tick(1_200);
    assert!(sup.take_commands().iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { environment_id, .. } if environment_id == "peer"
    )));
}

#[test]
fn a_host_that_waited_for_a_slot_is_due_once_the_slot_is_free() {
    let mut sup = ConnectionSupervisor::with_default_config();
    for id in ["home", "a", "b"] {
        sup.upsert_host(host(id)).expect("host");
    }
    sup.set_home_host(Some("home".into()));
    let b = sup
        .request_connect("b", vec![], 1_000)
        .expect("dial")
        .remove(0);
    sup.on_socket_closed("b", &b, Some(1006), "gone".into(), 1_100);
    let a = sup
        .request_connect("a", vec![], 1_200)
        .expect("dial")
        .remove(0);
    sup.on_socket_connected("a", &a, None, 1_300);
    let _ = sup.take_commands();
    sup.tick(5_000);
    assert!(sup.next_deadline_ms(5_000).is_none_or(|at| at > 5_000));
    sup.request_disconnect("a").expect("host");
    assert_eq!(sup.next_deadline_ms(5_100), Some(5_100));
    sup.tick(5_100);
    assert!(sup.take_commands().iter().any(|c| matches!(
        c,
        SupervisorCommand::DialSocket { environment_id, .. } if environment_id == "b"
    )));
}

#[test]
fn the_background_reports_only_the_close_of_the_direct_socket() {
    let (mut sup, _) = connected(1_000);
    sup.set_home_host(Some("home".into()));
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 2_000);
    assert_eq!(sup.next_deadline_ms(2_000), None);

    let (mut sup, _) = connected(1_000);
    sup.set_home_host(Some("other".into()));
    sup.upsert_host(host("peer")).expect("peer");
    let peer = sup
        .request_connect("peer", vec![], 1_500)
        .expect("dial")
        .remove(0);
    sup.on_socket_connected("peer", &peer, None, 1_600);
    let _ = sup.take_commands();
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 2_000);
    let mut now = 2_000;
    for _ in 0..5 {
        let Some(at) = sup.next_deadline_ms(now) else {
            break;
        };
        now = at;
        sup.tick(now);
    }
    assert_eq!(now, 35_000, "30 s and the 3 s of settling");
    assert!(sup.take_commands().iter().any(|c| matches!(
        c,
        SupervisorCommand::CloseSocket {
            reason: SocketEvictionReason::Background,
            ..
        }
    )));
}

// ---- Found by the code review ----

/// The jitter of a retry can be zero: the redial is then due in the very tick that closed the socket.
#[test]
fn a_silent_socket_is_always_redialed_whatever_the_jitter() {
    for rng_seed in 0..2_000 {
        let mut sup = ConnectionSupervisor::new(SupervisorConfig {
            rng_seed,
            ..SupervisorConfig::default()
        })
        .expect("config");
        sup.set_foreground_keepalive_enabled(true, 0);
        sup.upsert_host(host("home")).expect("host");
        let socket = sup
            .request_connect("home", vec![], 1_000)
            .expect("dial")
            .remove(0);
        sup.on_socket_connected("home", &socket, None, 1_000);
        let _ = sup.take_commands();
        let mut now = 1_000;
        let mut dialed_at = None;
        while dialed_at.is_none() {
            now = sup
                .next_deadline_ms(now)
                .unwrap_or_else(|| panic!("seed {rng_seed}: nothing due after {now}"));
            assert!(now < 20_000, "seed {rng_seed}: no dial until {now}");
            sup.on_inbound_progress("home", &socket, now - 1_000, false, now);
            sup.tick(now);
            dialed_at = sup
                .take_commands()
                .iter()
                .any(|c| matches!(c, SupervisorCommand::DialSocket { .. }))
                .then_some(now);
        }
        assert!(dialed_at <= Some(14_800), "seed {rng_seed}: {dialed_at:?}");
    }
}

#[test]
fn a_host_whose_only_route_cools_down_is_due_when_that_ends() {
    let mut sup = ConnectionSupervisor::with_default_config();
    let mut direct = host("home");
    direct.route_preference = RoutePreference::DirectOnly;
    sup.upsert_host(direct).expect("host");
    let lan = RouteCandidate {
        route_id: "lan".into(),
        route_kind: RouteKind::DirectLan,
        endpoint: "192.168.1.9:8443".into(),
        rtt_estimate_ms: Some(5),
    };
    let first = sup
        .request_connect("home", vec![lan.clone()], 1_000)
        .expect("dial")
        .remove(0);
    sup.on_socket_connected("home", &first, None, 1_000);
    let second = sup
        .request_connect("home", vec![lan], 20_000)
        .expect("dial")
        .remove(0);
    sup.on_socket_closed("home", &second, Some(1006), "refused".into(), 21_000);
    sup.on_socket_closed("home", &first, Some(1006), "gone".into(), 22_000);
    let _ = sup.take_commands();
    let mut now = 22_000;
    for _ in 0..20 {
        now = sup.next_deadline_ms(now).expect("something is due");
        sup.tick(now);
        if sup
            .take_commands()
            .iter()
            .any(|c| matches!(c, SupervisorCommand::DialSocket { .. }))
        {
            assert_eq!(now, 321_000, "the cooldown of 300 s is over");
            return;
        }
    }
    panic!("the timer spins at {now}");
}

#[test]
fn an_overdue_hub_failover_is_due_now_until_a_tick_saw_it() {
    let mut sup = ConnectionSupervisor::with_default_config();
    for id in ["home", "standby"] {
        sup.upsert_host(host(id)).expect("host");
        let socket = sup
            .request_connect(id, vec![], 1_000)
            .expect("dial")
            .remove(0);
        sup.on_socket_connected(id, &socket, None, 1_000);
    }
    let hub = |id: &str| HubCandidate {
        environment_id: id.into(),
        desktop_class: true,
        standby: true,
    };
    sup.set_hub_failover_candidates(
        Some("home".into()),
        vec![hub("home"), hub("standby")],
        1_000,
    )
    .expect("hubs");
    sup.report_hub_health("home", HubHealth::Down, 2_000);
    let grace = sup.hub_failover_next_deadline_ms(2_000).expect("grace");
    for now in [grace, grace + 1, grace + 500] {
        assert_eq!(sup.next_deadline_ms(now), Some(now), "still to be done");
    }
    sup.tick(grace + 500);
    assert_eq!(
        sup.hub_failover_state().active_hub_id.as_deref(),
        Some("standby")
    );
}

#[test]
fn a_connected_socket_without_a_network_is_due_like_tick_treats_it() {
    let (mut sup, _) = connected(1_000);
    sup.set_network_connectivity(NetworkConnectivity::Offline, 2_000);
    assert_eq!(sup.next_deadline_ms(2_000), Some(11_000));
    sup.tick(11_000);
    assert_eq!(sup.take_commands().len(), 1, "tick still pings");
}

#[test]
fn an_expired_check_without_another_dial_is_due_now() {
    let (mut sup, socket) = connected(1_000);
    sup.on_network_path_change(3_000);
    let _ = sup.take_commands();
    sup.on_inbound_progress("home", &socket, 3_500, false, 6_500);
    sup.tick(6_500);
    assert_eq!(
        sup.next_deadline_ms(6_500),
        Some(16_500),
        "the other dial has time"
    );
    let probe = sup.governor.hosts["home"].probe.as_ref().expect("check");
    let (racer, _) = probe.replacement.clone().expect("another dial");
    sup.router.withdraw_racing_socket("home", &racer);
    sup.ticked_at_ms = None;
    assert_eq!(sup.next_deadline_ms(6_600), Some(6_600));
    sup.tick(6_600);
    assert!(
        sup.take_commands()
            .iter()
            .any(|c| matches!(c, SupervisorCommand::CloseSocket { .. }))
    );
}

/// A change of the Hub gives the new one the slot of the Hub. A host that waited for a slot can be dialed then.
#[test]
fn a_host_that_becomes_the_hub_is_due_at_once() {
    let mut sup = ConnectionSupervisor::with_default_config();
    for id in ["home", "b", "d"] {
        sup.upsert_host(host(id)).expect("host");
    }
    let hub = |id: &str| HubCandidate {
        environment_id: id.into(),
        desktop_class: true,
        standby: true,
    };
    sup.set_hub_failover_candidates(Some("home".into()), vec![hub("home"), hub("b")], 1_000)
        .expect("hubs");
    let connect = |sup: &mut ConnectionSupervisor, id: &str| {
        let socket = sup
            .request_connect(id, vec![], 1_000)
            .expect("dial")
            .remove(0);
        sup.on_socket_connected(id, &socket, None, 1_000);
        socket
    };
    let home = connect(&mut sup, "home");
    let b = sup
        .request_connect("b", vec![], 1_000)
        .expect("dial")
        .remove(0);
    sup.on_socket_closed("b", &b, Some(1006), "gone".into(), 1_100);
    connect(&mut sup, "d");
    sup.on_socket_closed("home", &home, Some(1006), "gone".into(), 5_000);
    let _ = sup.take_commands();
    let mut now = 5_000;
    for _ in 0..100 {
        now = sup.next_deadline_ms(now).expect("something is due");
        sup.tick(now);
        for command in sup.take_commands() {
            if let SupervisorCommand::DialSocket {
                environment_id,
                socket_id,
                ..
            } = command
            {
                if environment_id == "b" {
                    assert_eq!(now, 15_000, "when it became the Hub");
                    return;
                }
                sup.on_socket_closed(&environment_id, &socket_id, Some(1006), "gone".into(), now);
            }
        }
    }
    panic!("the timer spins at {now}");
}

#[test]
fn a_report_after_the_tick_makes_the_close_due_once() {
    let (mut sup, socket) = connected(1_000);
    sup.set_parallel_replacement_enabled(false, 1_000);
    sup.on_foreground_wake(3_000);
    let _ = sup.take_commands();
    sup.tick(6_500);
    assert!(
        sup.take_commands().is_empty(),
        "it knows nothing about bytes yet"
    );
    sup.on_inbound_progress("home", &socket, 3_510, false, 6_510);
    assert_eq!(sup.next_deadline_ms(6_510), Some(6_510));
    sup.tick(6_510);
    assert!(
        sup.take_commands()
            .iter()
            .any(|c| matches!(c, SupervisorCommand::CloseSocket { .. }))
    );
}
