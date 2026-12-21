//! UniFFI integration tests for cross-host Hub failover, standby promotion, remove-home promotion,
//! and `fold_machine_interest` on [`SupervisorHandle`].

use std::sync::{Arc, Mutex};

use goat2_client_core::supervisor::{
    DIRECT_SOCKET_LAN_IDLE_CLOSE_MS, DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS,
    DIRECT_SOCKET_SWITCH_GRACE_MS, HUB_FAILBACK_PROBE_BASE_MS, HUB_FAILBACK_STABLE_MS,
    HUB_FAILOVER_GRACE_MS, MAX_ACTIVE_MOBILE_SOCKETS,
};

use super::{
    FfiHubCandidate, FfiHubFailoverConfig, FfiHubFailoverReason, FfiHubHealth,
    FfiMachineInterestInput, FfiMachineInterestLevel, FfiMobileInterestTab, FfiSocketTargetReason,
    FfiSupervisorChangeSignal, FfiSupervisorConnectionKind, FfiSupervisorDirectAddressHint,
    FfiSupervisorDrainState, FfiSupervisorError, FfiSupervisorEvent, FfiSupervisorEvictionReason,
    FfiSupervisorHostInput, FfiSupervisorHostRole, FfiSupervisorListenerError,
    FfiSupervisorNetworkConnectivity, FfiSupervisorPeerReachability, FfiSupervisorRouteKind,
    FfiSupervisorRoutePreference, FfiSupervisorSocketRole, SupervisorChangeListener,
    SupervisorHandle,
};

#[derive(Default)]
struct WakeRecorder {
    signals: Mutex<Vec<FfiSupervisorChangeSignal>>,
}

impl SupervisorChangeListener for WakeRecorder {
    fn on_changes_available(
        &self,
        signal: FfiSupervisorChangeSignal,
    ) -> Result<(), FfiSupervisorListenerError> {
        self.signals.lock().expect("lock").push(signal);
        Ok(())
    }
}

fn host_input(id: &str, lan: bool, is_hub: bool) -> FfiSupervisorHostInput {
    let direct_addresses = if lan {
        vec![FfiSupervisorDirectAddressHint {
            address: "192.168.1.50".into(),
            port: 8443,
            route_kind: FfiSupervisorRouteKind::DirectLan,
            observed_at_ms: 1_000,
        }]
    } else {
        vec![]
    };
    FfiSupervisorHostInput {
        environment_id: id.into(),
        display_name: format!("Host {id}"),
        role: if is_hub {
            FfiSupervisorHostRole::Primary
        } else {
            FfiSupervisorHostRole::Linked
        },
        connection_kind: FfiSupervisorConnectionKind::Pen,
        is_hub,
        enabled: true,
        reachability: FfiSupervisorPeerReachability::Reachable,
        server_version: Some("0.2.0".into()),
        drain_state: FfiSupervisorDrainState::Active,
        route_preference: FfiSupervisorRoutePreference::Auto,
        direct_addresses,
        last_seen_ms: Some(1_000),
    }
}

fn default_interest_input(tab: FfiMobileInterestTab) -> FfiMachineInterestInput {
    FfiMachineInterestInput {
        tab,
        settings_open: false,
        route_environment_id: None,
        explicit_peer_id: None,
        persisted_focused_environment_id: None,
        visible_environment_ids: vec![],
        hidden: false,
        explicit_peers_only: false,
        clear_direct_peer: false,
    }
}

