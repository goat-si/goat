//! Wake, path change, probes and replacement dials, on a virtual clock.

use super::*;
use crate::contracts::AppLifecyclePhase;

pub(super) fn host(id: &str) -> CatalogHostInput {
    CatalogHostInput {
        environment_id: id.into(),
        display_name: format!("Host {id}"),
        role: HostRole::Linked,
        connection_kind: MachineConnectionKind::Pen,
        is_hub: id == "home",
        enabled: true,
        reachability: PeerReachability::Unknown,
        server_version: None,
        drain_state: DrainState::Active,
        route_preference: RoutePreference::Auto,
        direct_addresses: vec![],
        last_seen_ms: None,
    }
}

fn lan() -> RouteCandidate {
    RouteCandidate {
        route_id: "lan".into(),
        route_kind: RouteKind::DirectLan,
        endpoint: "192.168.1.9:8443".into(),
        rtt_estimate_ms: Some(5),
    }
}

/// A supervisor with both switches on and "home" connected over the relay at `at`.
pub(super) fn connected(at: u64) -> (ConnectionSupervisor, String) {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.set_foreground_keepalive_enabled(true, 0);
    sup.set_parallel_replacement_enabled(true, 0);
    let socket = connect(&mut sup, "home", at);
    (sup, socket)
}

fn connect(sup: &mut ConnectionSupervisor, id: &str, at: u64) -> String {
    sup.upsert_host(host(id)).expect("host");
    let socket = sup.request_connect(id, vec![], at).expect("dial").remove(0);
    assert_eq!(
        sup.on_socket_connected(id, &socket, None, at),
        SocketEventDisposition::Applied
    );
    let _ = sup.take_commands();
    socket
}

/// A dial of "home" that began at 1 000.
fn dialing() -> (ConnectionSupervisor, String) {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.upsert_host(host("home")).expect("host");
    let dial = sup.request_connect("home", vec![], 1_000).expect("dial");
    (sup, dial[0].clone())
}

/// [connected] at 1 000 and a path change at 5 000, with the replacement it dialed.
fn replacing() -> (ConnectionSupervisor, String, String) {
    let (mut sup, socket) = connected(1_000);
    sup.on_network_path_change(5_000);
    let replacement = dials(&sup.take_commands())[0].0.clone();
    (sup, socket, replacement)
}

/// The check of [replacing] ends in silence.
fn run_out(sup: &mut ConnectionSupervisor, socket: &str) {
    sup.on_inbound_progress("home", socket, 7_500, false, 8_500);
    sup.tick(8_500);
}

fn dial(sup: &mut ConnectionSupervisor, id: &str, via: Vec<RouteCandidate>, at: u64) -> String {
    sup.request_connect(id, via, at).expect("dial").remove(0)
}

fn assert_closes(sup: &mut ConnectionSupervisor, socket: &str, reason: SocketEvictionReason) {
    assert_eq!(closes(&sup.take_commands()), [(socket.into(), reason)]);
}

fn phase(sup: &ConnectionSupervisor, now_ms: u64) -> LinkPhase {
    sup.link_health("home", now_ms).expect("health").phase
}

fn is_up(sup: &ConnectionSupervisor) -> bool {
    sup.connection_status("home") == ConnectionStatus::Connected
}

fn is_reconnecting(sup: &ConnectionSupervisor) -> bool {
    sup.connection_status("home") == ConnectionStatus::Reconnecting
}

/// Without the replacement switch, as an app that tracks one socket per host runs.
fn connected_single(at: u64) -> (ConnectionSupervisor, String) {
    let (mut sup, socket) = connected(at);
    sup.set_parallel_replacement_enabled(false, at);
    (sup, socket)
}

/// An app's timer: it sleeps until `next_deadline_ms`, reports the last byte it read on `socket`, then ticks.
fn run(
    sup: &mut ConnectionSupervisor,
    mut now: u64,
    end: u64,
    silent_socket: Option<(&str, u64)>,
) -> Vec<(u64, SupervisorCommand)> {
    let mut seen = Vec::new();
    for _ in 0..500 {
        let Some(due) = sup.next_deadline_ms(now).filter(|due| *due <= end) else {
            return seen;
        };
        assert!(due >= now, "a deadline is never in the past");
        now = due;
        if let Some((socket, last_byte)) = silent_socket {
            sup.on_inbound_progress("home", socket, now.saturating_sub(last_byte), false, now);
        }
        sup.tick(now);
        seen.extend(sup.take_commands().into_iter().map(|c| (now, c)));
    }
    panic!("the timer spins: {seen:?}");
}

