use std::sync::Arc;

use serde_json::{Value, json};

use super::*;

const CAP_PLAN: &str = "control.plan/1";
const CAP_UNDO: &str = "control.undo/1";
const V1: ProtocolRange = ProtocolRange { min: 1, max: 1 };
const V2: ProtocolRange = ProtocolRange { min: 2, max: 2 };
const V1_TO_2: ProtocolRange = ProtocolRange { min: 1, max: 2 };
const NOBODY: [&str; 0] = [];

fn reported(protocol: ProtocolRange, capabilities: &[&str]) -> ReportedStatus {
    ReportedStatus {
        server_version: format!("0.{}.0", protocol.max),
        protocol,
        capabilities: capabilities.iter().map(|c| (*c).to_owned()).collect(),
        active_runs: 0,
        healthy: true,
    }
}

fn host(id: &str, state: MachineState, reported: Option<ReportedStatus>) -> HostSnapshot {
    HostSnapshot {
        node_id: id.to_owned(),
        name: id.to_uppercase(),
        is_local: false,
        state,
        hold: None,
        reported,
    }
}

fn speaking(id: &str, protocol: ProtocolRange, capabilities: &[&str]) -> HostSnapshot {
    host(
        id,
        MachineState::Online,
        Some(reported(protocol, capabilities)),
    )
}

fn online(id: &str) -> HostSnapshot {
    speaking(id, V1_TO_2, &[CAP_PLAN, CAP_UNDO])
}

fn with(mut host: HostSnapshot, change: impl FnOnce(&mut ReportedStatus)) -> HostSnapshot {
    change(host.reported.as_mut().expect("a reported status"));
    host
}

fn action(path: &str, capability: Option<&str>, needs_idle: bool) -> RequiredAction {
    RequiredAction {
        path: path.to_owned(),
        capability: capability.map(str::to_owned),
        needs_idle,
        on: None,
    }
}

fn request(risk: ApprovalRiskClass, actions: Vec<RequiredAction>) -> PreflightRequest {
    PreflightRequest {
        risk,
        actions,
        require_every_host: false,
    }
}

fn settings(risk: ApprovalRiskClass) -> PreflightRequest {
    let update = action("environment.settings_update", Some(CAP_PLAN), false);
    request(risk, vec![update])
}

fn entry<'a>(report: &'a FleetPreflightReport, id: &str) -> &'a HostPreflightEntry {
    let found = report.hosts.iter().find(|e| e.node_id == id);
    found.expect("an entry for the host")
}

fn code(report: &FleetPreflightReport, id: &str) -> RemediationCode {
    entry(report, id).remediation.as_ref().expect("a hint").code
}

fn targets(report: &FleetPreflightReport) -> Vec<&str> {
    report.targets().collect()
}

#[test]
fn a_mixed_version_fleet_reaches_only_the_peers_that_speak_our_protocol() {
    let fleet = [
        speaking("a-v1", V1, &[CAP_PLAN]),
        speaking("b-v2", V2, &[CAP_PLAN]),
        speaking("c-both", V1_TO_2, &[CAP_PLAN]),
    ];
    let report = evaluate(&settings(ApprovalRiskClass::R1), &fleet, V2);

    let old = entry(&report, "a-v1");
    assert_eq!(old.readiness, HostReadiness::RemoteOutdated);
    assert_eq!(old.server_version.as_deref(), Some("0.1.0"));
    let gap = old.version_gap.as_ref().unwrap();
    assert_eq!((gap.required, gap.reported), (V2, Some(V1)));
    assert_eq!(code(&report, "a-v1"), RemediationCode::UpdateRemote);
    assert_eq!(targets(&report), ["b-v2", "c-both"]);
}

#[test]
fn a_newer_peer_asks_to_update_this_machine() {
    let fleet = [speaking("new", V2, &[CAP_PLAN])];
    let report = evaluate(&settings(ApprovalRiskClass::R1), &fleet, V1);
    let new = entry(&report, "new");
    assert_eq!(new.readiness, HostReadiness::RemoteOutdated);
    assert_eq!(code(&report, "new"), RemediationCode::UpdateThisHost);
    assert_eq!(report.blocked, Some(PlanBlock::NoReadyHost));
}