#[test]
fn supervisor_handle_hub_failover_failback_promote_remove_and_wake_events() {
    let handle = SupervisorHandle::new();
    let listener = Arc::new(WakeRecorder::default());
    let _sub = handle
        .subscribe(Arc::clone(&listener) as Arc<dyn SupervisorChangeListener>)
        .expect("subscribe");

    handle
        .apply_catalog_snapshot(vec![
            host_input("pro", false, true),
            host_input("studio", true, false),
            host_input("mini", false, false),
        ])
        .expect("snapshot");
    let _ = handle.drain_events(0).expect("clear");

    // Configure explicit candidate order [pro, studio, mini].
    let initial = handle
        .set_hub_failover_candidates(
            Some("pro".into()),
            vec![
                FfiHubCandidate {
                    environment_id: "pro".into(),
                    desktop_class: true,
                    standby: true,
                },
                FfiHubCandidate {
                    environment_id: "studio".into(),
                    desktop_class: true,
                    standby: true,
                },
                FfiHubCandidate {
                    environment_id: "mini".into(),
                    desktop_class: true,
                    standby: true,
                },
            ],
            1_000,
        )
        .expect("candidates");
    assert_eq!(initial.preferred_hub_id.as_deref(), Some("pro"));
    assert_eq!(initial.active_hub_id.as_deref(), Some("pro"));
    assert!(!initial.failed_over);

    // Connect pro -> healthy.
    let pro_s = handle
        .request_connect("pro".into(), vec![], 1_000)
        .expect("dial pro");
    handle
        .on_socket_connected("pro".into(), pro_s[0].clone(), Some(10), 1_050)
        .expect("connected pro");
    let _ = handle.drain_events(0).expect("drain");

    // Pro drops -> offline pauses grace; online resumes; grace expires -> studio becomes standby Hub!
    handle
        .on_socket_closed(
            "pro".into(),
            pro_s[0].clone(),
            None,
            "timeout".into(),
            2_000,
        )
        .expect("close pro");
    handle
        .set_network_connectivity(FfiSupervisorNetworkConnectivity::Offline, 3_000)
        .expect("offline");
    handle
        .tick(3_000 + 5 * HUB_FAILOVER_GRACE_MS)
        .expect("tick offline");
    assert_eq!(
        handle
            .hub_failover_state()
            .expect("state")
            .active_hub_id
            .as_deref(),
        Some("pro")
    );

    handle
        .set_network_connectivity(FfiSupervisorNetworkConnectivity::Online, 60_000)
        .expect("online");
    handle
        .report_hub_health("pro".into(), FfiHubHealth::Down, 60_000)
        .expect("down");
    assert_eq!(
        handle
            .hub_failover_next_deadline_ms(60_000)
            .expect("deadline"),
        Some(60_000 + HUB_FAILOVER_GRACE_MS)
    );
    handle
        .tick(60_000 + HUB_FAILOVER_GRACE_MS)
        .expect("failover tick");

    let failed = handle.hub_failover_state().expect("failed");
    assert_eq!(failed.active_hub_id.as_deref(), Some("studio"));
    assert!(failed.failed_over);
    assert_eq!(
        failed.failover_reason,
        Some(FfiHubFailoverReason::PreferredUnreachable)
    );
    assert_eq!(
        handle.hub_failover_watched_ids().expect("watched"),
        vec!["studio", "pro"]
    );

    let batch = handle.drain_events(0).expect("drain failover");
    assert!(batch.events.iter().any(|e| matches!(
        e,
        FfiSupervisorEvent::HubFailoverChanged { state }
            if state.active_hub_id.as_deref() == Some("studio") && state.failed_over
    )));

    // Studio becomes healthy -> after 60s probe fires for pro -> pro recovers for 15s -> clean failback!
    handle
        .report_hub_health("studio".into(), FfiHubHealth::Healthy, 70_000)
        .expect("studio healthy");
    handle
        .tick(70_000 + HUB_FAILBACK_PROBE_BASE_MS)
        .expect("probe tick");
    assert_eq!(
        handle
            .hub_failover_state()
            .expect("probing")
            .failback_probe_id
            .as_deref(),
        Some("pro")
    );
    let probe_ts = 70_000 + HUB_FAILBACK_PROBE_BASE_MS + 500;
    handle
        .report_hub_health("pro".into(), FfiHubHealth::Healthy, probe_ts)
        .expect("pro healthy");
    handle
        .tick(probe_ts + HUB_FAILBACK_STABLE_MS)
        .expect("failback tick");
    let recovered = handle.hub_failover_state().expect("recovered");
    assert_eq!(recovered.active_hub_id.as_deref(), Some("pro"));
    assert!(!recovered.failed_over);
    assert_eq!(recovered.failback_probe_id, None);

    // Removing active preferred hub ("pro") while "studio" is healthy promotes "studio" immediately.
    assert!(handle.remove_host("pro".into()).expect("remove pro"));
    let after_rm = handle.hub_failover_state().expect("after remove");
    assert_eq!(after_rm.preferred_hub_id, None);
    assert_eq!(after_rm.active_hub_id.as_deref(), Some("studio"));

    // Explicit standby promotion of "mini" succeeds; unknown host returns MachineNotFound.
    let promoted = handle
        .promote_standby_hub("mini".into(), 200_000)
        .expect("promote mini");
    assert_eq!(promoted.preferred_hub_id.as_deref(), Some("mini"));
    assert_eq!(promoted.active_hub_id.as_deref(), Some("mini"));
    assert_eq!(
        handle.promote_standby_hub("ghost".into(), 201_000),
        Err(FfiSupervisorError::MachineNotFound {
            environment_id: "ghost".into()
        })
    );

    // Invalid failover config returns InvalidInput cleanly without panicking.
    assert!(matches!(
        handle.configure_hub_failover(FfiHubFailoverConfig {
            grace_ms: 10_000,
            failback_stable_ms: 15_000,
            retry_base_ms: 0,
            retry_max_ms: 300_000,
            probe_base_ms: 60_000,
            probe_max_ms: 600_000,
        }),
        Err(FfiSupervisorError::InvalidInput { .. })
    ));
}

