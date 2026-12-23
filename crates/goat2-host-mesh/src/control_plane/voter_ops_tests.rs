use super::*;
use goat2_contracts::{
    FleetMachine, HostAdmission, HostDiskPressure, HostPressure, HostPressureLevel, HostSample,
    MachineRef, MachineState, MachineStatus,
};
use goat2_control::state::LineageId;
use goat2_control::status::{MemberRole, Quorum, TimingsView};

fn machine(id: &str, state: MachineState, availability: Option<HostAvailability>) -> FleetMachine {
    let ts = "2026-12-10T00:00:00Z".to_owned();
    FleetMachine {
        status: MachineStatus {
            machine: MachineRef {
                node_id: id.to_owned(),
                name: id.to_owned(),
            },
            enabled: Some(state != MachineState::GoatOff),
            state,
            link: None,
            path: None,
            direct_route: None,
            last_seen_at: None,
            version: Some("2.0.0".to_owned()),
            hidden: None,
        },
        sample: Some(HostSample {
            cpu_percent: 10,
            load_per_core: Some(0.2),
            memory_used_bytes: 1_000,
            memory_total_bytes: 10_000,
            max_threads: Some(8),
            heavy_slots: 0,
            pressure: HostPressure {
                level: HostPressureLevel::Ok,
                hard_hold: None,
                since: ts.clone(),
                reasons: Vec::new(),
                load_per_core: Some(0.2),
                event_loop_delay_ms: None,
            },
            disk: HostDiskPressure {
                available_bytes: 50_000_000_000,
                total_bytes: 100_000_000_000,
                level: HostPressureLevel::Ok,
                since: ts,
            },
            admission: HostAdmission {
                running: 0,
                waiting: 0,
                waiting_thread_ids: Vec::new(),
                max_runs: Some(8),
            },
            folders_not_responding: Vec::new(),
            availability,
            top_agents: Vec::new(),
            offload_plan: None,
        }),
        cached: None,
        work: None,
        live_heads: None,
        pen_node_id: None,
    }
}

fn snapshot(machines: Vec<FleetMachine>) -> FleetSnapshot {
    FleetSnapshot {
        machines,
        alerts: Vec::new(),
        relay: None,
        control_plane: None,
        home: None,
    }
}

fn status_3_voters(writes: Writes, caught_up_b: bool, caught_up_c: bool) -> ControlStatus {
    ControlStatus {
        node_id: 1,
        role: MemberRole::Voter,
        lineage: LineageId::first(),
        superseded_by: None,
        recovered_from: None,
        leader: Some("mac-mini".into()),
        home: Some("mac-mini".into()),
        standing_in: false,
        quorum: Some(Quorum {
            voters: 3,
            answering: 2,
            needed: 2,
        }),
        hand_back: None,
        writes,
        timings: TimingsView {
            heartbeat_ms: 150,
            election_min_ms: 600,
            election_max_ms: 1200,
            flap_window_ms: 60_000,
            reclaim_stable_ms: 300_000,
        },
        members: vec![
            MemberStatus {
                node_id: 1,
                machine: "mac-mini".into(),
                voter: true,
                leading: true,
                caught_up: Some(true),
                last_heard_ms: Some(0),
            },
            MemberStatus {
                node_id: 2,
                machine: "beomq-macbookpro".into(),
                voter: true,
                leading: false,
                caught_up: Some(caught_up_b),
                last_heard_ms: Some(10),
            },
            MemberStatus {
                node_id: 3,
                machine: "aws-dev".into(),
                voter: true,
                leading: false,
                caught_up: Some(caught_up_c),
                last_heard_ms: Some(10),
            },
            MemberStatus {
                node_id: 4,
                machine: "laptop-2".into(),
                voter: false,
                leading: false,
                caught_up: Some(true),
                last_heard_ms: Some(10),
            },
        ],
    }
}

#[test]
fn auto_voter_eligibility_requires_proven_always_on() {
    let snap = snapshot(vec![
        machine(
            "mini",
            MachineState::Online,
            Some(HostAvailability::AlwaysOn),
        ),
        machine(
            "learning-box",
            MachineState::Online,
            Some(HostAvailability::Learning),
        ),
        machine(
            "laptop",
            MachineState::Online,
            Some(HostAvailability::Sleeps),
        ),
        machine("unknown-box", MachineState::Online, None),
        machine(
            "offline-always-on",
            MachineState::Offline,
            Some(HostAvailability::AlwaysOn),
        ),
    ]);
    assert!(is_auto_voter_eligible(&snap, "mini"));
    assert!(!is_auto_voter_eligible(&snap, "learning-box"));
    assert!(!is_auto_voter_eligible(&snap, "laptop"));
    assert!(!is_auto_voter_eligible(&snap, "unknown-box"));
    assert!(!is_auto_voter_eligible(&snap, "offline-always-on"));
    assert!(!is_auto_voter_eligible(&snap, "missing"));
}