fn dials(cmds: &[SupervisorCommand]) -> Vec<(String, bool)> {
    cmds.iter()
        .filter_map(|c| match c {
            SupervisorCommand::DialSocket {
                socket_id, is_race, ..
            } => Some((socket_id.clone(), *is_race)),
            _ => None,
        })
        .collect()
}

fn closes(cmds: &[SupervisorCommand]) -> Vec<(String, SocketEvictionReason)> {
    cmds.iter()
        .filter_map(|c| match c {
            SupervisorCommand::CloseSocket {
                socket_id, reason, ..
            } => Some((socket_id.clone(), *reason)),
            _ => None,
        })
        .collect()
}

fn probes(cmds: &[SupervisorCommand]) -> usize {
    cmds.iter()
        .filter(|c| matches!(c, SupervisorCommand::ProbeSocket { .. }))
        .count()
}

fn at(seen: &[(u64, SupervisorCommand)], want: impl Fn(&SupervisorCommand) -> bool) -> u64 {
    seen.iter()
        .find(|(_, c)| want(c))
        .map(|(t, _)| *t)
        .unwrap_or_else(|| panic!("command missing in {seen:?}"))
}

fn is_ping(c: &SupervisorCommand) -> bool {
    matches!(c, SupervisorCommand::SendKeepalivePing { .. })
}

fn is_timeout(c: &SupervisorCommand) -> bool {
    let close = closes(std::slice::from_ref(c));
    close
        .iter()
        .any(|(_, why)| *why == SocketEvictionReason::KeepaliveTimeout)
}

fn is_dial(c: &SupervisorCommand) -> bool {
    matches!(c, SupervisorCommand::DialSocket { .. })
}

// ---- 1. A carrier NAT drops an idle foreground socket ----

#[test]
fn a_nat_drop_is_found_and_redialed_within_four_seconds_of_the_ping() {
    let (mut sup, socket) = connected(1_000);
    let seen = run(&mut sup, 1_000, 20_000, Some((&socket, 1_000)));
    let ping = at(&seen, is_ping);
    assert_eq!(ping, 11_000, "10 s of silence");
    assert_eq!(at(&seen, is_timeout), ping + 3_500);
    let dial = at(&seen, is_dial);
    assert!(dial > ping + 3_500 && dial - ping < 4_000, "dial at {dial}");
}

#[test]
fn without_the_switch_the_same_drop_still_takes_55_seconds() {
    let mut sup = ConnectionSupervisor::with_default_config();
    let socket = connect(&mut sup, "home", 1_000);
    let seen = run(&mut sup, 1_000, 60_000, Some((&socket, 1_000)));
    assert_eq!(at(&seen, is_ping), 46_000);
    assert_eq!(at(&seen, is_timeout), 56_000);
}

#[test]
fn a_second_silent_socket_in_a_row_gets_twice_the_time_and_an_answer_resets_it() {
    let (mut sup, socket) = connected(1_000);
    let seen = run(&mut sup, 1_000, 15_000, Some((&socket, 1_000)));
    let dialed = at(&seen, is_dial);
    let next = dials(&seen.iter().map(|(_, c)| c.clone()).collect::<Vec<_>>())[0]
        .0
        .clone();
    sup.on_socket_connected("home", &next, None, dialed + 100);
    let up = dialed + 100;
    let ping = up + 10_000;
    let _ = sup.take_commands();
    sup.tick(ping);
    for when in [ping + 3_500, ping + 6_999, ping + 7_000] {
        sup.on_inbound_progress("home", &next, when - up, false, when);
        sup.tick(when);
        assert_eq!(is_up(&sup), when < ping + 7_000, "at {when}");
    }

    let (mut sup, socket) = connected(1_000);
    sup.tick(11_000);
    sup.on_keepalive_pong("home", &socket, 11_050);
    sup.tick(21_050);
    sup.on_inbound_progress("home", &socket, 13_500, false, 24_550);
    sup.tick(24_550);
    assert!(is_reconnecting(&sup));
}

#[test]
fn the_answer_time_follows_the_measured_round_trip() {
    let (mut sup, socket) = connected(1_000);
    sup.tick(11_000);
    sup.on_keepalive_pong("home", &socket, 13_000);
    sup.on_foreground_wake(20_000);
    for (when, open) in [(25_999, true), (26_000, false)] {
        sup.on_inbound_progress("home", &socket, when - 13_000, false, when);
        sup.set_parallel_replacement_enabled(false, when);
        sup.tick(when);
        assert_eq!(is_up(&sup), open, "2 s of round trip give 6 s, at {when}");
    }
}