#[test]
fn supervisor_handle_fold_machine_interest_multi_machine_focus_deadlines_and_levels() {
    let handle = SupervisorHandle::new();
    handle
        .apply_catalog_snapshot(vec![
            host_input("home", false, true),
            host_input("mac-lan", true, false),
            host_input("linux-relay", false, false),
        ])
        .expect("snapshot");
    handle
        .set_preferred_hub(Some("home".into()), 1_000)
        .expect("preferred");
    handle
        .report_hub_health("home".into(), FfiHubHealth::Healthy, 1_000)
        .expect("home healthy");

    // 1. Bots tab with visible machines wants only Home Hub on Socket #1.
    let mut bots_in = default_interest_input(FfiMobileInterestTab::Bots);
    bots_in.visible_environment_ids = vec!["mac-lan".into()];
    let bots_plan = handle
        .fold_machine_interest(bots_in, 1_000)
        .expect("bots fold");
    assert_eq!(bots_plan.max_active_sockets, MAX_ACTIVE_MOBILE_SOCKETS);
    assert_eq!(bots_plan.active_targets.len(), 1);
    assert_eq!(
        bots_plan.active_targets[0].role,
        FfiSupervisorSocketRole::Home
    );
    assert_eq!(bots_plan.active_targets[0].environment_id, "home");

    // 2. Opening a thread on linux-relay claims Socket #2 with 60s relay idle deadline.
    let mut thr_in = default_interest_input(FfiMobileInterestTab::Threads);
    thr_in.route_environment_id = Some("linux-relay".into());
    let thr_plan = handle
        .fold_machine_interest(thr_in, 2_000)
        .expect("thread fold");
    assert_eq!(thr_plan.active_targets.len(), 2);
    assert_eq!(thr_plan.direct_peer_id.as_deref(), Some("linux-relay"));
    assert_eq!(
        thr_plan.direct_release_deadline_ms,
        Some(2_000 + DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS)
    );
    assert_eq!(
        thr_plan.active_targets[1].reason,
        FfiSocketTargetReason::FocusedPeer
    );

    // 3. Switching to a Library detail on mac-lan replaces linux-relay and arms 300s LAN idle deadline.
    let mut lib_in = default_interest_input(FfiMobileInterestTab::Library);
    lib_in.route_environment_id = Some("mac-lan".into());
    let lib_plan = handle
        .fold_machine_interest(lib_in, 3_000)
        .expect("library fold");
    assert_eq!(lib_plan.active_targets.len(), 2);
    assert_eq!(lib_plan.direct_peer_id.as_deref(), Some("mac-lan"));
    assert_eq!(lib_plan.evict_environment_ids, vec!["linux-relay"]);
    assert_eq!(
        lib_plan.direct_release_deadline_ms,
        Some(3_000 + DIRECT_SOCKET_LAN_IDLE_CLOSE_MS)
    );

    // 4. Switching to a Bot on Home Hub puts mac-lan into 15s switch-grace, then evicts at +15s.
    let mut bot_home = default_interest_input(FfiMobileInterestTab::Bots);
    bot_home.route_environment_id = Some("home".into());
    let grace_plan = handle
        .fold_machine_interest(bot_home.clone(), 4_000)
        .expect("grace fold");
    assert_eq!(grace_plan.direct_peer_id.as_deref(), Some("mac-lan"));
    assert_eq!(
        grace_plan.direct_release_reason,
        Some(FfiSupervisorEvictionReason::SwitchGrace)
    );
    assert_eq!(
        grace_plan.direct_release_deadline_ms,
        Some(4_000 + DIRECT_SOCKET_SWITCH_GRACE_MS)
    );

    let after_grace = handle
        .fold_machine_interest(bot_home, 4_000 + DIRECT_SOCKET_SWITCH_GRACE_MS)
        .expect("after grace");
    assert_eq!(after_grace.active_targets.len(), 1);
    assert_eq!(after_grace.direct_peer_id, None);
    assert_eq!(after_grace.evict_environment_ids, vec!["mac-lan"]);

    // 5. Stateless level folding across FFI matches Focus > Visible > Summary and hidden -> Summary.
    assert_eq!(
        handle
            .fold_interest_levels(
                vec![
                    FfiMachineInterestLevel::Visible,
                    FfiMachineInterestLevel::Focus
                ],
                false
            )
            .expect("fold levels"),
        FfiMachineInterestLevel::Focus
    );
    assert_eq!(
        handle
            .fold_interest_levels(vec![FfiMachineInterestLevel::Focus], true)
            .expect("fold hidden"),
        FfiMachineInterestLevel::Summary
    );
}
