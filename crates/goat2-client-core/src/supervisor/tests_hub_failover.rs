//! Deterministic zero-sleep unit tests for cross-host Hub failover, standby promotion,
//! remove-home-hub promotion, failback probing, and RN `hubFailover.ts` 1:1 parity.

use std::collections::BTreeMap;

use crate::contracts::{AppLifecyclePhase, ClientSurface};

use super::{
    CatalogHostInput, ConnectionSupervisor, DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS, DrainState,
    GovernorHostState, HUB_FAILBACK_PROBE_BASE_MS, HUB_FAILBACK_STABLE_MS, HUB_FAILOVER_GRACE_MS,
    HostRole, HubCandidate, HubFailoverConfig, HubFailoverMachine, HubFailoverReason,
    HubFailoverState, HubHealth, KEEPALIVE_MOBILE_QUIET_INTERVAL_MS, KEEPALIVE_PONG_TIMEOUT_MS,
    MAX_ACTIVE_MOBILE_SOCKETS, MachineConnectionKind, NetworkConnectivity, PeerReachability,
    RoutePreference, SocketEventDisposition, SupervisorEvent, hub_health_from_governor,
    order_hub_candidates,
};

fn desktop(id: &str) -> HubCandidate {
    HubCandidate {
        environment_id: id.into(),
        desktop_class: true,
        standby: true,
    }
}

fn seed_host(sup: &mut ConnectionSupervisor, id: &str, kind: MachineConnectionKind, is_hub: bool) {
    sup.upsert_host(CatalogHostInput {
        environment_id: id.into(),
        display_name: format!("Host {id}"),
        role: if is_hub {
            HostRole::Primary
        } else {
            HostRole::Linked
        },
        connection_kind: kind,
        is_hub,
        enabled: true,
        reachability: PeerReachability::Reachable,
        server_version: Some("0.2.0".into()),
        drain_state: DrainState::Active,
        route_preference: RoutePreference::Auto,
        direct_addresses: vec![],
        last_seen_ms: Some(1_000),
    })
    .expect("upsert host");
}

fn connected_machine() -> HubFailoverMachine {
    let mut hf = HubFailoverMachine::default();
    hf.set_candidates(
        Some("pro".into()),
        vec![desktop("pro"), desktop("studio"), desktop("mini")],
        0,
    )
    .expect("candidates");
    hf.report_health("pro", HubHealth::Healthy, 0);
    hf
}

#[test]
fn hub_failover_stays_on_healthy_preferred_and_respects_grace_window() {
    let mut hf = connected_machine();
    hf.tick(10 * 60_000);
    assert_eq!(
        *hf.state(),
        HubFailoverState {
            preferred_hub_id: Some("pro".into()),
            active_hub_id: Some("pro".into()),
            failed_over: false,
            failover_reason: None,
            standby_candidates: vec!["studio".into(), "mini".into()],
            failback_probe_id: None,
        }
    );

    // Down shorter than grace does not move, and recovery resets the grace clock.
    hf.report_health("pro", HubHealth::Down, 1_000);
    assert_eq!(
        hf.next_deadline_ms(1_000),
        Some(1_000 + HUB_FAILOVER_GRACE_MS)
    );
    hf.tick(1_000 + HUB_FAILOVER_GRACE_MS - 1);
    assert_eq!(hf.state().active_hub_id.as_deref(), Some("pro"));
    assert!(!hf.state().failed_over);

    hf.report_health("pro", HubHealth::Healthy, 1_000 + HUB_FAILOVER_GRACE_MS - 1);
    hf.report_health("pro", HubHealth::Down, 20_000);
    hf.tick(20_000 + HUB_FAILOVER_GRACE_MS - 1);
    assert!(!hf.state().failed_over);

    // At exact grace expiry, first standby is promoted.
    hf.tick(20_000 + HUB_FAILOVER_GRACE_MS);
    assert_eq!(hf.state().active_hub_id.as_deref(), Some("studio"));
    assert!(hf.state().failed_over);
    assert_eq!(
        hf.state().failover_reason,
        Some(HubFailoverReason::PreferredUnreachable)
    );
}

