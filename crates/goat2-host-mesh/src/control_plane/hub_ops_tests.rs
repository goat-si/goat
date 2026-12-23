use std::time::Duration;

use goat2_contracts::{
    FleetMachine, FleetSnapshot, HostAdmission, HostDiskPressure, HostPressure, HostPressureLevel,
    HostSample, MachineRef, MachineState, MachineStatus,
};

use super::*;
use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};

fn machine(
    node_id: &str,
    state: MachineState,
    enabled: Option<bool>,
    disk: HostPressureLevel,
) -> FleetMachine {
    let ts = "2026-12-10T00:00:00Z".to_owned();
    FleetMachine {
        status: MachineStatus {
            machine: MachineRef {
                node_id: node_id.to_owned(),
                name: format!("Machine {node_id}"),
            },
            state,
            link: None,
            enabled,
            hidden: None,
            path: None,
            direct_route: None,
            last_seen_at: None,
            version: Some("2.0.0".to_owned()),
        },
        sample: Some(HostSample {
            cpu_percent: 12,
            memory_used_bytes: 4 * 1024 * 1024 * 1024,
            memory_total_bytes: 32 * 1024 * 1024 * 1024,
            load_per_core: Some(0.2),
            disk: HostDiskPressure {
                level: disk,
                since: ts.clone(),
                available_bytes: 100 * 1024 * 1024 * 1024,
                total_bytes: 500 * 1024 * 1024 * 1024,
            },
            max_threads: Some(8),
            heavy_slots: 0,
            pressure: HostPressure {
                level: HostPressureLevel::Ok,
                hard_hold: None,
                since: ts,
                reasons: vec![],
                load_per_core: Some(0.2),
                event_loop_delay_ms: None,
            },
            admission: HostAdmission {
                running: 0,
                waiting: 0,
                waiting_thread_ids: vec![],
                max_runs: Some(8),
            },
            folders_not_responding: vec![],
            availability: None,
            top_agents: Vec::new(),
            offload_plan: None,
        }),
        work: None,
        live_heads: None,
        pen_node_id: None,
        cached: None,
    }
}

fn snap(machines: Vec<FleetMachine>) -> FleetSnapshot {
    FleetSnapshot {
        machines,
        alerts: vec![],
        relay: None,
        control_plane: None,
        home: None,
    }
}

#[test]
fn eligibility_refuses_offline_switched_off_outdated_and_critical_disk() {
    let s = snap(vec![
        machine(
            "m-ok",
            MachineState::Online,
            Some(true),
            HostPressureLevel::Ok,
        ),
        machine(
            "m-off",
            MachineState::Offline,
            Some(true),
            HostPressureLevel::Ok,
        ),
        machine(
            "m-sw",
            MachineState::Online,
            Some(false),
            HostPressureLevel::Ok,
        ),
        machine(
            "m-old",
            MachineState::UpdateNeeded,
            Some(true),
            HostPressureLevel::Ok,
        ),
        machine(
            "m-disk",
            MachineState::Online,
            Some(true),
            HostPressureLevel::Critical,
        ),
    ]);
    assert!(check_machine_eligibility(&s, "m-ok").is_ok());
    assert_eq!(
        check_machine_eligibility(&s, "m-off").unwrap_err().reason,
        "machine_offline"
    );
    assert_eq!(
        check_machine_eligibility(&s, "m-sw").unwrap_err().reason,
        "machine_switched_off"
    );
    assert_eq!(
        check_machine_eligibility(&s, "m-old").unwrap_err().reason,
        "outdated_version"
    );
    assert_eq!(
        check_machine_eligibility(&s, "m-disk").unwrap_err().reason,
        "low_disk"
    );
    assert_eq!(
        check_machine_eligibility(&s, "missing").unwrap_err().reason,
        "machine_not_found"
    );
}