// ---- 2. Return to the foreground ----

fn sleep(sup: &mut ConnectionSupervisor, from: u64) {
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, from);
    let _ = sup.take_commands();
}

#[test]
fn a_wake_after_a_minute_finds_a_dead_socket_in_under_four_seconds() {
    let (mut sup, socket) = connected_single(1_000);
    sleep(&mut sup, 5_000);
    let report = sup.on_foreground_wake(65_000);
    assert_eq!(report.sockets_probed, 1);
    assert_eq!(probes(&sup.take_commands()), 1);
    let seen = run(&mut sup, 65_000, 70_000, Some((&socket, 1_000)));
    assert_eq!(at(&seen, is_timeout), 68_500);
    assert!(at(&seen, is_dial) < 69_000);
}

#[test]
fn a_wake_leaves_a_socket_that_answers_alone() {
    let (mut sup, socket) = connected(1_000);
    sleep(&mut sup, 5_000);
    sup.on_foreground_wake(65_000);
    sup.on_keepalive_pong("home", &socket, 65_080);
    let _ = sup.take_commands();
    let seen = run(&mut sup, 65_080, 75_000, Some((&socket, 65_080)));
    assert!(seen.is_empty(), "{seen:?}");
    assert!(is_up(&sup));
}

#[test]
fn a_wake_probes_a_socket_that_was_silent_for_a_second_only() {
    let (mut sup, _) = connected(1_000);
    sup.on_foreground_wake(2_000);
    assert_eq!(probes(&sup.take_commands()), 1);
}

#[test]
fn repeated_wakes_neither_extend_the_probe_nor_repeat_it() {
    let (mut sup, socket) = connected_single(1_000);
    sleep(&mut sup, 2_000);
    sup.on_foreground_wake(60_000);
    sup.on_foreground_wake(60_400);
    sup.on_foreground_wake(62_000);
    assert_eq!(probes(&sup.take_commands()), 1);
    let seen = run(&mut sup, 62_000, 70_000, Some((&socket, 1_000)));
    assert_eq!(at(&seen, is_timeout), 63_500);
}

#[test]
fn a_deadline_from_before_the_sleep_does_not_close_the_socket_unasked() {
    // The process froze in the foreground: no lifecycle call, the ping of 11 000 is still open.
    let (mut sup, socket) = connected_single(1_000);
    sup.tick(11_000);
    let _ = sup.take_commands();
    sup.on_foreground_wake(71_000);
    sup.tick(71_000);
    assert!(is_up(&sup));
    assert_eq!(probes(&sup.take_commands()), 1);
    let seen = run(&mut sup, 71_000, 80_000, Some((&socket, 1_000)));
    assert_eq!(at(&seen, is_timeout), 74_500);
}

#[test]
fn the_lifecycle_call_and_the_wake_work_in_either_order() {
    for lifecycle_first in [true, false] {
        let (mut sup, socket) = connected_single(1_000);
        sleep(&mut sup, 2_000);
        if lifecycle_first {
            sup.set_lifecycle_phase(AppLifecyclePhase::Active, 60_000);
            sup.on_foreground_wake(60_000);
        } else {
            sup.on_foreground_wake(60_000);
            sup.set_lifecycle_phase(AppLifecyclePhase::Active, 60_000);
        }
        assert_eq!(probes(&sup.take_commands()), 1);
        let seen = run(&mut sup, 60_000, 70_000, Some((&socket, 1_000)));
        assert_eq!(at(&seen, is_timeout), 63_500, "first: {lifecycle_first}");
    }
}

// ---- 2b. What counts as an answer ----

#[test]
fn a_frame_buffered_before_the_path_died_does_not_save_the_socket_or_stop_the_replacement() {
    let (mut sup, socket, replacement) = replacing();
    sup.on_socket_activity("home", &socket, 5_005);
    assert!(closes(&sup.take_commands()).is_empty(), "replacement stays");
    assert_eq!(phase(&sup, 5_005), LinkPhase::Probing);
    let opened = sup.on_socket_connected("home", &replacement, None, 5_600);
    assert_eq!(opened, SocketEventDisposition::Applied);
    assert_closes(&mut sup, &socket, SocketEvictionReason::RaceLost);
}