#[test]
fn hub_failover_cascades_across_standbys_and_backs_off_when_all_fail() {
    let mut hf = connected_machine();
    hf.report_health("pro", HubHealth::Down, 0);
    hf.tick(HUB_FAILOVER_GRACE_MS);
    assert_eq!(hf.state().active_hub_id.as_deref(), Some("studio"));

    // Promoted standby never answers -> cascades to mini after one more grace window.
    hf.tick(2 * HUB_FAILOVER_GRACE_MS - 1);
    assert_eq!(hf.state().active_hub_id.as_deref(), Some("studio"));
    hf.tick(2 * HUB_FAILOVER_GRACE_MS);
    assert_eq!(hf.state().active_hub_id.as_deref(), Some("mini"));
    assert_eq!(
        hf.state().failover_reason,
        Some(HubFailoverReason::StandbyUnreachable)
    );

    // Walk 600 s with every host down: backoff prevents cycling storms and obeys <= 2 sockets.
    let mut switches = vec![HUB_FAILOVER_GRACE_MS, 2 * HUB_FAILOVER_GRACE_MS];
    let mut active = hf.state().active_hub_id.clone();
    let mut ms = 2 * HUB_FAILOVER_GRACE_MS;
    while ms <= 600_000 {
        ms += 250;
        hf.tick(ms);
        let st = hf.state();
        let wanted = [st.active_hub_id.as_deref(), st.failback_probe_id.as_deref()]
            .into_iter()
            .flatten()
            .count();
        assert!(wanted <= MAX_ACTIVE_MOBILE_SOCKETS as usize);
        if st.active_hub_id != active {
            switches.push(ms);
            active = st.active_hub_id.clone();
        }
    }
    assert_eq!(&switches[..3], &[10_000, 20_000, 30_000]);
    assert!(switches.len() < 15);
    assert!(switches.iter().filter(|&&t| t > 300_000).count() <= 4);
}

#[test]
fn hub_failover_clean_failback_sticky_standby_and_probe_backoff_with_slot_yield() {
    let mut hf = connected_machine();
    hf.report_health("pro", HubHealth::Down, 0);
    hf.tick(HUB_FAILOVER_GRACE_MS);
    hf.report_health("studio", HubHealth::Healthy, HUB_FAILOVER_GRACE_MS);

    // Brief preferred flap does not cause premature failback.
    hf.report_health("pro", HubHealth::Healthy, 20_000);
    hf.tick(20_000 + HUB_FAILBACK_STABLE_MS - 1);
    assert_eq!(hf.state().active_hub_id.as_deref(), Some("studio"));
    assert!(hf.state().failed_over);
    hf.report_health("pro", HubHealth::Down, 20_000 + HUB_FAILBACK_STABLE_MS - 1);
    hf.tick(60_000);
    assert_eq!(hf.state().active_hub_id.as_deref(), Some("studio"));

    // Probe schedule: waits base 60s, runs for grace 10s, misses once -> doubles to 120s.
    let mut hf2 = connected_machine();
    hf2.report_health("pro", HubHealth::Down, 0);
    hf2.tick(HUB_FAILOVER_GRACE_MS);
    hf2.report_health("studio", HubHealth::Healthy, HUB_FAILOVER_GRACE_MS);
    let healthy_at = HUB_FAILOVER_GRACE_MS;

    hf2.tick(healthy_at + HUB_FAILBACK_PROBE_BASE_MS - 1);
    assert_eq!(hf2.state().failback_probe_id, None);
    hf2.tick(healthy_at + HUB_FAILBACK_PROBE_BASE_MS);
    assert_eq!(hf2.state().failback_probe_id.as_deref(), Some("pro"));

    let first_end = healthy_at + HUB_FAILBACK_PROBE_BASE_MS + HUB_FAILOVER_GRACE_MS;
    hf2.tick(first_end);
    assert_eq!(hf2.state().failback_probe_id, None);
    hf2.tick(first_end + HUB_FAILBACK_PROBE_BASE_MS);
    assert_eq!(hf2.state().failback_probe_id, None);
    let second_probe_at = first_end + 2 * HUB_FAILBACK_PROBE_BASE_MS;
    hf2.tick(second_probe_at);
    assert_eq!(hf2.state().failback_probe_id.as_deref(), Some("pro"));

    // Preferred recovers during probe and stays healthy for 15s -> clean failback!
    hf2.report_health("pro", HubHealth::Healthy, second_probe_at + 1_000);
    hf2.tick(second_probe_at + 1_000 + HUB_FAILBACK_STABLE_MS);
    assert_eq!(hf2.state().active_hub_id.as_deref(), Some("pro"));
    assert!(!hf2.state().failed_over);
    assert_eq!(hf2.state().failover_reason, None);
    assert_eq!(hf2.state().failback_probe_id, None);

    // Yielding peer slot suppresses probes without counting misses; freeing runs overdue probe immediately.
    let mut hf3 = connected_machine();
    hf3.report_health("pro", HubHealth::Down, 0);
    hf3.tick(HUB_FAILOVER_GRACE_MS);
    hf3.report_health("studio", HubHealth::Healthy, HUB_FAILOVER_GRACE_MS);
    hf3.set_probe_allowed(false, HUB_FAILOVER_GRACE_MS);
    for step in 1..=60 {
        let now = HUB_FAILOVER_GRACE_MS + step * 30_000;
        hf3.tick(now);
        assert_eq!(hf3.state().failback_probe_id, None);
    }
    assert_eq!(hf3.next_deadline_ms(30 * 60_000), None);
    hf3.set_probe_allowed(true, 30 * 60_000);
    assert_eq!(hf3.state().failback_probe_id.as_deref(), Some("pro"));
    // Cutting an in-flight probe short for a user peer does not count as a miss.
    hf3.set_probe_allowed(false, 30 * 60_000 + 1_000);
    assert_eq!(hf3.state().failback_probe_id, None);
    hf3.set_probe_allowed(true, 30 * 60_000 + 2_000);
    assert_eq!(hf3.state().failback_probe_id.as_deref(), Some("pro"));
}

