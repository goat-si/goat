//! Deterministic zero-sleep unit tests for `fold_machine_interest`, one-hop demand folding
//! (`MAX_ACTIVE_MOBILE_SOCKETS = 2`), idle/switch-grace/background deadlines, and failback probe
//! slot sharing across multi-machine thread/bot/library focus changes.

use crate::contracts::AppLifecyclePhase;

use super::{
    CatalogHostInput, ConnectionSupervisor, DIRECT_SOCKET_BACKGROUND_CLOSE_MS,
    DIRECT_SOCKET_LAN_IDLE_CLOSE_MS, DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS,
    DIRECT_SOCKET_SWITCH_GRACE_MS, DirectAddressHint, DrainState, HUB_FAILBACK_PROBE_BASE_MS,
    HUB_FAILOVER_GRACE_MS, HostRole, HubHealth, MAX_ACTIVE_MOBILE_SOCKETS, MachineConnectionKind,
    MachineInterestInput, MachineInterestLevel, MobileInterestTab, PeerReachability, RouteKind,
    RoutePreference, SocketEvictionReason, SocketRole, SocketTargetReason, SupervisorConfig,
    fold_machine_interest_levels,
};

fn seed_host(sup: &mut ConnectionSupervisor, id: &str, lan: bool, is_hub: bool) {
    let direct_addresses = if lan {
        vec![DirectAddressHint {
            address: "192.168.1.40".into(),
            port: 8443,
            route_kind: RouteKind::DirectLan,
            observed_at_ms: 1_000,
        }]
    } else {
        vec![]
    };
    sup.upsert_host(CatalogHostInput {
        environment_id: id.into(),
        display_name: format!("Machine {id}"),
        role: if is_hub {
            HostRole::Primary
        } else {
            HostRole::Linked
        },
        connection_kind: MachineConnectionKind::Pen,
        is_hub,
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
fn fold_machine_interest_levels_matches_rn_focus_visible_summary_and_hidden_rules() {
    assert_eq!(
        fold_machine_interest_levels(&[], false),
        MachineInterestLevel::Summary
    );
    assert_eq!(
        fold_machine_interest_levels(&[MachineInterestLevel::Visible], false),
        MachineInterestLevel::Visible
    );
    assert_eq!(
        fold_machine_interest_levels(
            &[
                MachineInterestLevel::Summary,
                MachineInterestLevel::Visible,
                MachineInterestLevel::Focus,
                MachineInterestLevel::Visible,
            ],
            false
        ),
        MachineInterestLevel::Focus
    );
    // Hidden/backgrounded client ALWAYS demotes to Summary.
    assert_eq!(
        fold_machine_interest_levels(
            &[MachineInterestLevel::Focus, MachineInterestLevel::Visible],
            true
        ),
        MachineInterestLevel::Summary
    );
}

#[test]
fn fold_machine_interest_enforces_one_hop_cap_across_bots_threads_library_and_focus_changes() {
    let mut sup = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup, "home", false, true);
    seed_host(&mut sup, "peer-relay", false, false);
    seed_host(&mut sup, "peer-lan", true, false);
    seed_host(&mut sup, "peer-idle", false, false);
    sup.set_home_host(Some("home".into()));

    // 1. Bots / Inbox / Library tabs want ONLY Home Hub (no peer socket).
    for tab in [
        MobileInterestTab::Bots,
        MobileInterestTab::Inbox,
        MobileInterestTab::Library,
    ] {
        let plan = sup
            .fold_machine_interest(
                MachineInterestInput {
                    tab,
                    persisted_focused_environment_id: Some("peer-relay".into()),
                    visible_environment_ids: vec!["peer-relay".into(), "peer-lan".into()],
                    ..MachineInterestInput::default()
                },
                1_000,
            )
            .expect("fold");
        assert_eq!(plan.max_active_sockets, MAX_ACTIVE_MOBILE_SOCKETS);
        assert_eq!(plan.home_hub_id.as_deref(), Some("home"));
        assert_eq!(plan.direct_peer_id, None);
        assert_eq!(plan.active_targets.len(), 1);
        assert_eq!(plan.active_targets[0].role, SocketRole::Home);
        assert_eq!(plan.active_targets[0].environment_id, "home");

        // Visible machines still fold to Visible while unfocused peers stay Summary.
        let relay_lvl = plan
            .machine_interests
            .iter()
            .find(|m| m.environment_id == "peer-relay")
            .expect("peer-relay");
        assert_eq!(relay_lvl.level, MachineInterestLevel::Visible);
        assert!(!relay_lvl.open_machine);
        let idle_lvl = plan
            .machine_interests
            .iter()
            .find(|m| m.environment_id == "peer-idle")
            .expect("peer-idle");
        assert_eq!(idle_lvl.level, MachineInterestLevel::Summary);
    }

    // 2. Switching to Threads tab dials persisted focus (peer-relay) on Socket #2 with 60s relay idle.
    let threads_plan = sup
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Threads,
                persisted_focused_environment_id: Some("peer-relay".into()),
                visible_environment_ids: vec!["peer-lan".into()],
                ..MachineInterestInput::default()
            },
            2_000,
        )
        .expect("threads");
    assert_eq!(threads_plan.active_targets.len(), 2);
    assert_eq!(threads_plan.direct_peer_id.as_deref(), Some("peer-relay"));
    assert_eq!(
        threads_plan.direct_release_deadline_ms,
        Some(2_000 + DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS)
    );
    assert_eq!(
        threads_plan.direct_release_reason,
        Some(SocketEvictionReason::Idle)
    );
    let focused_entry = threads_plan
        .machine_interests
        .iter()
        .find(|m| m.environment_id == "peer-relay")
        .expect("focused");
    assert_eq!(focused_entry.level, MachineInterestLevel::Focus);
    assert!(focused_entry.open_machine);

    // 3. Opening a Library/Thread/Bot screen bound to peer-lan immediately replaces peer-relay (never > 2 sockets)
    //    and uses 300s LAN idle deadline!
    let route_plan = sup
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Library,
                route_environment_id: Some("peer-lan".into()),
                persisted_focused_environment_id: Some("peer-relay".into()),
                ..MachineInterestInput::default()
            },
            5_000,
        )
        .expect("route peer-lan");
    assert_eq!(route_plan.active_targets.len(), 2);
    assert_eq!(route_plan.direct_peer_id.as_deref(), Some("peer-lan"));
    assert_eq!(route_plan.evict_environment_ids, vec!["peer-relay"]);
    assert_eq!(
        route_plan.direct_release_deadline_ms,
        Some(5_000 + DIRECT_SOCKET_LAN_IDLE_CLOSE_MS)
    );

    // 4. Switching focus to a thread on Home Hub starts 15s switch-grace on peer-lan!
    let home_thread_plan = sup
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Threads,
                route_environment_id: Some("home".into()),
                ..MachineInterestInput::default()
            },
            10_000,
        )
        .expect("route home");
    assert_eq!(home_thread_plan.active_targets.len(), 2);
    assert_eq!(home_thread_plan.direct_peer_id.as_deref(), Some("peer-lan"));
    assert_eq!(
        home_thread_plan.active_targets[1].reason,
        SocketTargetReason::LingeringPeer
    );
    assert_eq!(
        home_thread_plan.direct_release_deadline_ms,
        Some(10_000 + DIRECT_SOCKET_SWITCH_GRACE_MS)
    );
    assert_eq!(
        home_thread_plan.direct_release_reason,
        Some(SocketEvictionReason::SwitchGrace)
    );

    // Repeated UI re-render before deadline MUST NOT push the switch-grace deadline forward!
    let rerender = sup
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Threads,
                route_environment_id: Some("home".into()),
                ..MachineInterestInput::default()
            },
            18_000,
        )
        .expect("rerender");
    assert_eq!(
        rerender.direct_release_deadline_ms,
        Some(10_000 + DIRECT_SOCKET_SWITCH_GRACE_MS)
    );

    // At 10_000 + 15_000, switch-grace expires and evicts peer-lan cleanly!
    let expired = sup
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Threads,
                route_environment_id: Some("home".into()),
                ..MachineInterestInput::default()
            },
            10_000 + DIRECT_SOCKET_SWITCH_GRACE_MS,
        )
        .expect("expired");
    assert_eq!(expired.active_targets.len(), 1);
    assert_eq!(expired.direct_peer_id, None);
    assert_eq!(expired.evict_environment_ids, vec!["peer-lan"]);
}