#[test]
fn late_bytes_move_the_deadline_of_a_recovery_probe_once_and_a_dead_path_still_ends() {
    let (mut sup, socket) = connected_single(1_000);
    sup.on_network_path_change(5_000);
    let _ = sup.take_commands();
    let seen = run(&mut sup, 5_000, 12_000, Some((&socket, 5_100)));
    assert_eq!(at(&seen, is_timeout), 8_600);
}

#[test]
fn only_a_pong_ends_a_recovery_probe_and_takes_the_replacement_back() {
    let (mut sup, socket, replacement) = replacing();
    // The app has dialed it.
    sup.on_keepalive_pong("home", &socket, 5_120);
    assert_closes(&mut sup, &replacement, SocketEvictionReason::RaceLost);
    let opened = sup.on_socket_connected("home", &replacement, None, 5_200);
    assert_eq!(opened, SocketEventDisposition::StaleDropped);
    assert_eq!(sup.active_socket_count(), 1);
    // The route is not on cooldown: the next path change may use it again.
    sup.on_network_path_change(9_000);
    assert_eq!(dials(&sup.take_commands()).len(), 1);
}

#[test]
fn activity_in_the_same_millisecond_ends_a_routine_probe() {
    // Android ends the core's wait like this and waits itself, 30 s during an upload.
    let mut sup = ConnectionSupervisor::with_default_config();
    let socket = connect(&mut sup, "home", 1_000);
    sup.tick(46_000);
    assert!(sup.take_commands().iter().any(is_ping));
    sup.on_socket_activity("home", &socket, 46_000);
    sup.tick(56_000);
    assert!(sup.take_commands().is_empty());

    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 57_000);
    sup.set_lifecycle_phase(AppLifecyclePhase::Active, 70_000);
    assert_eq!(probes(&sup.take_commands()), 1);
    sup.on_socket_activity("home", &socket, 70_000);
    sup.tick(80_000);
    assert!(is_up(&sup));
}

#[test]
fn activity_from_before_the_ping_is_no_answer() {
    let mut sup = ConnectionSupervisor::with_default_config();
    let socket = connect(&mut sup, "home", 1_000);
    sup.tick(46_000);
    sup.on_socket_activity("home", &socket, 45_999);
    sup.tick(56_000);
    assert!(is_reconnecting(&sup));
}

#[test]
fn an_early_close_needs_to_know_that_no_bytes_came() {
    let (mut sup, _) = connected_single(1_000);
    sup.on_foreground_wake(20_000);
    sup.tick(23_500);
    assert!(is_up(&sup));
    let due = sup.next_deadline_ms(23_500);
    assert_eq!(due, Some(30_000), "10 s without it");
    sup.tick(30_000);
    assert!(is_reconnecting(&sup));
}

#[test]
fn a_slow_stream_is_never_cut() {
    // 44 KB/s: a record every 1.5 s, the answer waits behind them for two minutes.
    let (mut sup, socket) = connected_single(1_000);
    sup.on_foreground_wake(20_000);
    let mut now = 20_000;
    while now < 140_000 {
        now += 500;
        sup.on_inbound_progress("home", &socket, now % 1_500, false, now);
        sup.tick(now);
        assert!(is_up(&sup), "at {now}");
    }
}

#[test]
fn a_busy_uplink_gets_thirty_seconds() {
    let (mut sup, socket) = connected_single(1_000);
    sup.on_foreground_wake(20_000);
    for when in [23_500, 30_000, 49_999, 50_000] {
        sup.on_inbound_progress("home", &socket, when - 1_000, true, when);
        sup.tick(when);
        assert_eq!(is_up(&sup), when < 50_000, "at {when}");
    }
}

/// How long a check may stay without its answer, whatever else arrives.
const ANSWER_LIMIT: u64 = 180_000;