#[test]
fn hub_failover_offline_pauses_grace_and_candidate_order_and_pruning_match_rn() {
    let mut hf = connected_machine();
    hf.report_health("pro", HubHealth::Paused, 0);
    hf.tick(10 * 60_000);
    assert_eq!(hf.state().active_hub_id.as_deref(), Some("pro"));

    // Back online with failure -> grace starts fresh.
    hf.report_health("pro", HubHealth::Down, 10 * 60_000);
    hf.tick(10 * 60_000 + HUB_FAILOVER_GRACE_MS - 1);
    assert_eq!(hf.state().active_hub_id.as_deref(), Some("pro"));
    hf.tick(10 * 60_000 + HUB_FAILOVER_GRACE_MS);
    assert_eq!(hf.state().active_hub_id.as_deref(), Some("studio"));

    // Candidate order: preferred -> desktopClass by lastHealthyAt DESC -> non-desktop -> catalog order;
    // standby: false is excluded unless it is the preferred hub.
    let relay = HubCandidate {
        environment_id: "relay".into(),
        desktop_class: false,
        standby: true,
    };
    let via_hub = HubCandidate {
        environment_id: "proxied".into(),
        desktop_class: false,
        standby: false,
    };
    let last_healthy = BTreeMap::from([
        ("pro".into(), 100),
        ("studio".into(), 500),
        ("relay".into(), 900),
    ]);
    assert_eq!(
        order_hub_candidates(
            Some("mini"),
            &[
                relay.clone(),
                via_hub.clone(),
                desktop("pro"),
                desktop("studio"),
                desktop("mini"),
            ],
            &last_healthy,
        ),
        vec!["mini", "studio", "pro", "relay"]
    );
    assert_eq!(
        order_hub_candidates(
            Some("proxied"),
            &[desktop("pro"), via_hub],
            &BTreeMap::new(),
        ),
        vec!["proxied", "pro"]
    );

    // Health mapping from governor state.
    assert_eq!(
        hub_health_from_governor(
            &GovernorHostState::Connected {
                socket_id: "s1".into(),
                route_id: "r1".into(),
                route_kind: super::RouteKind::PenRelay,
                connected_at_ms: 0,
                last_activity_at_ms: 0,
            },
            true,
            NetworkConnectivity::Online,
        ),
        HubHealth::Healthy
    );
    assert_eq!(
        hub_health_from_governor(
            &GovernorHostState::Disconnected,
            false,
            NetworkConnectivity::Online,
        ),
        HubHealth::Idle
    );
    assert_eq!(
        hub_health_from_governor(
            &GovernorHostState::Backoff {
                attempt: 1,
                retry_at_ms: 500,
                last_error: "timeout".into(),
            },
            true,
            NetworkConnectivity::Offline,
        ),
        HubHealth::Paused
    );
}