#[test]
fn a_peer_refused_before_it_reported_is_outdated_without_versions() {
    // The second one answered before it was updated, so its old range does not say which side is older.
    let before = Some(reported(V1_TO_2, &[CAP_PLAN]));
    let fleet = [
        host("old", MachineState::UpdateNeeded, None),
        host("since", MachineState::UpdateNeeded, before),
    ];
    let report = evaluate(&settings(ApprovalRiskClass::R1), &fleet, V2);
    for id in ["old", "since"] {
        let refused = entry(&report, id);
        assert_eq!(refused.readiness, HostReadiness::RemoteOutdated, "{id}");
        assert_eq!(refused.version_gap.as_ref().unwrap().reported, None, "{id}");
        assert_eq!(code(&report, id), RemediationCode::UpdateOlderHost, "{id}");
    }
    assert_eq!(targets(&report), NOBODY);
}

#[test]
fn offline_hosts_are_skipped_by_default_and_never_contacted() {
    let last = || Some(reported(V1_TO_2, &[CAP_PLAN]));
    let fleet = [
        host("asleep", MachineState::Offline, last()),
        host("app-off", MachineState::GoatOff, last()),
        host("blocked", MachineState::Blocked, last()),
        host("odd", MachineState::Unknown("hibernating".into()), last()),
        online("up"),
    ];
    let report = evaluate(&settings(ApprovalRiskClass::R2), &fleet, V2);
    for (id, hint) in [
        ("asleep", RemediationCode::BringOnline),
        ("app-off", RemediationCode::StartGoat),
        ("blocked", RemediationCode::RestoreAccess),
        ("odd", RemediationCode::BringOnline),
    ] {
        assert_eq!(entry(&report, id).readiness, HostReadiness::Offline, "{id}");
        assert_eq!(code(&report, id), hint, "{id}");
    }
    assert_eq!(report.blocked, None);
    assert_eq!(targets(&report), ["up"]);
}

#[test]
fn an_all_or_nothing_plan_reaches_no_host_while_one_is_offline() {
    let fleet = [online("up"), host("asleep", MachineState::Offline, None)];
    let mut plan = settings(ApprovalRiskClass::R1);
    plan.require_every_host = true;
    let report = evaluate(&plan, &fleet, V2);
    assert_eq!(report.blocked, Some(PlanBlock::HostNotReady));
    assert_eq!(targets(&report), NOBODY);
    assert_eq!(entry(&report, "up").readiness, HostReadiness::Ready);

    let report = evaluate(&plan, &fleet[..1], V2);
    assert_eq!((report.blocked, targets(&report)), (None, vec!["up"]));
}

#[test]
fn a_risky_plan_goes_to_one_healthy_canary_first() {
    let strained = with(online("a-strained"), |r| r.healthy = false);
    let working = with(online("b-working"), |r| r.active_runs = 3);
    let mut own = online("0-own");
    own.is_local = true;
    let fleet = [own, strained, working, online("c-idle")];
    for risk in [
        ApprovalRiskClass::R2,
        ApprovalRiskClass::R3,
        ApprovalRiskClass::R4,
    ] {
        let report = evaluate(&settings(risk), &fleet, V2);
        assert_eq!(report.canary.as_deref(), Some("c-idle"), "{risk:?}");
        let rest = vec!["b-working", "0-own", "a-strained"];
        assert_eq!(report.waves, [vec!["c-idle"], rest], "{risk:?}");
    }
    let report = evaluate(&settings(ApprovalRiskClass::R1), &fleet, V2);
    assert_eq!((report.canary, report.waves.len()), (None, 1));
}

#[test]
fn a_risky_plan_waits_when_no_ready_host_is_healthy() {
    let fleet = [with(online("strained"), |r| r.healthy = false)];
    let report = evaluate(&settings(ApprovalRiskClass::R3), &fleet, V2);
    assert_eq!(report.blocked, Some(PlanBlock::NoHealthyCanary));
    assert_eq!((report.canary.as_ref(), report.waves.len()), (None, 0));
    // The same host takes a plan without a canary.
    let report = evaluate(&settings(ApprovalRiskClass::R1), &fleet, V2);
    assert_eq!(targets(&report), ["strained"]);
}