#[test]
fn validate_voter_target_enforces_quorum_odd_count_home_and_confirm_shrink() {
    let snap = snapshot(vec![
        machine(
            "mac-mini",
            MachineState::Online,
            Some(HostAvailability::Learning),
        ),
        machine(
            "beomq-macbookpro",
            MachineState::Online,
            Some(HostAvailability::Sleeps),
        ),
        machine(
            "aws-dev",
            MachineState::Offline,
            Some(HostAvailability::Sleeps),
        ),
        machine(
            "laptop-2",
            MachineState::Online,
            Some(HostAvailability::Sleeps),
        ),
    ]);
    let st = status_3_voters(Writes::Open, true, false);

    // Even voter count rejected.
    let err = validate_voter_target(
        &st,
        &snap,
        &SetVotersRequest {
            voter_node_ids: vec!["mac-mini".into(), "beomq-macbookpro".into()],
            confirm_shrink: true,
        },
    )
    .unwrap_err();
    assert_eq!(err.reason, "invalid_voter_count");

    // Duplicate voter IDs rejected explicitly (no silent deduplication).
    let err = validate_voter_target(
        &st,
        &snap,
        &SetVotersRequest {
            voter_node_ids: vec!["mac-mini".into(), "mac-mini".into(), "mac-mini".into()],
            confirm_shrink: true,
        },
    )
    .unwrap_err();
    assert_eq!(err.kind, HubOpErrorKind::InvalidRequest);
    assert_eq!(err.reason, "duplicate_voter");

    // Demoting active Hub rejected.
    let err = validate_voter_target(
        &st,
        &snap,
        &SetVotersRequest {
            voter_node_ids: vec!["beomq-macbookpro".into()],
            confirm_shrink: true,
        },
    )
    .unwrap_err();
    assert_eq!(err.reason, "cannot_demote_home");

    // Shrinking without confirm_shrink rejected.
    let err = validate_voter_target(
        &st,
        &snap,
        &SetVotersRequest {
            voter_node_ids: vec!["mac-mini".into()],
            confirm_shrink: false,
        },
    )
    .unwrap_err();
    assert_eq!(err.reason, "confirm_shrink_required");

    // Shrinking to online Hub succeeds even while aws-dev (demoted voter) is offline!
    let ok = validate_voter_target(
        &st,
        &snap,
        &SetVotersRequest {
            voter_node_ids: vec!["mac-mini".into()],
            confirm_shrink: true,
        },
    )
    .unwrap();
    assert!(ok.is_shrink);
    assert_eq!(ok.target_machine_ids, vec!["mac-mini"]);
    assert_eq!(
        ok.demoted_machine_ids,
        BTreeSet::from(["aws-dev".into(), "beomq-macbookpro".into()])
    );

    // Promoting an offline machine (swap keeping aws-dev) is rejected.
    let err = validate_voter_target(
        &st,
        &snap,
        &SetVotersRequest {
            voter_node_ids: vec!["mac-mini".into(), "aws-dev".into(), "laptop-2".into()],
            confirm_shrink: false,
        },
    )
    .unwrap_err();
    assert_eq!(err.reason, "machine_offline");

    // Quorum lost refuses mutations with actionable quorum_lost reason.
    let paused = status_3_voters(
        Writes::Paused {
            reason: PauseReason::TooFewAnswering,
        },
        false,
        false,
    );
    let err = validate_voter_target(
        &paused,
        &snap,
        &SetVotersRequest {
            voter_node_ids: vec!["mac-mini".into()],
            confirm_shrink: true,
        },
    )
    .unwrap_err();
    assert_eq!(err.reason, "quorum_lost");
}

#[test]
fn static_voter_error_reason_preserves_every_eligibility_and_pause_reason() {
    let mut low_disk_machine = machine(
        "disk-full",
        MachineState::Online,
        Some(HostAvailability::AlwaysOn),
    );
    if let Some(sample) = low_disk_machine.sample.as_mut() {
        sample.disk.level = HostPressureLevel::Critical;
    }
    let snap = FleetSnapshot {
        machines: vec![
            machine(
                "off",
                MachineState::GoatOff,
                Some(HostAvailability::AlwaysOn),
            ),
            machine(
                "old",
                MachineState::UpdateNeeded,
                Some(HostAvailability::AlwaysOn),
            ),
            machine(
                "down",
                MachineState::Offline,
                Some(HostAvailability::AlwaysOn),
            ),
            low_disk_machine,
        ],
        alerts: Vec::new(),
        relay: None,
        control_plane: None,
        home: None,
    };
    for id in ["missing", "off", "old", "down", "disk-full"] {
        let err = check_machine_eligibility(&snap, id).unwrap_err();
        assert_eq!(static_voter_error_reason(err.reason), err.reason);
    }
    for pause in [
        PauseReason::TooFewAnswering,
        PauseReason::Superseded,
        PauseReason::NoLeader,
    ] {
        let err = map_voter_writes_paused(pause);
        assert_eq!(static_voter_error_reason(err.reason), err.reason);
    }
    assert_eq!(
        static_voter_error_reason("not_current_leader"),
        "not_current_leader"
    );
}