#[test]
fn supervisor_integrated_failover_remove_home_promotion_explicit_promote_and_failback() {
    let mut sup = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup, "pro", MachineConnectionKind::Pen, true);
    seed_host(&mut sup, "studio", MachineConnectionKind::Pen, false);
    seed_host(&mut sup, "mini", MachineConnectionKind::Pen, false);

    // Connect both pro (Home Hub) and studio (healthy peer), then enable hub failover.
    let pro_s = sup.request_connect("pro", vec![], 1_000).expect("dial pro");
    assert_eq!(
        sup.on_socket_connected("pro", &pro_s[0], Some(10), 1_050),
        SocketEventDisposition::Applied
    );
    let st_s = sup
        .request_connect("studio", vec![], 1_100)
        .expect("dial studio");
    assert_eq!(
        sup.on_socket_connected("studio", &st_s[0], Some(15), 1_150),
        SocketEventDisposition::Applied
    );

    let initial = sup
        .set_preferred_hub(Some("pro".into()), 1_200)
        .expect("set preferred");
    assert_eq!(initial.active_hub_id.as_deref(), Some("pro"));
    assert!(!initial.failed_over);
    let _ = sup.drain_events(0);
    let _ = sup.take_commands();

    // 1. Pro disconnects with transport error -> after 10s grace, studio is promoted to active hub!
    sup.on_socket_closed("pro", &pro_s[0], None, "timeout".into(), 2_000);
    sup.tick(2_000 + HUB_FAILOVER_GRACE_MS - 1);
    assert_eq!(
        sup.hub_failover_state().active_hub_id.as_deref(),
        Some("pro")
    );

    sup.tick(2_000 + HUB_FAILOVER_GRACE_MS);
    let failed_over = sup.hub_failover_state();
    assert_eq!(failed_over.active_hub_id.as_deref(), Some("studio"));
    assert!(failed_over.failed_over);
    assert_eq!(
        failed_over.failover_reason,
        Some(HubFailoverReason::PreferredUnreachable)
    );
    assert_eq!(sup.governor.home_host_id(), Some("studio"));
    assert!(sup.stats().failovers_triggered >= 1);

    let events = sup.drain_events(0).events;
    assert!(events.iter().any(|e| matches!(
        e,
        SupervisorEvent::HubFailoverChanged { state }
            if state.active_hub_id.as_deref() == Some("studio") && state.failed_over
    )));

    // 2. Studio connects as Home Hub, then user explicitly promotes studio -> no 10s false failover!
    let st_home = sup
        .request_connect("studio", vec![], 12_500)
        .expect("dial studio home");
    sup.on_socket_connected("studio", &st_home[0], Some(12), 12_600);
    let promoted = sup
        .promote_standby_hub("studio", 13_000)
        .expect("promote studio");
    assert_eq!(promoted.preferred_hub_id.as_deref(), Some("studio"));
    assert_eq!(promoted.active_hub_id.as_deref(), Some("studio"));
    assert!(!promoted.failed_over);
    assert_eq!(sup.hub_failover_next_deadline_ms(13_000), None);
    sup.tick(13_000 + HUB_FAILOVER_GRACE_MS + 5_000);
    assert_eq!(
        sup.hub_failover_state().active_hub_id.as_deref(),
        Some("studio")
    );

    // 3. Remove active Home Hub ("studio") while "mini" is healthy -> immediate promotion to "mini"!
    let mini_s = sup
        .request_connect("mini", vec![], 30_000)
        .expect("dial mini");
    sup.on_socket_connected("mini", &mini_s[0], Some(14), 30_100);
    let _ = sup.drain_events(0);

    assert!(sup.remove_host("studio"));
    let after_remove = sup.hub_failover_state();
    assert_eq!(after_remove.preferred_hub_id, None);
    assert_eq!(after_remove.active_hub_id.as_deref(), Some("mini"));
    assert_eq!(sup.governor.home_host_id(), Some("mini"));
    assert!(sup.drain_events(0).events.iter().any(|e| matches!(
        e,
        SupervisorEvent::HubFailoverChanged { state }
            if state.active_hub_id.as_deref() == Some("mini")
    )));

    // 4. App background pauses failover grace cleanly without false failover.
    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 40_000);
    sup.tick(40_000 + 10 * HUB_FAILOVER_GRACE_MS);
    assert_eq!(
        sup.hub_failover_state().active_hub_id.as_deref(),
        Some("mini")
    );

    // 5. Config validation rejects zero retry/probe base or max < base.
    assert!(
        sup.configure_hub_failover(HubFailoverConfig {
            retry_base_ms: 0,
            ..HubFailoverConfig::default()
        })
        .is_err()
    );
    assert!(
        sup.configure_hub_failover(HubFailoverConfig {
            probe_base_ms: 10_000,
            probe_max_ms: 5_000,
            ..HubFailoverConfig::default()
        })
        .is_err()
    );
}