#[test]
fn a_missing_capability_names_the_actions_that_need_it() {
    let plan = request(
        ApprovalRiskClass::R1,
        vec![
            action("environment.settings_update", Some(CAP_PLAN), false),
            action("control.undo", Some(CAP_UNDO), false),
            action("control.undo_all", Some(CAP_UNDO), false),
            action("host.status", None, false),
        ],
    );
    let silent = host("silent", MachineState::Online, None);
    let fleet = [speaking("partial", V2, &[CAP_PLAN]), silent];
    let report = evaluate(&plan, &fleet, V2);
    let partial = entry(&report, "partial");
    assert_eq!(partial.readiness, HostReadiness::MissingCapability);
    assert_eq!(partial.missing_capabilities.len(), 1);
    let gap = &partial.missing_capabilities[0];
    assert_eq!(gap.capability, CAP_UNDO);
    assert_eq!(gap.actions, ["control.undo", "control.undo_all"]);
    assert_eq!(code(&report, "partial"), RemediationCode::UpdateRemote);
    // A host that has not said what it supports counts as not able.
    assert_eq!(entry(&report, "silent").missing_capabilities.len(), 2);
    assert_eq!(code(&report, "silent"), RemediationCode::WaitForStatus);
    assert_eq!(targets(&report), NOBODY);
}

#[test]
fn active_runs_hold_back_only_actions_that_would_interrupt_them() {
    let working = with(online("working"), |r| r.active_runs = 2);
    let fleet = [working, online("idle")];
    let restart = request(
        ApprovalRiskClass::R3,
        vec![
            action("environment.settings_update", None, false),
            action("host.restart", None, true),
        ],
    );
    let report = evaluate(&restart, &fleet, V2);
    let working = entry(&report, "working");
    assert_eq!(working.readiness, HostReadiness::Busy);
    let conflict = working.run_conflict.as_ref().unwrap();
    assert_eq!(conflict.active_runs, 2);
    assert_eq!(conflict.actions, ["host.restart"]);
    assert_eq!(code(&report, "working"), RemediationCode::WaitForRuns);
    assert_eq!(targets(&report), ["idle"]);

    let report = evaluate(&settings(ApprovalRiskClass::R1), &fleet, V2);
    assert_eq!(targets(&report), ["idle", "working"]);
}

#[test]
fn a_host_listed_twice_is_contacted_once() {
    let fleet = [online("a"), online("a"), online("b")];
    let report = evaluate(&settings(ApprovalRiskClass::R2), &fleet, V2);
    assert_eq!(targets(&report), ["a", "b"]);
    assert_eq!(report.hosts.len(), 2);
}

#[test]
fn an_empty_fleet_has_no_ready_host() {
    let report = evaluate(&settings(ApprovalRiskClass::R1), &[], V2);
    assert_eq!(report.blocked, Some(PlanBlock::NoReadyHost));
    assert_eq!(report.waves.len(), 0);
}

#[test]
fn the_report_keeps_its_wire_names() {
    let fleet = [online("up"), host("old", MachineState::UpdateNeeded, None)];
    let report = evaluate(&settings(ApprovalRiskClass::R2), &fleet, V2);
    assert_eq!(
        serde_json::to_value(&report).unwrap(),
        json!({
            "risk": "R2",
            "canary": "up",
            "waves": [["up"]],
            "hosts": [
                {
                    "nodeId": "up", "name": "UP", "isLocal": false, "readiness": "ready",
                    "serverVersion": "0.2.0"
                },
                {
                    "nodeId": "old", "name": "OLD", "isLocal": false, "readiness": "remote_outdated",
                    "versionGap": { "required": { "min": 2, "max": 2 } },
                    "remediation": {
                        "code": "update_older_host",
                        "message": "GOAT 2 on OLD and on this machine are too far apart. Update the older one. Nothing was sent there."
                    }
                }
            ]
        })
    );
}

fn status(id: &str, running: u32, waiting: u32, level: Option<&str>) -> PeerHostStatus {
    let since = "2026-12-29T00:00:00.000Z";
    let mut value = json!({
        "machine": { "nodeId": id, "name": id },
        "serverVersion": "0.1.0", "platform": "linux", "arch": "x86_64", "collectedAt": since,
        "protocolVersion": 1, "minProtocolVersion": 1, "capabilities": ["host_status"],
        "threads": { "running": running, "waiting": waiting, "queued": 9, "subagentsRunning": 0 }
    });
    if let Some(level) = level {
        value["pressure"] = json!({
            "level": level, "since": since, "reasons": [], "loadPerCore": null, "eventLoopDelayMs": null
        });
        value["disk"] = json!({
            "level": "ok", "since": since, "availableBytes": 100, "totalBytes": 200
        });
    }
    serde_json::from_value(value).expect("a peer status")
}