#[test]
fn frames_that_answer_nothing_never_carry_a_check_past_its_limit() {
    for case in ["wakes", "failed leg", "taken over", "answered"] {
        let (mut sup, socket) = connected(1_000);
        sup.set_parallel_replacement_enabled(case == "failed leg", 1_000);
        let start = if case == "taken over" { 11_000 } else { 20_000 };
        if case == "failed leg" {
            sup.on_network_path_change(start);
            let leg = dials(&sup.take_commands())[0].0.clone();
            sup.on_socket_closed("home", &leg, Some(1006), "refused".into(), 20_300);
        } else if case == "taken over" {
            sup.tick(start);
        } else {
            sup.on_foreground_wake(start);
        }
        let _ = sup.take_commands();
        let limit = start + ANSWER_LIMIT;
        for now in (start + 1_000..limit).step_by(1_000) {
            sup.on_inbound_progress("home", &socket, 0, false, now);
            if ["wakes", "taken over"].contains(&case) && now % 40_000 == 0 {
                sup.on_foreground_wake(now);
                sup.on_network_path_change(now + 1);
            }
            sup.tick(now + 1);
            assert!(is_up(&sup), "{case} at {now}");
        }
        let answered = case == "answered";
        if answered {
            sup.on_keepalive_pong("home", &socket, limit - 1);
        }
        sup.on_inbound_progress("home", &socket, 0, false, limit);
        let _ = sup.take_commands();
        sup.tick(limit);
        assert_eq!(
            sup.take_commands().iter().any(is_timeout),
            !answered,
            "{case}"
        );
        assert_eq!(is_up(&sup), answered, "{case}");
        let after = run(&mut sup, limit, limit + 1_000, None);
        assert_eq!(after.iter().any(|(_, c)| is_dial(c)), !answered, "{case}");
    }
}

#[test]
fn silence_then_frames_then_a_wake_keep_the_first_limit_and_one_grace() {
    let (mut sup, socket) = connected(1_000);
    sup.on_network_path_change(20_000);
    for now in (24_000..20_000 + ANSWER_LIMIT + 10_000).step_by(5_000) {
        sup.on_inbound_progress("home", &socket, 4_000, false, now);
        sup.tick(now);
        assert!(is_up(&sup), "the replacement is on its way at {now}");
        sup.on_inbound_progress("home", &socket, 0, false, now + 500);
        sup.on_foreground_wake(now + 900);
    }
    sup.tick(20_000 + ANSWER_LIMIT + 10_000);
    assert!(is_reconnecting(&sup));
}

#[test]
fn an_app_that_was_frozen_past_the_limit_asks_again() {
    let (mut sup, socket) = connected_single(1_000);
    sup.on_foreground_wake(20_000);
    sup.on_inbound_progress("home", &socket, 0, false, 900_000);
    sup.on_foreground_wake(900_000);
    sup.tick(900_000);
    assert!(is_up(&sup));
    assert_eq!(probes(&sup.take_commands()), 2);
}

// ---- 3. Path change ----

fn open_circuit(sup: &mut ConnectionSupervisor, id: &str) -> u64 {
    sup.upsert_host(host(id)).expect("host");
    let mut now = 1_000;
    let mut socket = dial(sup, id, vec![], now);
    for _ in 0..10 {
        sup.on_socket_closed(id, &socket, Some(1006), "down".into(), now);
        let _ = sup.take_commands();
        match sup.host_state(id) {
            GovernorHostState::Backoff { retry_at_ms, .. } => {
                now = retry_at_ms;
                sup.tick(now);
                socket = dials(&sup.take_commands())[0].0.clone();
            }
            GovernorHostState::CircuitOpen { .. } => return now,
            other => panic!("unexpected {other:?}"),
        }
    }
    panic!("circuit never opened");
}

#[test]
fn a_path_change_and_a_wake_close_an_open_circuit_and_dial_in_the_same_call() {
    for wake in [true, false] {
        let mut sup = ConnectionSupervisor::with_default_config();
        let now = open_circuit(&mut sup, "home") + 100;
        let report = if wake {
            sup.on_foreground_wake(now)
        } else {
            sup.on_network_path_change(now)
        };
        assert_eq!(report.hosts_redialed, 1, "wake: {wake}");
        assert_eq!(dials(&sup.take_commands()).len(), 1);
        let GovernorHostState::Connecting { attempt, .. } = sup.host_state("home") else {
            panic!("not dialing");
        };
        assert_eq!(attempt, 1, "backoff starts over");
    }
}

#[test]
fn the_data_cap_floor_survives_a_wake_and_a_path_change() {
    let (mut sup, socket) = connected(1_000);
    sup.on_socket_closed("home", &socket, Some(4430), "cap".into(), 2_000);
    let _ = sup.take_commands();
    assert_eq!(sup.on_network_path_change(3_000).hosts_redialed, 0);
    assert_eq!(sup.on_foreground_wake(4_000).hosts_redialed, 0);
    assert!(dials(&sup.take_commands()).is_empty());
    let seen = run(&mut sup, 4_000, 70_000, None);
    assert_eq!(at(&seen, is_dial), 2_000 + PEN_OVER_CAP_BACKOFF_MS);
}