#[test]
fn fold_machine_interest_handles_settings_idle_background_clear_and_failback_probe_sharing() {
    let mut sup = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup, "pro", false, true);
    seed_host(&mut sup, "studio", false, false);
    seed_host(&mut sup, "mini", false, false);

    // Set up failover with explicit candidate order [pro, studio, mini]: pro down -> studio active standby healthy.
    sup.set_hub_failover_candidates(
        Some("pro".into()),
        vec![
            super::HubCandidate {
                environment_id: "pro".into(),
                desktop_class: true,
                standby: true,
            },
            super::HubCandidate {
                environment_id: "studio".into(),
                desktop_class: true,
                standby: true,
            },
            super::HubCandidate {
                environment_id: "mini".into(),
                desktop_class: true,
                standby: true,
            },
        ],
        0,
    )
    .expect("candidates");
    sup.report_hub_health("pro", HubHealth::Down, 0);
    sup.tick(HUB_FAILOVER_GRACE_MS);
    sup.report_hub_health("studio", HubHealth::Healthy, HUB_FAILOVER_GRACE_MS);
    assert_eq!(
        sup.hub_failover_state().active_hub_id.as_deref(),
        Some("studio")
    );

    // User opens mini on Threads -> Socket #1 = studio (FailoverStandby), Socket #2 = mini (FocusedPeer).
    // Failback probe is suppressed while Socket #2 serves mini!
    let t_probe_due = HUB_FAILOVER_GRACE_MS + HUB_FAILBACK_PROBE_BASE_MS;
    let with_peer = sup
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Threads,
                route_environment_id: Some("mini".into()),
                ..MachineInterestInput::default()
            },
            t_probe_due,
        )
        .expect("with peer");
    assert_eq!(with_peer.active_targets.len(), 2);
    assert_eq!(with_peer.active_targets[0].environment_id, "studio");
    assert_eq!(
        with_peer.active_targets[0].reason,
        SocketTargetReason::FailoverStandby
    );
    assert_eq!(with_peer.active_targets[1].environment_id, "mini");
    assert_eq!(
        with_peer.active_targets[1].reason,
        SocketTargetReason::FocusedPeer
    );
    assert_eq!(with_peer.failback_probe_id, None);

    // Opening Settings over Threads starts idle lingering on mini.
    let settings_open = sup
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Threads,
                settings_open: true,
                persisted_focused_environment_id: Some("mini".into()),
                ..MachineInterestInput::default()
            },
            t_probe_due + 1_000,
        )
        .expect("settings open");
    assert_eq!(settings_open.direct_peer_id.as_deref(), Some("mini"));
    assert_eq!(
        settings_open.direct_release_reason,
        Some(SocketEvictionReason::Idle)
    );

    // Explicit clear_direct_peer releases mini immediately, freeing Socket #2 for overdue failback probe of pro!
    let cleared = sup
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Bots,
                clear_direct_peer: true,
                ..MachineInterestInput::default()
            },
            t_probe_due + 2_000,
        )
        .expect("clear");
    assert_eq!(cleared.evict_environment_ids, vec!["mini"]);
    assert_eq!(cleared.active_targets.len(), 2);
    assert_eq!(cleared.active_targets[0].environment_id, "studio");
    assert_eq!(cleared.active_targets[1].environment_id, "pro");
    assert_eq!(
        cleared.active_targets[1].reason,
        SocketTargetReason::FailbackProbe
    );
    assert_eq!(cleared.failback_probe_id.as_deref(), Some("pro"));

    // Backgrounding demotes ALL machine interests to Summary and arms 30s background close on direct peer.
    let peer_again = sup
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Threads,
                route_environment_id: Some("mini".into()),
                visible_environment_ids: vec!["pro".into()],
                ..MachineInterestInput::default()
            },
            t_probe_due + 3_000,
        )
        .expect("peer again");
    assert_eq!(peer_again.direct_peer_id.as_deref(), Some("mini"));

    sup.set_lifecycle_phase(AppLifecyclePhase::Background, t_probe_due + 4_000);
    let bg_plan = sup
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Threads,
                route_environment_id: Some("mini".into()),
                visible_environment_ids: vec!["pro".into()],
                ..MachineInterestInput::default()
            },
            t_probe_due + 4_000,
        )
        .expect("bg plan");
    assert!(
        bg_plan
            .machine_interests
            .iter()
            .all(|m| m.level == MachineInterestLevel::Summary && !m.open_machine)
    );
    assert_eq!(
        bg_plan.direct_release_deadline_ms,
        Some(t_probe_due + 4_000 + DIRECT_SOCKET_BACKGROUND_CLOSE_MS)
    );
    assert_eq!(
        bg_plan.direct_release_reason,
        Some(SocketEvictionReason::Background)
    );

    // At +30s in background, mini is evicted cleanly.
    let bg_expired = sup
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Threads,
                route_environment_id: Some("mini".into()),
                ..MachineInterestInput::default()
            },
            t_probe_due + 4_000 + DIRECT_SOCKET_BACKGROUND_CLOSE_MS,
        )
        .expect("bg expired");
    assert_eq!(bg_expired.direct_peer_id, None);
    assert_eq!(bg_expired.evict_environment_ids, vec!["mini"]);
    assert_eq!(bg_expired.active_targets.len(), 1);
}