#[tokio::test]
async fn disabled_control_plane_refuses_set_hub_honestly() {
    let cp = ControlPlaneHandle::disabled();
    let s = snap(vec![machine(
        "m1",
        MachineState::Online,
        Some(true),
        HostPressureLevel::Ok,
    )]);
    let err = cp
        .set_hub_home(
            &s,
            SetHubRequest {
                node_id: "m1".into(),
                confirm_switch: false,
                confirm_takeover: false,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.reason, "control_plane_disabled");
}

#[tokio::test]
async fn standalone_leader_sets_self_without_handover_pending_and_refuses_solo_step_down() {
    let dir = tempfile::tempdir().unwrap();
    let cp = ControlPlaneHandle::start(ControlPlaneConfig::standalone(
        dir.path().to_path_buf(),
        "m1".into(),
    ))
    .await
    .unwrap();
    cp.wait_for_leader(Duration::from_secs(10)).await.unwrap();

    let s = snap(vec![
        machine(
            "m1",
            MachineState::Online,
            Some(true),
            HostPressureLevel::Ok,
        ),
        machine(
            "m2",
            MachineState::Online,
            Some(true),
            HostPressureLevel::Ok,
        ),
    ]);

    // Non-voter target is refused.
    let non_voter_err = cp
        .set_hub_home(
            &s,
            SetHubRequest {
                node_id: "m2".into(),
                confirm_switch: false,
                confirm_takeover: false,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(non_voter_err.reason, "not_a_voter");

    // First legal SetHome on leader self succeeds with leaderTransferRequested=false, handoverPending=false.
    let out = cp
        .set_hub_home(
            &s,
            SetHubRequest {
                node_id: "m1".into(),
                confirm_switch: false,
                confirm_takeover: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(out.home_node_id, "m1");
    assert!(!out.already_home);
    assert!(!out.leader_transfer_requested);
    assert!(!out.handover_pending);

    // Idempotent second SetHome reports already_home = true, handover_pending = false.
    let again = cp
        .set_hub_home(
            &s,
            SetHubRequest {
                node_id: "m1".into(),
                confirm_switch: false,
                confirm_takeover: false,
            },
        )
        .await
        .unwrap();
    assert!(again.already_home);
    assert!(!again.handover_pending);

    // Step-down refuses on a 1-voter cluster.
    let step_err = cp
        .step_down_hub_home(&s, StepDownHubRequest::default())
        .await
        .unwrap_err();
    assert_eq!(step_err.reason, "cannot_step_down_solo");

    cp.shutdown().await;
}

#[tokio::test]
async fn three_voter_cluster_enforces_switch_takeover_confirmation_and_step_down() {
    use crate::control_plane::test_cluster::{InProcClusterRouter, InProcDialer, fast_timings};
    use crate::control_plane::{ClusterPeerConfig, VoterPath};
    use std::sync::Arc;

    const PEN: [&str; 3] = [
        "aaaaaaaaaaaaaaaaaaaaaaaaaa",
        "bbbbbbbbbbbbbbbbbbbbbbbbbb",
        "cccccccccccccccccccccccccc",
    ];
    let router = Arc::new(InProcClusterRouter::default());
    let dirs: Vec<_> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
    let mut nodes = Vec::new();
    for id in 1u64..=3 {
        let peers = (1u64..=3)
            .map(|p| {
                ClusterPeerConfig::new(p, format!("m{p}"))
                    .with_pen_node_id(PEN[p as usize - 1])
                    .with_path(VoterPath::Direct)
            })
            .collect();
        let mut cfg = ControlPlaneConfig::cluster_member(
            dirs[id as usize - 1].path().to_path_buf(),
            format!("m{id}"),
            id,
            "cluster-hub-ops",
            false,
        )
        .with_peers(peers)
        .with_bootstrap_initial_voters(id == 1);
        cfg.timings = fast_timings();
        let cp = ControlPlaneHandle::start_with_dialer(
            cfg,
            Arc::new(InProcDialer {
                caller_pen_node_id: PEN[id as usize - 1].into(),
                router: router.clone(),
            }),
        )
        .await
        .unwrap();
        router.register(id, cp.clone());
        nodes.push(cp);
    }

    let leader_id = nodes[0]
        .wait_for_leader(Duration::from_secs(10))
        .await
        .unwrap();
    let leader = nodes[leader_id as usize - 1].clone();
    let follower = nodes[(leader_id as usize) % 3].clone();

    // Wait until the new leader has heard from a quorum of followers (first heartbeat ack).
    let quorum_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if leader
            .status()
            .await
            .is_some_and(|s| matches!(s.writes, Writes::Open))
        {
            break;
        }
        // discipline-allow: test-wall-clock bounded poll on Raft heartbeat convergence
        assert!(
            tokio::time::Instant::now() < quorum_deadline,
            "leader never confirmed quorum"
        );
        // discipline-allow: test-fixed-sleep poll interval between condition checks
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let all_online = snap(vec![
        machine(
            "m1",
            MachineState::Online,
            Some(true),
            HostPressureLevel::Ok,
        ),
        machine(
            "m2",
            MachineState::Online,
            Some(true),
            HostPressureLevel::Ok,
        ),
        machine(
            "m3",
            MachineState::Online,
            Some(true),
            HostPressureLevel::Ok,
        ),
    ]);

    // Initial SetHome to m1 requires no confirmation.
    let first = leader
        .set_hub_home(
            &all_online,
            SetHubRequest {
                node_id: "m1".into(),
                confirm_switch: false,
                confirm_takeover: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(first.home_node_id, "m1");

    // Switching from online m1 to m2 without confirm_switch is refused.
    let need_switch = leader
        .set_hub_home(
            &all_online,
            SetHubRequest {
                node_id: "m2".into(),
                confirm_switch: false,
                confirm_takeover: false,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(need_switch.reason, "confirm_switch_required");

    // Wait for follower to apply SetHome(m1) so its confirmation guard sees previous home m1.
    let repl_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if follower
            .status()
            .await
            .is_some_and(|s| s.home.as_deref() == Some("m1"))
        {
            break;
        }
        // discipline-allow: test-wall-clock bounded poll on Raft follower replication
        assert!(
            tokio::time::Instant::now() < repl_deadline,
            "follower never applied m1"
        );
        // discipline-allow: test-fixed-sleep poll interval between condition checks
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Switching via a FOLLOWER forwards cleanly without calling transfer_leader.
    let switched = follower
        .set_hub_home(
            &all_online,
            SetHubRequest {
                node_id: "m2".into(),
                confirm_switch: true,
                confirm_takeover: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(switched.home_node_id, "m2");
    assert_eq!(switched.previous_home_node_id.as_deref(), Some("m1"));
    assert!(!switched.leader_transfer_requested);

    // Wait for leader to apply m2 before offline takeover check.
    let repl_m2 = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if leader
            .status()
            .await
            .is_some_and(|s| s.home.as_deref() == Some("m2"))
        {
            break;
        }
        // discipline-allow: test-wall-clock bounded poll on Raft leader apply
        assert!(
            tokio::time::Instant::now() < repl_m2,
            "leader never applied m2"
        );
        // discipline-allow: test-fixed-sleep poll interval between condition checks
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Follower step-down is refused with not_current_leader.
    let follower_step_err = follower
        .step_down_hub_home(&all_online, StepDownHubRequest::default())
        .await
        .unwrap_err();
    assert_eq!(follower_step_err.reason, "not_current_leader");

    // When current Home m2 is offline in fleet snapshot, takeover without confirm_takeover is refused.
    let m2_offline = snap(vec![
        machine(
            "m1",
            MachineState::Online,
            Some(true),
            HostPressureLevel::Ok,
        ),
        machine(
            "m2",
            MachineState::Offline,
            Some(true),
            HostPressureLevel::Ok,
        ),
        machine(
            "m3",
            MachineState::Online,
            Some(true),
            HostPressureLevel::Ok,
        ),
    ]);
    let need_takeover = leader
        .set_hub_home(
            &m2_offline,
            SetHubRequest {
                node_id: "m3".into(),
                confirm_switch: true,
                confirm_takeover: false,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(need_takeover.reason, "confirm_takeover_required");

    // Stepping down on a leader that is not the current Home (m2 is Home, offline) is refused.
    if leader
        .status()
        .await
        .is_some_and(|st| st.leader.as_deref() != Some("m2"))
    {
        let not_home_err = leader
            .step_down_hub_home(&m2_offline, StepDownHubRequest::default())
            .await
            .unwrap_err();
        assert_eq!(not_home_err.reason, "not_current_home");
    }

    // With confirm_takeover = true, takeover commits on live quorum.
    let taken = leader
        .set_hub_home(
            &m2_offline,
            SetHubRequest {
                node_id: "m3".into(),
                confirm_switch: false,
                confirm_takeover: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(taken.home_node_id, "m3");

    // Wait for leadership transfer to land on m3 (if requested) and confirm Writes::Open before step-down.
    let settle_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let cur_leader = loop {
        let mut found = None;
        for node in &nodes {
            if let Some(st) = node.status().await
                && matches!(st.writes, Writes::Open)
                && st
                    .members
                    .iter()
                    .any(|m| m.node_id == st.node_id && m.leading)
                && st.home.as_deref() == Some("m3")
                && (!taken.leader_transfer_requested || st.leader.as_deref() == Some("m3"))
            {
                found = Some(node.clone());
                break;
            }
        }
        if let Some(l) = found {
            break l;
        }
        // discipline-allow: test-wall-clock bounded poll on Raft leadership transfer settle
        assert!(
            tokio::time::Instant::now() < settle_deadline,
            "cluster did not settle after takeover"
        );
        // discipline-allow: test-fixed-sleep poll interval between condition checks
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    // Stepping down when the current Hub is switched off in the fleet snapshot is refused.
    let m3_switched_off = snap(vec![
        machine(
            "m1",
            MachineState::Online,
            Some(true),
            HostPressureLevel::Ok,
        ),
        machine(
            "m2",
            MachineState::Online,
            Some(true),
            HostPressureLevel::Ok,
        ),
        machine(
            "m3",
            MachineState::Online,
            Some(false),
            HostPressureLevel::Ok,
        ),
    ]);
    let switched_off_step_err = cur_leader
        .step_down_hub_home(&m3_switched_off, StepDownHubRequest::default())
        .await
        .unwrap_err();
    assert_eq!(switched_off_step_err.reason, "hub_not_online");

    let stepped = cur_leader
        .step_down_hub_home(&all_online, StepDownHubRequest::default())
        .await
        .unwrap();
    assert!(!stepped.already_home);

    for cp in nodes {
        cp.shutdown().await;
    }
}

#[test]
fn maps_inactive_states_and_rejects_state_full_response() {
    assert_eq!(
        map_active_node_err(ControlPlaneError::Inactive("disabled")).reason,
        "control_plane_disabled"
    );
    assert_eq!(
        map_active_node_err(ControlPlaneError::Inactive("stopped")).reason,
        "control_plane_stopped"
    );
    assert_eq!(
        map_active_node_err(ControlPlaneError::Inactive("failed")).reason,
        "control_plane_failed"
    );
    assert!(check_set_home_response(Response::HomeSet).is_ok());
    assert_eq!(
        check_set_home_response(Response::StateFull {
            max_bytes: 1024,
            estimated_bytes: 2048,
        })
        .unwrap_err()
        .reason,
        "control_plane_state_full"
    );
}