#[test]
fn revoked_and_disabled_hosts_are_left_alone() {
    let (mut sup, _) = connected(1_000);
    sup.revoke_host("home").expect("revoke");
    let _ = sup.take_commands();
    sup.on_network_path_change(2_000);
    sup.on_foreground_wake(3_000);
    assert!(sup.take_commands().is_empty());

    let (mut sup, _) = connected(1_000);
    let mut off = host("home");
    off.enabled = false;
    sup.upsert_host(off).expect("disable");
    let _ = sup.take_commands();
    sup.on_network_path_change(2_000);
    assert!(sup.take_commands().is_empty());
}

#[test]
fn a_path_change_in_the_background_sends_nothing_and_the_wake_dials() {
    let mut sup = ConnectionSupervisor::with_default_config();
    let now = open_circuit(&mut sup, "home");
    sleep(&mut sup, now + 10);
    let report = sup.on_network_path_change(now + 20);
    assert_eq!(report, super::LinkRecoveryReport::default());
    assert!(sup.take_commands().is_empty());
    assert_eq!(sup.on_foreground_wake(now + 30).hosts_redialed, 1);
}

#[test]
fn a_path_change_brings_an_offline_supervisor_back() {
    let (mut sup, socket) = connected(1_000);
    sup.set_network_connectivity(super::NetworkConnectivity::Offline, 2_000);
    sup.on_socket_closed("home", &socket, Some(1006), "gone".into(), 2_100);
    let _ = sup.take_commands();
    sup.on_network_path_change(9_000);
    assert_eq!(dials(&sup.take_commands()).len(), 1);
}

#[test]
fn a_dial_on_the_old_path_is_replaced_at_half_a_second_of_age() {
    for (age, at_once) in [(500, 1), (499, 0)] {
        let (mut sup, old) = dialing();
        let _ = sup.take_commands();
        let report = sup.on_network_path_change(1_000 + age);
        assert_eq!(report.dials_restarted, at_once, "age {age}");
        let seen = if at_once == 1 {
            sup.take_commands()
        } else {
            assert!(sup.take_commands().is_empty());
            assert_eq!(sup.next_deadline_ms(1_000 + age), Some(1_500));
            sup.tick(1_500);
            sup.take_commands()
        };
        assert_eq!(closes(&seen), vec![(old, SocketEvictionReason::Replaced)]);
        assert_eq!(dials(&seen).len(), 1);
        // Once: the new dial stays.
        sup.tick(3_000);
        assert!(sup.take_commands().is_empty());
    }
}

#[test]
fn a_young_dial_that_connected_is_not_replaced() {
    let (mut sup, old) = dialing();
    sup.on_network_path_change(1_200);
    sup.on_socket_connected("home", &old, None, 1_400);
    let _ = sup.take_commands();
    sup.tick(1_500);
    assert!(sup.take_commands().is_empty());
}

#[test]
fn a_dial_is_not_cancelled_when_the_data_cap_forbids_a_new_one() {
    let mut sup = ConnectionSupervisor::with_default_config();
    sup.upsert_host(host("home")).expect("host");
    let relay = RouteCandidate {
        route_id: "relay".into(),
        route_kind: RouteKind::PenRelay,
        endpoint: "relay://home".into(),
        rtt_estimate_ms: None,
    };
    let legs = sup
        .request_connect("home", vec![lan(), relay], 1_000)
        .expect("race");
    sup.on_socket_closed("home", &legs[1], Some(4430), "cap".into(), 1_100);
    let _ = sup.take_commands();
    assert_eq!(sup.on_network_path_change(5_000).dials_restarted, 0);
    assert!(sup.take_commands().is_empty(), "the direct leg goes on");
}

// ---- 4. Suspect sockets ----

#[test]
fn hysteresis_does_not_protect_a_socket_under_a_recovery_probe() {
    for route in [Some(lan()), None] {
        let (mut sup, socket) = connected_single(1_000);
        sup.on_foreground_wake(3_000);
        let _ = sup.take_commands();
        let next = dial(&mut sup, "home", route.into_iter().collect(), 3_100);
        let _ = sup.take_commands();
        sup.on_socket_connected("home", &next, None, 3_200);
        assert_closes(&mut sup, &socket, SocketEvictionReason::RaceLost);
    }
}

#[test]
fn a_racer_that_fails_beside_a_suspect_socket_puts_no_route_on_cooldown() {
    let (mut sup, _) = connected_single(1_000);
    sup.on_foreground_wake(3_000);
    let racer = dial(&mut sup, "home", vec![lan()], 3_100);
    sup.on_socket_closed("home", &racer, Some(1006), "no route".into(), 3_200);
    let _ = sup.take_commands();
    let again = sup.request_connect("home", vec![lan()], 3_300);
    assert_eq!(again.expect("dial again").len(), 1);
}