#[test]
fn cgate_r1_p1_1_keepalive_timeout_and_probe_eviction_sync_hub_failover() {
    let mut sup = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup, "pro", MachineConnectionKind::Pen, true);
    seed_host(&mut sup, "studio", MachineConnectionKind::Pen, false);
    sup.set_hub_failover_candidates(
        Some("pro".into()),
        vec![desktop("pro"), desktop("studio")],
        1_000,
    )
    .expect("candidates");

    // 1. Keepalive pong timeout in tick() drops pro to Backoff -> failover MUST promote studio after 10s grace!
    let pro_s = sup.request_connect("pro", vec![], 1_000).expect("dial pro");
    sup.on_socket_connected("pro", &pro_s[0], Some(10), 1_050);
    let ping_at = 1_050 + KEEPALIVE_MOBILE_QUIET_INTERVAL_MS;
    sup.tick(ping_at);
    let timeout_at = ping_at + KEEPALIVE_PONG_TIMEOUT_MS;
    sup.tick(timeout_at);
    // Late transport close is StaleDropped, yet failover already armed grace at timeout_at.
    assert_eq!(
        sup.on_socket_closed("pro", &pro_s[0], None, "late".into(), timeout_at + 100),
        SocketEventDisposition::StaleDropped
    );
    sup.tick(timeout_at + HUB_FAILOVER_GRACE_MS);
    assert_eq!(
        sup.hub_failover_state().active_hub_id.as_deref(),
        Some("studio")
    );
    assert!(sup.hub_failover_state().failed_over);

    // 2. Studio connects as Home Hub; pro connects on Direct as failback probe, then Direct idle evicts pro
    //    before 15s cool-down -> MUST NOT falsely fail back to disconnected pro!
    let st_s = sup
        .request_connect("studio", vec![], timeout_at + HUB_FAILOVER_GRACE_MS)
        .expect("dial studio");
    let st_conn_at = timeout_at + HUB_FAILOVER_GRACE_MS + 100;
    sup.on_socket_connected("studio", &st_s[0], Some(12), st_conn_at);

    // Shorten failback cool-down > relay idle OR trigger Direct eviction before cool-down via SwitchGrace.
    sup.configure_hub_failover(HubFailoverConfig {
        failback_stable_ms: DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS + 5_000,
        ..HubFailoverConfig::default()
    })
    .expect("cfg");
    let pro_probe = sup
        .request_connect("pro", vec![], st_conn_at + 1_000)
        .expect("probe pro");
    let probe_conn_at = st_conn_at + 1_100;
    sup.on_socket_connected("pro", &pro_probe[0], Some(10), probe_conn_at);
    // Relay idle evicts pro's Direct socket at +60s; 5s later (at +65s), pro MUST NOT fail back!
    sup.tick(probe_conn_at + DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS);
    sup.tick(probe_conn_at + DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS + 10_000);
    assert_eq!(
        sup.hub_failover_state().active_hub_id.as_deref(),
        Some("studio")
    );
    assert!(sup.hub_failover_state().failed_over);
}