#[test]
fn fold_machine_interest_respects_single_socket_cap_and_dedups_when_peer_equals_home() {
    let mut sup = ConnectionSupervisor::new(SupervisorConfig {
        max_active_sockets: 1,
        ..SupervisorConfig::default()
    })
    .expect("single-socket config");
    seed_host(&mut sup, "home", false, true);
    seed_host(&mut sup, "peer", false, false);
    sup.set_home_host(Some("home".into()));

    let plan = sup
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Threads,
                route_environment_id: Some("peer".into()),
                ..MachineInterestInput::default()
            },
            1_000,
        )
        .expect("single cap");
    assert_eq!(plan.active_targets.len(), 1);
    assert_eq!(plan.active_targets[0].environment_id, "home");
    assert_eq!(plan.direct_peer_id, None);

    // Default 2-socket supervisor never duplicates Home Hub when route points to Home Hub.
    let mut sup2 = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup2, "home", false, true);
    sup2.set_home_host(Some("home".into()));
    let home_plan = sup2
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Threads,
                route_environment_id: Some("home".into()),
                ..MachineInterestInput::default()
            },
            1_000,
        )
        .expect("home route");
    assert_eq!(home_plan.active_targets.len(), 1);
    assert_eq!(home_plan.home_hub_id.as_deref(), Some("home"));
    assert_eq!(home_plan.direct_peer_id, None);
}