fn row(id: &str, state: &str, cached: Option<bool>) -> FleetMachine {
    let machine = json!({ "nodeId": id, "name": id });
    let mut value = json!({ "status": { "machine": machine, "state": state } });
    if let Some(cached) = cached {
        value["cached"] = Value::Bool(cached);
    }
    let mut row: FleetMachine = serde_json::from_value(value).expect("a fleet row");
    row.pen_node_id = Some(format!("pen-{id}"));
    row
}

#[test]
fn a_peer_status_becomes_runs_health_and_capabilities() {
    let calm = ReportedStatus::from(&status("m", 2, 1, Some("ok")));
    // Running plus waiting on a person. Queued work has not started and loses nothing.
    assert_eq!((calm.active_runs, calm.healthy), (3, true));
    // A waiting run can hold a slot too. It is one run, and a subagent counts as well.
    let mut parked = status("m", 0, 1, Some("ok"));
    parked.admission = Some(goat2_contracts::HostAdmission {
        running: 1,
        waiting: 0,
        waiting_thread_ids: Vec::new(),
        max_runs: None,
    });
    assert_eq!(ReportedStatus::from(&parked).active_runs, 1);
    parked.threads.subagents_running = 2;
    assert_eq!(ReportedStatus::from(&parked).active_runs, 3);
    assert_eq!(calm.protocol, V1);
    assert!(calm.capabilities.contains("host_status"));
    assert!(!ReportedStatus::from(&status("m", 0, 0, Some("critical"))).healthy);
    // Health nobody reported is not good health.
    assert!(!ReportedStatus::from(&status("m", 0, 0, None)).healthy);
}

#[test]
fn peer_rows_leave_out_hidden_machines_and_distrust_old_statuses() {
    let rows = vec![
        row("fresh", "online", None),
        row("stale", "online", Some(true)),
        row("asleep", "offline", Some(true)),
        row("hidden", "online", None),
    ];
    let last = |id: &str| Some(status(id, 0, 0, Some("ok")));
    let peers = peer_snapshots(rows, |_| true, |id| id == "hidden", last);
    let seen: Vec<_> = peers
        .iter()
        .map(|p| (p.node_id.as_str(), p.reported.is_some()))
        .collect();
    let want = [("fresh", true), ("stale", false), ("asleep", true)];
    assert_eq!(seen, want);
    let restart = request(
        ApprovalRiskClass::R1,
        vec![action("host.restart", None, true)],
    );
    let report = evaluate(&restart, &peers, ProtocolRange::of_this_host());
    assert_eq!(targets(&report), ["fresh"]);
    assert_eq!(code(&report, "stale"), RemediationCode::WaitForStatus);
}

/// Pen still sees both machines, and both answered a moment ago.
#[test]
fn a_switched_off_or_refused_machine_is_never_contacted_while_it_reads_online() {
    let mut off = row("off", "online", None);
    off.status.enabled = Some(false);
    let mut on = row("on", "online", None);
    on.status.enabled = Some(true);
    let rows = vec![off, row("stranger", "online", None), on];
    let last = |id: &str| Some(status(id, 0, 0, Some("ok")));
    let peers = peer_snapshots(rows, |node| node != "pen-stranger", |_| false, last);
    let plan = request(
        ApprovalRiskClass::R2,
        vec![action("host.restart", None, true)],
    );
    let report = evaluate(&plan, &peers, ProtocolRange::of_this_host());
    assert_eq!(entry(&report, "off").readiness, HostReadiness::Offline);
    assert_eq!(code(&report, "off"), RemediationCode::SwitchOn);
    assert_eq!(entry(&report, "stranger").readiness, HostReadiness::Offline);
    assert_eq!(code(&report, "stranger"), RemediationCode::ReviewIdentity);
    assert_eq!(report.canary.as_deref(), Some("on"));
    assert_eq!(targets(&report), ["on"]);
}

#[tokio::test]
async fn a_live_host_without_peers_reads_itself_as_ready() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
    let host = Host::open(
        crate::core::HostOptions::new(
            dir.path().to_owned(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        ),
        store,
        Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        )),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let fleet = known_fleet(&host);
    assert_eq!(fleet.len(), 1);
    assert!(fleet[0].is_local);
    let queue = goat2_host_peer::peer::MESH_CAP_REMOTE_QUEUE;
    let plan = request(
        ApprovalRiskClass::R1,
        vec![action("queue.list", Some(queue), true)],
    );
    let report = evaluate(&plan, &fleet, ProtocolRange::of_this_host());
    assert_eq!(targets(&report), [fleet[0].node_id.as_str()]);
    host.shutdown().await;
}