#[test]
fn cgate_r1_p1_2_and_p2_4_offline_bg_surface_pauses_failback_catalog_sync_and_sanitizes_health_ids()
{
    let mut sup = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup, "pro", MachineConnectionKind::Pen, true);
    seed_host(&mut sup, "studio", MachineConnectionKind::Pen, false);
    sup.set_hub_failover_candidates(
        Some("pro".into()),
        vec![desktop("pro"), desktop("studio")],
        0,
    )
    .expect("candidates");

    // Fail over to studio and mark both studio & pro healthy, then go Offline BEFORE 15s failback.
    sup.report_hub_health("pro", HubHealth::Down, 0);
    sup.tick(HUB_FAILOVER_GRACE_MS);
    let st_s = sup
        .request_connect("studio", vec![], HUB_FAILOVER_GRACE_MS)
        .expect("studio");
    sup.on_socket_connected("studio", &st_s[0], Some(10), HUB_FAILOVER_GRACE_MS);
    sup.report_hub_health("pro", HubHealth::Healthy, 20_000);

    // Go offline at 25_000: pauses BOTH studio and pro so failback MUST NOT fire at 35_000!
    sup.set_network_connectivity(NetworkConnectivity::Offline, 25_000);
    assert_eq!(sup.hub_failover_next_deadline_ms(25_000), None);
    // Upserting a catalog host while Offline MUST NOT clear phone_offline and trigger failover/failback!
    seed_host(&mut sup, "mini", MachineConnectionKind::Pen, false);
    sup.tick(45_000);
    assert_eq!(
        sup.hub_failover_state().active_hub_id.as_deref(),
        Some("studio")
    );
    assert!(sup.hub_failover_state().failed_over);

    // Back online, then enter ClientSurface::Background while studio is down -> pauses failover!
    sup.set_network_connectivity(NetworkConnectivity::Online, 50_000);
    sup.report_hub_health("studio", HubHealth::Down, 50_000);
    sup.set_client_surface(ClientSurface::Background, 51_000);
    sup.tick(51_000 + 5 * HUB_FAILOVER_GRACE_MS);
    assert_eq!(
        sup.hub_failover_state().active_hub_id.as_deref(),
        Some("studio")
    );

    // P2-4: report_hub_health trims whitespace and ignores unknown/empty/overlong IDs cleanly.
    sup.set_client_surface(ClientSurface::Workspace, 110_000);
    sup.report_hub_health("   ", HubHealth::Healthy, 110_000);
    sup.report_hub_health("unknown-host", HubHealth::Healthy, 110_000);
    sup.report_hub_health(&"x".repeat(300), HubHealth::Down, 110_000);
    sup.report_hub_health("  pro  ", HubHealth::Healthy, 110_000);
    sup.tick(110_000 + HUB_FAILBACK_STABLE_MS);
    assert_eq!(
        sup.hub_failover_state().active_hub_id.as_deref(),
        Some("pro")
    );
    assert!(!sup.hub_failover_state().failed_over);
}

#[test]
fn a_hub_that_was_closed_in_the_background_keeps_its_role_when_the_app_opens() {
    let mut sup = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup, "pro", MachineConnectionKind::Pen, true);
    seed_host(&mut sup, "studio", MachineConnectionKind::Pen, false);
    sup.set_hub_failover_candidates(
        Some("pro".into()),
        vec![desktop("pro"), desktop("studio")],
        1_000,
    )
    .expect("candidates");
    let sockets = sup.request_connect("pro", vec![], 1_000).expect("dial");
    sup.on_socket_connected("pro", &sockets[0], Some(14), 1_100);
    sup.report_hub_health("pro", HubHealth::Healthy, 1_100);

    sup.set_lifecycle_phase(AppLifecyclePhase::Background, 2_000);
    sup.on_socket_closed("pro", &sockets[0], None, "background".into(), 32_000);
    sup.report_hub_health("pro", HubHealth::Down, 32_000);

    let back = 32_000 + 10 * 60_000;
    sup.set_lifecycle_phase(AppLifecyclePhase::Active, back);
    sup.tick(back + HUB_FAILOVER_GRACE_MS - 1);
    assert_eq!(
        sup.hub_failover_state().active_hub_id.as_deref(),
        Some("pro"),
        "it gets the whole grace to connect again"
    );
    sup.tick(back + 2 * HUB_FAILOVER_GRACE_MS);
    assert_eq!(
        sup.hub_failover_state().active_hub_id.as_deref(),
        Some("studio"),
        "a hub that is really away still hands over"
    );
}