#[test]
fn cgate_r1_p1_3_p1_4_and_p2_1_to_p2_3_fold_regressions() {
    // 1. P1-3: Repeated folds (foreground & background) must NOT reset governor direct_timer.
    let mut sup = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup, "home", false, true);
    seed_host(&mut sup, "peer-relay", false, false);
    seed_host(&mut sup, "peer-lan", true, false);
    sup.upsert_host(CatalogHostInput {
        environment_id: "disabled-peer".into(),
        display_name: "Disabled".into(),
        role: HostRole::Linked,
        connection_kind: MachineConnectionKind::Pen,
        is_hub: false,
        enabled: false,
        reachability: PeerReachability::Reachable,
        server_version: None,
        drain_state: DrainState::Active,
        route_preference: RoutePreference::Auto,
        direct_addresses: vec![],
        last_seen_ms: None,
    })
    .expect("disabled host");
    sup.set_home_host(Some("home".into()));

    let p_s = sup
        .request_connect("peer-relay", vec![], 2_000)
        .expect("dial peer");
    sup.on_socket_connected("peer-relay", &p_s[0], Some(20), 2_000);
    let threads_in = MachineInterestInput {
        tab: MobileInterestTab::Threads,
        route_environment_id: Some("peer-relay".into()),
        visible_environment_ids: vec!["disabled-peer".into()],
        ..MachineInterestInput::default()
    };
    let p1 = sup
        .fold_machine_interest(threads_in.clone(), 2_000)
        .expect("f1");
    // P2-2: disabled catalog host in visible_environment_ids must NOT receive Visible interest.
    assert!(
        !p1.machine_interests
            .iter()
            .any(|m| m.environment_id == "disabled-peer")
    );
    // Repeated folds at 30_000 & 50_000 must NOT extend governor's 62_000 idle deadline.
    let _ = sup
        .fold_machine_interest(threads_in.clone(), 30_000)
        .expect("f2");
    let _ = sup
        .fold_machine_interest(threads_in.clone(), 50_000)
        .expect("f3");
    sup.tick(2_000 + DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS);
    assert_eq!(sup.active_socket_count(), 0);

    // 2. P1-4 + P2-3: Threads -> Bots (60s idle expiry via tick) -> fold surfaces eviction ->
    //    returning to Threads redials persisted_focused_environment_id!
    let mut sup2 = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup2, "home", false, true);
    seed_host(&mut sup2, "peer-a", false, false);
    sup2.set_home_host(Some("home".into()));

    let enter_threads = MachineInterestInput {
        tab: MobileInterestTab::Threads,
        persisted_focused_environment_id: Some("peer-a".into()),
        ..MachineInterestInput::default()
    };
    let leave_bots = MachineInterestInput {
        tab: MobileInterestTab::Bots,
        persisted_focused_environment_id: Some("peer-a".into()),
        ..MachineInterestInput::default()
    };
    let t0 = sup2
        .fold_machine_interest(enter_threads.clone(), 1_000)
        .expect("t0");
    assert_eq!(t0.direct_peer_id.as_deref(), Some("peer-a"));
    let t1 = sup2
        .fold_machine_interest(leave_bots.clone(), 2_000)
        .expect("t1");
    assert_eq!(t1.direct_peer_id.as_deref(), Some("peer-a"));
    // Expire via tick(), then fold on Bots -> P2-3 surfaces "peer-a" in evict_environment_ids!
    sup2.tick(2_000 + DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS);
    let after_tick = sup2
        .fold_machine_interest(leave_bots, 2_000 + DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS + 1)
        .expect("after tick");
    assert_eq!(after_tick.direct_peer_id, None);
    assert_eq!(after_tick.evict_environment_ids, vec!["peer-a"]);
    // Returning to Threads MUST redial persisted focus "peer-a" (P1-4)!
    let back_threads = sup2
        .fold_machine_interest(
            enter_threads,
            2_000 + DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS + 100,
        )
        .expect("back threads");
    assert_eq!(back_threads.direct_peer_id.as_deref(), Some("peer-a"));

    // P1-4: input.hidden true -> false clears background-expired suppression.
    let mut hidden_in = MachineInterestInput {
        tab: MobileInterestTab::Threads,
        route_environment_id: Some("peer-a".into()),
        hidden: true,
        ..MachineInterestInput::default()
    };
    let _ = sup2
        .fold_machine_interest(hidden_in.clone(), 100_000)
        .expect("h1");
    let expired_h = sup2
        .fold_machine_interest(
            hidden_in.clone(),
            100_000 + DIRECT_SOCKET_BACKGROUND_CLOSE_MS,
        )
        .expect("h2");
    assert_eq!(expired_h.direct_peer_id, None);
    hidden_in.hidden = false;
    let restored = sup2
        .fold_machine_interest(hidden_in, 100_000 + DIRECT_SOCKET_BACKGROUND_CLOSE_MS + 100)
        .expect("h3");
    assert_eq!(restored.direct_peer_id.as_deref(), Some("peer-a"));

    // 3. P2-1 + P2-2: SwitchGrace is NOT extended when navigating to Bots, lingering peer demotes to Summary,
    //    and explicit_peers_only releases immediately when explicit_peer_id becomes None.
    let mut sup3 = ConnectionSupervisor::with_default_config();
    seed_host(&mut sup3, "home", false, true);
    seed_host(&mut sup3, "peer-lan", true, false);
    sup3.set_home_host(Some("home".into()));

    let _ = sup3
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Threads,
                route_environment_id: Some("peer-lan".into()),
                ..MachineInterestInput::default()
            },
            1_000,
        )
        .expect("open lan");
    // Focus home -> 15s SwitchGrace (deadline = 25_000), and peer-lan demotes immediately to Summary (P2-2).
    let grace = sup3
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Threads,
                route_environment_id: Some("home".into()),
                ..MachineInterestInput::default()
            },
            10_000,
        )
        .expect("grace");
    assert_eq!(
        grace.direct_release_deadline_ms,
        Some(10_000 + DIRECT_SOCKET_SWITCH_GRACE_MS)
    );
    let lan_interest = grace
        .machine_interests
        .iter()
        .find(|m| m.environment_id == "peer-lan")
        .expect("lan interest");
    assert_eq!(lan_interest.level, MachineInterestLevel::Summary);

    // Navigating to Bots at t=20_000 MUST preserve tighter SwitchGrace deadline (25_000), NOT extend to 320_000!
    let bots_tight = sup3
        .fold_machine_interest(
            MachineInterestInput {
                tab: MobileInterestTab::Bots,
                ..MachineInterestInput::default()
            },
            20_000,
        )
        .expect("bots tight");
    assert_eq!(
        bots_tight.direct_release_deadline_ms,
        Some(10_000 + DIRECT_SOCKET_SWITCH_GRACE_MS)
    );
    assert_eq!(
        bots_tight.direct_release_reason,
        Some(SocketEvictionReason::SwitchGrace)
    );

    // explicit_peers_only: peer-lan -> home (SwitchGrace) -> None releases immediately (P2-1).
    let _ = sup3
        .fold_machine_interest(
            MachineInterestInput {
                explicit_peers_only: true,
                explicit_peer_id: Some("peer-lan".into()),
                ..MachineInterestInput::default()
            },
            30_000,
        )
        .expect("exp lan");
    let _ = sup3
        .fold_machine_interest(
            MachineInterestInput {
                explicit_peers_only: true,
                explicit_peer_id: Some("home".into()),
                ..MachineInterestInput::default()
            },
            31_000,
        )
        .expect("exp home");
    let exp_none = sup3
        .fold_machine_interest(
            MachineInterestInput {
                explicit_peers_only: true,
                explicit_peer_id: None,
                ..MachineInterestInput::default()
            },
            32_000,
        )
        .expect("exp none");
    assert_eq!(exp_none.direct_peer_id, None);
    assert_eq!(exp_none.evict_environment_ids, vec!["peer-lan"]);
}