// ---- 4c. Parallel replacement ----

#[test]
fn a_wake_queues_the_replacement_after_one_second_and_only_once() {
    let (mut sup, _) = connected(1_000);
    sleep(&mut sup, 2_000);
    sup.on_foreground_wake(60_000);
    assert!(dials(&sup.take_commands()).is_empty());
    sup.tick(60_999);
    assert!(dials(&sup.take_commands()).is_empty());
    assert_eq!(sup.next_deadline_ms(60_999), Some(61_000));
    sup.tick(61_000);
    let dialed = dials(&sup.take_commands());
    assert_eq!(dialed.len(), 1);
    assert!(dialed[0].1, "marked as a race");
    assert_eq!(sup.active_socket_count(), 2);
    sup.tick(61_500);
    assert!(sup.take_commands().is_empty());
}

#[test]
fn a_path_change_queues_the_replacement_at_once_even_beside_an_upload() {
    let (mut sup, socket) = connected(1_000);
    sup.on_inbound_progress("home", &socket, 100, true, 4_900);
    sup.on_network_path_change(5_000);
    assert_eq!(dials(&sup.take_commands()).len(), 1);
}

#[test]
fn no_replacement_beside_a_busy_upload_after_a_wake() {
    let (mut sup, socket) = connected(1_000);
    sup.on_foreground_wake(20_000);
    let _ = sup.take_commands();
    for when in [20_500, 21_000, 30_000, 49_999] {
        sup.on_inbound_progress("home", &socket, when - 1_000, true, when);
        sup.tick(when);
        assert!(dials(&sup.take_commands()).is_empty(), "at {when}");
    }
    sup.on_keepalive_pong("home", &socket, 49_999);
    sup.tick(50_000);
    assert!(is_up(&sup));
}

#[test]
fn without_the_switch_no_dial_is_started() {
    let (mut sup, _) = connected_single(1_000);
    sup.on_network_path_change(5_000);
    sup.tick(6_500);
    assert!(dials(&sup.take_commands()).is_empty());
}

#[test]
fn the_old_socket_stays_until_the_replacement_answers_and_ten_seconds_at_most() {
    let (mut sup, socket) = connected(1_000);
    sup.on_network_path_change(5_000);
    let _ = sup.take_commands();
    run_out(&mut sup, &socket);
    assert!(closes(&sup.take_commands()).is_empty());
    assert_eq!(phase(&sup, 8_500), LinkPhase::Reconnecting);
    sup.tick(18_499);
    assert!(closes(&sup.take_commands()).is_empty());
    assert_eq!(sup.next_deadline_ms(18_499), Some(18_500));
    sup.tick(18_500);
    assert_eq!(closes(&sup.take_commands()).len(), 2, "both end");
    assert_eq!(sup.active_socket_count(), 0);
    assert!(is_reconnecting(&sup));
}

#[test]
fn an_answer_still_saves_the_old_socket_after_the_probe_ran_out() {
    let (mut sup, socket) = connected(1_000);
    sup.on_network_path_change(5_000);
    run_out(&mut sup, &socket);
    let _ = sup.take_commands();
    sup.on_keepalive_pong("home", &socket, 9_000);
    assert_eq!(closes(&sup.take_commands()).len(), 1);
    assert_eq!(phase(&sup, 9_000), LinkPhase::Connected);
}

#[test]
fn a_replacement_that_fails_closes_the_old_socket_only_after_the_probe_ran_out() {
    // Before: nothing happens to the old socket, and no second replacement starts.
    let (mut sup, socket, replacement) = replacing();
    sup.on_socket_closed("home", &replacement, Some(1006), "refused".into(), 5_300);
    sup.tick(7_000);
    assert!(sup.take_commands().is_empty());
    run_out(&mut sup, &socket);
    assert_closes(&mut sup, &socket, SocketEvictionReason::KeepaliveTimeout);

    // After: it closes at once.
    let (mut sup, socket, replacement) = replacing();
    run_out(&mut sup, &socket);
    sup.on_socket_closed("home", &replacement, Some(1006), "refused".into(), 9_000);
    assert_closes(&mut sup, &socket, SocketEvictionReason::KeepaliveTimeout);
    assert!(is_reconnecting(&sup));
}

#[test]
fn a_node_without_a_free_slot_leaves_the_old_socket_its_full_time() {
    let (mut sup, socket, replacement) = replacing();
    run_out(&mut sup, &socket);
    sup.on_socket_closed("home", &replacement, Some(4429), "busy".into(), 9_000);
    sup.tick(18_499);
    assert!(closes(&sup.take_commands()).is_empty());
    sup.tick(18_500);
    assert_eq!(closes(&sup.take_commands()).len(), 1);
}

#[test]
fn the_nodes_4409_for_the_old_socket_keeps_the_replacement() {
    let (mut sup, socket, replacement) = replacing();
    sup.on_socket_closed("home", &socket, Some(4409), "replaced".into(), 5_400);
    assert!(sup.take_commands().is_empty(), "nothing is cancelled");
    assert!(matches!(
        sup.host_state("home"),
        GovernorHostState::Connecting { socket_id, .. } if socket_id == replacement
    ));
    assert_eq!(sup.active_socket_count(), 1);
    sup.on_socket_connected("home", &replacement, None, 5_450);
    assert!(is_up(&sup));
    assert_eq!(sup.active_socket_count(), 1);
}

#[test]
fn a_4430_on_the_replacement_keeps_the_old_socket_and_forbids_another() {
    let (mut sup, socket, replacement) = replacing();
    sup.on_socket_closed("home", &replacement, Some(4430), "cap".into(), 5_300);
    sup.on_keepalive_pong("home", &socket, 5_400);
    sup.on_network_path_change(6_000);
    assert!(dials(&sup.take_commands()).is_empty());
    assert!(is_up(&sup));
}

#[test]
fn an_occupied_racer_slot_gets_no_replacement() {
    let (mut sup, _) = connected(1_000);
    let peer = connect(&mut sup, "peer", 1_100);
    let upgrade = dial(&mut sup, "peer", vec![lan()], 30_000);
    let _ = sup.take_commands();
    sup.on_foreground_wake(31_000);
    sup.tick(32_000);
    let cmds = sup.take_commands();
    assert!(dials(&cmds).is_empty(), "{cmds:?}");
    let closed = closes(&cmds);
    assert!(!closed.iter().any(|(id, _)| *id == upgrade || *id == peer));
}

#[test]
fn the_background_takes_the_replacement_and_the_probe_back() {
    let (mut sup, socket, replacement) = replacing();
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 5_500);
    assert_closes(&mut sup, &replacement, SocketEvictionReason::Background);
    assert_eq!(sup.active_socket_count(), 1);
    sup.on_foreground_wake(60_000);
    sup.tick(60_000);
    assert!(closes(&sup.take_commands()).is_empty());
    sup.on_keepalive_pong("home", &socket, 60_100);
    assert!(is_up(&sup));
}

// ---- 5. Battery ----

#[test]
fn the_background_sends_no_ping_for_hours() {
    let (mut sup, _) = connected(1_000);
    sleep(&mut sup, 2_000);
    for minute in 1..=180 {
        sup.tick(2_000 + minute * 60_000);
    }
    assert!(!sup.take_commands().iter().any(is_ping));
    assert_eq!(sup.stats().keepalive_pings_sent, 0);
}

#[test]
fn the_switch_falls_back_to_the_configured_interval_when_the_window_is_hidden() {
    let (mut sup, _) = connected(1_000);
    sup.set_tab_visible(false);
    let _ = sup.take_commands();
    sup.tick(45_999);
    assert!(!sup.take_commands().iter().any(is_ping));
    sup.tick(46_000);
    assert!(sup.take_commands().iter().any(is_ping));
}

/// The answer to a ping from the old path says nothing about the new one, so the app gets a new question to send. The first
/// deadline stays.
#[test]
fn a_path_change_during_a_check_asks_again_and_keeps_the_deadline() {
    let (mut sup, socket) = connected_single(1_000);
    sup.on_foreground_wake(60_000);
    assert_eq!(probes(&sup.take_commands()), 1);
    sup.on_network_path_change(60_080);
    assert_eq!(probes(&sup.take_commands()), 1, "a new question");
    let seen = run(&mut sup, 60_080, 70_000, Some((&socket, 60_000)));
    assert_eq!(at(&seen, is_timeout), 63_500);

    // The same when the ping before was the core's own.
    let (mut sup, _) = connected_single(1_000);
    sup.tick(11_000);
    sup.on_network_path_change(11_050);
    assert_eq!(probes(&sup.take_commands()), 1);
}
