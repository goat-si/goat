//! The decommission stages the hub runs one by one (drain, wait for runs, finalize, Pen leave, fleet
//! forget, power-off). Split out of control/decommission.rs (Wave F).

use super::*;

#[allow(clippy::result_large_err)] // reason: a stage outcome is built once per stage, as SurfaceResult in machine::resolve_drain_node
pub(super) fn answer_failure(answer: MachineDrainAnswer) -> Result<Value, Outcome> {
    match answer {
        MachineDrainAnswer::Answered(res) => match *res {
            SurfaceResult::Ok { value, .. } => Ok(value),
            SurfaceResult::Error { error } => Err(Outcome::failed(&error.reason, error.message)),
            _ => Err(Outcome::failed(
                "unexpected_answer",
                "The machine gave an answer GOAT cannot use.",
            )),
        },
        MachineDrainAnswer::Outdated => Err(Outcome::failed(
            "remote_outdated",
            "The machine runs an older GOAT 2 that cannot decommission itself; update it, then call again.",
        )),
        MachineDrainAnswer::Unreachable(m) => Err(Outcome::failed(
            "peer_unreachable",
            format!(
                "The machine was not reached ({}); call again once it is online.",
                clamp(&m)
            ),
        )),
        MachineDrainAnswer::Unknown(m) => Err(Outcome::failed(
            "unknown_outcome",
            format!(
                "The request reached the machine but no answer came back ({}); calling again is safe (the machine answers a repeated request with its first receipt).",
                clamp(&m)
            ),
        )),
    }
}

pub(super) async fn machine_call(
    host: &Host,
    rec: &MachineDecommissionRecord,
    step: MachineDecommissionStep,
    request: MachineDecommissionTargetRequest,
) -> MachineDrainAnswer {
    fleet_peer_call(
        host,
        &rec.node_id,
        FleetPeerCap::Decommission,
        PeerRpcBody::MachineDecommission {
            step,
            confirm_device_id: rec.node_id.clone(),
            request,
        },
    )
    .await
}

pub(super) async fn run_stage(
    host: &Host,
    rec: &MachineDecommissionRecord,
    stage: Stage,
    first_cleanup: bool,
) -> Outcome {
    // A retiring plan first detaches the machine's OpenCodex Child link and revokes this hub's recorded Home links to
    // it, before the machine is asked to tear itself down or leave, or is forgotten. Best effort: it never stops the
    // stage, and its summary (with the targets it froze) is kept in the stage's data whatever the stage's outcome.
    let opencodex = match plan::opencodex_cleanup_stage(rec) {
        Some(first) if first == stage => {
            Some(super::opencodex::cleanup(host, rec, stage, first_cleanup).await)
        }
        _ => None,
    };
    let mut outcome = match stage {
        Stage::Drain => stage_drain(host, rec).await,
        Stage::WaitRuns => stage_wait_runs(host, rec).await,
        Stage::UninstallWipe => {
            stage_finalize(host, rec, target_request(&rec.options, rec.created_at_ms)).await
        }
        Stage::PenLeave => stage_pen_leave(host, rec).await,
        Stage::FleetForget => stage_fleet_forget(host, rec).await,
        Stage::PoweroffHook => stage_poweroff(host, rec).await,
    };
    if let Some(summary) = opencodex {
        outcome.update.data = Some(
            goat2_host_ports::control::decommission_opencodex::with_summary(
                outcome.update.data.take(),
                summary,
            ),
        );
    }
    outcome
}

pub(super) async fn stage_drain(host: &Host, rec: &MachineDecommissionRecord) -> Outcome {
    match crate::control::machine::set_machine_drain(host, &rec.node_id, MachineDrainAction::Drain)
        .await
    {
        SurfaceResult::Ok { value, .. } => {
            // The machine tears itself down only once it no longer takes work: a drain that stayed on this hub
            // (an older or unreachable machine) is not enough, and a later call retries it.
            if value.get("fleetWide").and_then(Value::as_bool) == Some(false) {
                let why = value
                    .get("fallbackMessage")
                    .and_then(Value::as_str)
                    .unwrap_or("the machine was not reached")
                    .to_owned();
                return Outcome {
                    update: StageUpdate::detail(format!(
                        "Only this hub stopped placing work there ({}); the machine must drain itself before it can be torn down. Call again once it is reachable and up to date.",
                        clamp(&why)
                    ))
                    .with_reason("drain_not_fleet_wide")
                    .with_data(value),
                    ..Outcome::failed("drain_not_fleet_wide", "")
                };
            }
            Outcome::done(
                StageUpdate::detail("Drained for the whole fleet: no hub places new work there.")
                    .with_data(value),
            )
        }
        SurfaceResult::Error { error } if error.reason == "already_drained" => {
            Outcome::done(StageUpdate::detail("Already drained."))
        }
        SurfaceResult::Error { error } => Outcome::failed(&error.reason, error.message),
        _ => Outcome::failed("unexpected_answer", "The drain needs a person's answer."),
    }
}

pub(super) async fn stage_wait_runs(host: &Host, rec: &MachineDecommissionRecord) -> Outcome {
    let now = now_ms();
    let deadline = rec
        .wait_deadline_ms
        .unwrap_or_else(|| now.saturating_add(rec.options.wait_timeout_secs.saturating_mul(1000)));
    let answer = machine_call(
        host,
        rec,
        MachineDecommissionStep::Plan,
        target_request(&rec.options, rec.created_at_ms),
    )
    .await;
    let waiting = |detail: String, reason: &str, runs: Option<u32>| Outcome {
        status: Status::Waiting,
        update: StageUpdate::detail(detail).with_reason(reason),
        active_runs: runs,
        wait_deadline_ms: Some(deadline),
    };
    let value = match answer {
        MachineDrainAnswer::Unreachable(m) | MachineDrainAnswer::Unknown(m)
            if rec.options.mode == MachineDecommissionMode::WaitForActiveRuns && now < deadline =>
        {
            return waiting(
                format!(
                    "The machine is not reachable now ({}); checking again.",
                    clamp(&m)
                ),
                "peer_unreachable",
                None,
            );
        }
        other => match answer_failure(other) {
            Ok(v) => v,
            Err(o) => return o,
        },
    };
    let runs = value
        .get("activeRuns")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    if runs == 0 {
        let mut o = Outcome::done(StageUpdate::detail("No active run is left on the machine."));
        o.active_runs = Some(0);
        return o;
    }
    let mut out = match rec.options.mode {
        MachineDecommissionMode::FailIfBusy => Outcome::failed(
            "active_runs_remaining",
            format!(
                "The machine still has {runs} active run(s) (fail_if_busy); call again once they ended."
            ),
        ),
        MachineDecommissionMode::InterruptAndStop => Outcome::done(
            StageUpdate::detail(format!(
                "{runs} active run(s) will be interrupted by the machine before it stops."
            ))
            .with_reason("interrupting"),
        ),
        MachineDecommissionMode::WaitForActiveRuns if now >= deadline => Outcome::failed(
            "wait_timeout",
            format!(
                "The machine still has {runs} active run(s) after {} s; it stays drained. Call again to wait longer, or use interrupt_and_stop.",
                rec.options.wait_timeout_secs
            ),
        ),
        MachineDecommissionMode::WaitForActiveRuns => waiting(
            format!(
                "Draining: waiting on {runs} active run(s), then the machine is wiped and shut down."
            ),
            "active_runs_remaining",
            Some(runs),
        ),
    };
    out.active_runs = Some(runs);
    out
}

pub(super) async fn stage_finalize(
    host: &Host,
    rec: &MachineDecommissionRecord,
    request: MachineDecommissionTargetRequest,
) -> Outcome {
    if let Err(o) =
        answer_failure(machine_call(host, rec, MachineDecommissionStep::Finalize, request).await)
    {
        return o;
    }
    // The machine accepted: follow its own receipt (read with `plan`) until it has done its wipes and started its
    // finalizer. Reading it is also the machine's sign to leave the mesh.
    let hooks = hooks_for(host);
    let until = tokio::time::Instant::now() + hooks.finalize_wait();
    loop {
        let answer = machine_call(host, rec, MachineDecommissionStep::Plan, request).await;
        let receipt = match answer_failure(answer) {
            Ok(v) => v.get("finalize").cloned().unwrap_or(Value::Null),
            Err(o) => {
                return Outcome::failed(
                    "unknown_outcome",
                    format!(
                        "The machine accepted its teardown but its receipt could not be read ({}); calling again is safe.",
                        o.update.detail.unwrap_or_default()
                    ),
                );
            }
        };
        match receipt.get("phase").and_then(Value::as_str) {
            Some("handed_off") => return handed_off(request, receipt),
            Some("failed") => {
                let reason = receipt
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("teardown_failed")
                    .to_owned();
                let message = receipt
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("The machine's teardown did not start.")
                    .to_owned();
                let mut o = Outcome::failed(&reason, message);
                o.update.data = Some(receipt);
                return o;
            }
            _ if tokio::time::Instant::now() >= until => {
                return Outcome::failed(
                    "teardown_timeout",
                    "The machine has not finished its own wipes in time; call again to keep following it.",
                );
            }
            _ => tokio::time::sleep(hooks.poll_interval()).await,
        }
    }
}

pub(super) async fn stage_pen_leave(host: &Host, rec: &MachineDecommissionRecord) -> Outcome {
    // Without the uninstall/wipe stage nothing asked the machine to leave yet.
    if rec
        .stage(Stage::UninstallWipe)
        .is_some_and(|s| s.status == Status::Skipped)
    {
        let request = MachineDecommissionTargetRequest {
            leave_mesh: true,
            interrupt_runs: rec.options.mode == MachineDecommissionMode::InterruptAndStop,
            operation: rec.created_at_ms,
            ..Default::default()
        };
        let ask = stage_finalize(host, rec, request).await;
        if ask.status != Status::Done && ask.update.reason.as_deref() != Some("peer_unreachable") {
            return ask;
        }
    }
    let Some(pen) = rec.pen_node_id.as_deref() else {
        return Outcome::failed(
            "pen_node_unknown",
            "This hub does not know the machine's Pen node.",
        );
    };
    let hooks = hooks_for(host);
    let until = tokio::time::Instant::now() + hooks.pen_leave_wait();
    loop {
        match hooks.pen_member_present(host, pen).await {
            Ok(false) => {
                return Outcome::done(
                    StageUpdate::detail("The machine left the Pen 2 mesh.")
                        .with_reason("left")
                        .with_data(json!({"penNodeId": pen})),
                );
            }
            Ok(true) if tokio::time::Instant::now() < until => {
                tokio::time::sleep(Duration::from_secs(1).min(hooks.pen_leave_wait())).await;
            }
            Ok(true) => break,
            Err(e) => {
                return Outcome::failed(
                    "pen_unavailable",
                    format!("This hub's Pen did not answer ({e}); call again once it runs."),
                );
            }
        }
    }
    match hooks.pen_revoke(host, pen).await {
        Ok(()) => Outcome::done(
            StageUpdate::detail(
                "The machine had not left the mesh in time, so this hub revoked it.",
            )
            .with_reason("revoked")
            .with_data(json!({"penNodeId": pen})),
        ),
        Err(e) => Outcome::failed(
            "revoke_failed",
            format!("The machine is still in the mesh and this hub could not revoke it ({e})."),
        ),
    }
}

pub(super) async fn stage_fleet_forget(host: &Host, rec: &MachineDecommissionRecord) -> Outcome {
    let mut hubs = Vec::new();
    let mut unreached = 0;
    let mut outdated = 0;
    for hub in other_hubs(host, &rec.node_id) {
        let outcome = match peer_forget(host, &hub, &rec.node_id).await {
            MachineDrainAnswer::Answered(res) => match *res {
                SurfaceResult::Ok { value, .. } => {
                    if value.get("forgotten").and_then(Value::as_bool) == Some(true) {
                        "forgotten"
                    } else {
                        "not_bound"
                    }
                }
                _ => {
                    unreached += 1;
                    "refused"
                }
            },
            MachineDrainAnswer::Outdated => {
                outdated += 1;
                "outdated"
            }
            MachineDrainAnswer::Unreachable(_) | MachineDrainAnswer::Unknown(_) => {
                unreached += 1;
                "unreachable"
            }
        };
        hubs.push(json!({"deviceId": hub, "outcome": outcome}));
    }
    let local = forget_locally(host, &rec.node_id);
    let record = forget_control(host, &rec.node_id, true).await;
    let data = json!({"hubs": hubs, "local": local, "controlRecord": record});
    if record == "error" {
        let mut outcome = Outcome::failed(
            "raft_member_remaining",
            "Could not confirm learner removal. Retry when the control leader is available.",
        );
        outcome.update.data = Some(data);
        return outcome;
    }
    if unreached > 0 {
        return Outcome {
            update: StageUpdate::detail(format!(
                "This hub forgot the machine, but {unreached} other machine(s) were not reached; call again to retry them."
            ))
            .with_reason("forget_incomplete")
            .with_data(data),
            ..Outcome::failed("forget_incomplete", "")
        };
    }
    if outdated > 0 {
        // An older hub cannot forget a machine from another one; it keeps the binding until a person forgets it
        // there (machine.forget) or it is updated. Retrying would not change that.
        return Outcome::done(
            StageUpdate::detail(format!(
                "Every current hub forgot the machine; {outdated} hub(s) run an older GOAT 2 and still list it until machine.forget runs there."
            ))
            .with_reason("forgot_partially")
            .with_data(data),
        );
    }
    let detail = if record == "voter_kept" {
        "Every hub forgot the machine. Its control record vote requires a separate membership change."
    } else {
        "Every hub of the fleet forgot the machine."
    };
    Outcome::done(StageUpdate::detail(detail).with_data(data))
}

/// Asks the bound machine `hub` to forget `device_id` (`PeerRpcBody::MachineForget`, #4437): its answer, or
/// `<reason>: <message>` (`remote_outdated`, `peer_unreachable`, `unknown_outcome` or the machine's refusal).
pub async fn ask_peer_to_forget(host: &Host, hub: &str, device_id: &str) -> Result<Value, String> {
    match peer_forget(host, hub, device_id).await {
        MachineDrainAnswer::Answered(res) => match *res {
            SurfaceResult::Ok { value, .. } => Ok(value),
            SurfaceResult::Error { error } => Err(format!("{}: {}", error.reason, error.message)),
            _ => Err("unexpected_answer: no answer".to_owned()),
        },
        MachineDrainAnswer::Outdated => Err("remote_outdated: older GOAT 2".to_owned()),
        MachineDrainAnswer::Unreachable(m) => Err(format!("peer_unreachable: {m}")),
        MachineDrainAnswer::Unknown(m) => Err(format!("unknown_outcome: {m}")),
    }
}

pub(super) async fn peer_forget(host: &Host, hub: &str, device_id: &str) -> MachineDrainAnswer {
    fleet_peer_call(
        host,
        hub,
        FleetPeerCap::Forget,
        PeerRpcBody::MachineForget {
            device_id: device_id.to_owned(),
        },
    )
    .await
}

// A follower may hear about the removal only after its peer-forget
// response lets the leader continue. Only the initiating hub waits for it.
pub(in crate::control) async fn forget_control(
    host: &Host,
    machine: &str,
    wait: bool,
) -> &'static str {
    use crate::control_plane::{ControlPlaneState, LearnerRemoval};
    let cp = host.control_plane();
    if cp.state() == ControlPlaneState::Disabled {
        return "not_member";
    }
    let mut changes = cp.watch_membership();
    let attempt = async {
        // Keep Raft's membership future out of the already deep layout of
        // the decommission driver and its callers.
        match Box::pin(cp.remove_learner(machine)).await {
            Ok(LearnerRemoval::Removed) => return "removed",
            Ok(LearnerRemoval::NotMember) => return "not_member",
            Ok(LearnerRemoval::Voter) => return "voter_kept",
            Err(error) => tracing::debug!(%error, "learner removal not confirmed locally"),
        }
        loop {
            let Some(node) = cp.node() else {
                return "error";
            };
            let view = node.metrics_view();
            if view.voters.iter().any(|v| v == machine) {
                return "voter_kept";
            }
            if !view.learners.iter().any(|l| l == machine) {
                return "not_member";
            }
            if !wait || changes.changed().await.is_err() {
                return "error";
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(3), attempt)
        .await
        .unwrap_or("error")
}

/// Forgets `device_id` on this host: its binding (and hidden flag) and this host's own drain entry for it.
pub(super) fn forget_locally(host: &Host, device_id: &str) -> bool {
    let links = host.mesh_state().pen_links();
    let forgotten = links.is_some_and(|l| l.forget(device_id));
    let registry = crate::control::machine::drain_registry_for_host(host);
    if registry.state(device_id) != DrainState::Active
        && let Err(e) = registry.uncordon(device_id)
    {
        tracing::warn!(node = %device_id, %e, "could not drop a forgotten machine's drain entry");
    }
    host.scheduler().touch();
    forgotten
}

pub(super) async fn stage_poweroff(host: &Host, rec: &MachineDecommissionRecord) -> Outcome {
    let (hook, argv) = match poweroff_command(
        &host.options().data_dir,
        &rec.node_id,
        rec.name.as_deref(),
        rec.pen_node_id.as_deref(),
    ) {
        Ok(found) => found,
        Err((reason, message)) => return Outcome::failed(reason, message),
    };
    // The VM stops only once the machine's own teardown is known to be under way: it left the mesh by itself, which
    // it does only after its finalizer started and was released. A machine this hub had to revoke may never have
    // started its finalizer, so its power-off waits for a person.
    let unverified = rec.options.uninstall || rec.options.wipe.goat_data;
    let left_itself = rec
        .stage(Stage::PenLeave)
        .is_some_and(|s| s.status == Status::Done && s.reason.as_deref() == Some("left"));
    if unverified && rec.options.leave_mesh && !left_itself {
        return Outcome::failed(
            "teardown_unconfirmed",
            "The machine did not leave the mesh by itself, so this hub cannot tell whether its finalizer (uninstall, data folder) started. Check the machine, then power it off in its provider.",
        );
    }
    // Give the machine's finalizer time to finish after it left the mesh before its VM stops.
    if let Some(left) = rec
        .stage(Stage::PenLeave)
        .filter(|s| s.status == Status::Done)
        .and_then(|s| s.finished_at_ms)
    {
        let ready = left.saturating_add(hook.grace_secs.saturating_mul(1000));
        let now = now_ms();
        if ready > now {
            tokio::time::sleep(Duration::from_millis(ready - now)).await;
        }
    }
    let program = match goat2_engine_api::vault_fence::program::unchangeable(&argv[0]) {
        Ok(program) => program,
        Err(error) => return Outcome::failed("hook_not_started", error.to_string()),
    };
    let mut std_cmd = std::process::Command::new(program);
    std_cmd.args(&argv[1..]);
    goat2_engine_api::process::scrub_host_runtime_env(&mut std_cmd);
    std_cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        std_cmd.no_console_window();
    }
    let mut cmd = tokio::process::Command::from(std_cmd);
    cmd.kill_on_drop(true);
    let run = tokio::time::timeout(
        Duration::from_secs(hook.timeout_secs),
        goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
    )
    .await;
    let data = |exit: Option<i32>, out: &[u8], err: &[u8]| {
        let mut d = json!({"provider": hook.provider, "argv": argv, "exitCode": exit, "stdout": tail(out), "stderr": tail(err)});
        crate::control::redact_host_value(host, &mut d);
        d
    };
    match run {
        Err(_) => Outcome::failed(
            "poweroff_timeout",
            format!(
                "The {} power-off hook did not finish within {} s; check the VM in its provider.",
                hook.provider, hook.timeout_secs
            ),
        ),
        Ok(Err(e)) => Outcome::failed(
            "poweroff_failed",
            format!("The power-off hook could not start: {e}"),
        ),
        Ok(Ok(out)) if out.status.success() => Outcome::done(
            StageUpdate::detail(format!(
                "The {} power-off hook finished, {} s after the machine left the mesh (its finalizer's own end is not visible from this hub).",
                hook.provider, hook.grace_secs
            ))
                .with_data(data(out.status.code(), &out.stdout, &out.stderr)),
        ),
        Ok(Ok(out)) => {
            let d = data(out.status.code(), &out.stdout, &out.stderr);
            Outcome {
                update: StageUpdate::detail(format!(
                    "The {} power-off hook failed (exit {:?}): {}. The machine is already torn down; power it off in its provider, or fix the hook and call again.",
                    hook.provider,
                    out.status.code(),
                    clamp(d["stderr"].as_str().unwrap_or(""))
                ))
                .with_reason("poweroff_failed")
                .with_data(d),
                ..Outcome::failed("poweroff_failed", "")
            }
        }
    }
}

#[cfg(test)]
async fn granted_learner() -> (Host, tempfile::TempDir) {
    use goat2_host_mesh::control_plane::{
        ControlPlaneConfig, ControlPlaneHandle, ControlPlaneMode,
    };
    let (host, dir) = goat2_host_core::core::test_hosts::make_host().await;
    let cp = ControlPlaneHandle::start(ControlPlaneConfig {
        mode: ControlPlaneMode::Auto,
        ..ControlPlaneConfig::standalone(dir.path().to_owned(), "local-dev".into())
    })
    .await
    .unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    cp.wait_for_leader(Duration::from_secs(10)).await.unwrap();
    let node = cp.node().unwrap();
    let id = ControlPlaneHandle::auto_node_id(&node.lineage().id, "second");
    // Recreate a restart with an applied learner and no surviving join task.
    let wait = node.raft().wait(Some(Duration::from_secs(5)));
    tokio::select! {
        result = node.add_learner(id, "second") => panic!("unexpected join: {result:?}"),
        result = wait.metrics(
            |m| m.committed_membership_config.membership().get_node(&id).is_some(),
            "committed learner",
        ) => { result.unwrap(); }
    }
    // Forget must report a residual learner when the Hub still needs it.
    use goat2_control::state::{Command, HubCommand, HubGrant, LineageId, Response};
    node.record_entry_format().await.unwrap();
    for command in [
        Command::SetHome {
            machine: "local-dev".into(),
        },
        Command::PoolMainClaim {
            machine: "local-dev".into(),
            node: node.id(),
            bot_id: "goat".into(),
        },
        HubCommand::Initialize {
            owner: "local-dev".into(),
            node: node.id(),
            roster: [("local-dev/goat".into(), "goat".into())].into(),
        }
        .into(),
        HubCommand::Assign {
            generation: 1,
            digest: "a".repeat(64),
        }
        .into(),
        HubCommand::Grant {
            grant: HubGrant {
                generation: 1,
                operation: "adopt".into(),
                source: LineageId {
                    n: 1,
                    id: "other".into(),
                },
                destination: node.lineage().clone(),
                machine: "second".into(),
                node: id,
                digest: "b".repeat(64),
            },
        }
        .into(),
    ] {
        let reply = node.propose(command).await.unwrap().1;
        assert!(
            matches!(
                reply,
                Response::HomeSet
                    | Response::PoolMain { won: true, .. }
                    | Response::HubApplied { .. }
            ),
            "{reply:?}"
        );
    }
    (host, dir)
}

#[cfg(test)]
#[tokio::test]
async fn machine_forget_6212_reports_partial_and_retries_after_unbinding() {
    use crate::api::SurfaceResult;
    use crate::pen_links::{Bindings, IdentityAlerts, PeerTransport, PenLinks, TransportFuture};
    use std::sync::Arc;
    struct Offline;
    impl PeerTransport for Offline {
        fn open(&self, _: goat2_mesh::pen::ServiceTarget) -> TransportFuture {
            Box::pin(std::future::pending())
        }
    }
    let (host, _dir) = granted_learner().await;
    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind(
            "second",
            "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "2026-12-17T00:00:00Z",
        )
        .unwrap();
    *host.pen_links_slot().lock().unwrap() = Some(PenLinks::with_transport(
        Arc::new(Offline),
        "here".into(),
        goat2_host_mesh::remote_links::RemoteLinks::new(),
        bindings.clone(),
        Arc::new(IdentityAlerts::default()),
        None,
    ));
    let forget =
        |key: &str| crate::control::machine::forget_authorized(&host, "second", key.to_owned());
    let SurfaceResult::Ok { value: partial, .. } = forget("first").await else {
        panic!("binding not forgotten")
    };
    assert!(bindings.node_of("second").is_none());
    assert_eq!(partial["controlRecord"], "error");
    assert_eq!(
        partial["controlRecordRemoved"], false,
        "missing partial outcome"
    );
    assert!(
        partial["retryHint"]
            .as_str()
            .unwrap()
            .contains("machine.forget")
    );
    let cp = host.control_plane();
    let node = cp.node().unwrap();
    node.propose(
        goat2_control::state::HubCommand::Abort {
            generation: 1,
            operation: "adopt".into(),
        }
        .into(),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok {
        value: complete, ..
    } = forget("retry").await
    else {
        panic!("unbound retry refused")
    };
    assert_eq!(complete["controlRecordRemoved"], true);
    assert_eq!(complete["controlRecord"], "removed");
    assert!(node.metrics_view().learners.is_empty());
    host.shutdown().await;
    cp.shutdown().await;
}

#[cfg(test)]
#[tokio::test]
async fn fleet_forget_6212_removes_learner_and_keeps_voter() {
    use goat2_control::state::{HubCommand, Response};
    let (host, _dir) = granted_learner().await;
    let cp = host.control_plane();
    let node = cp.node().unwrap();
    let record = |name: &str| {
        plan::new_record(
            name,
            None,
            None,
            serde_json::from_value(json!({})).unwrap(),
            false,
            0,
        )
    };
    let blocked = stage_fleet_forget(&host, &record("second")).await;
    assert_eq!(blocked.status, Status::Failed);
    assert_eq!(
        blocked.update.reason.as_deref(),
        Some("raft_member_remaining")
    );
    assert_eq!(blocked.update.data.unwrap()["controlRecord"], "error");
    assert_eq!(node.metrics_view().learners, ["second"]);
    let abort = HubCommand::Abort {
        generation: 1,
        operation: "adopt".into(),
    };
    assert!(matches!(
        node.propose(abort.into()).await.unwrap().1,
        Response::HubApplied { .. }
    ));
    for (name, expected) in [
        ("second", "removed"),
        ("second", "not_member"),
        ("local-dev", "voter_kept"),
    ] {
        let outcome = stage_fleet_forget(&host, &record(name)).await;
        assert_eq!(outcome.status, Status::Done);
        assert!(
            node.metrics_view().learners.is_empty(),
            "forgotten learner still present"
        );
        assert_eq!(outcome.update.data.unwrap()["controlRecord"], expected);
    }
    host.shutdown().await;
    cp.shutdown().await;
}

#[cfg(test)]
#[tokio::test]
async fn peer_forget_and_teardown_require_settings_access() {
    let (host, _dir) = goat2_host_core::core::test_hosts::make_host().await;
    let peer = goat2_host_peer::peer::Peer {
        node_id: "other".into(),
        name: "other".into(),
    };
    for body in [
        PeerRpcBody::MachineForget {
            device_id: "second".into(),
        },
        PeerRpcBody::MachineDecommission {
            step: MachineDecommissionStep::Plan,
            confirm_device_id: "second".into(),
            request: Default::default(),
        },
    ] {
        let response = crate::mcp::remote_dispatch::handle_peer_rpc_body(
            &host,
            &peer,
            "denied".into(),
            body,
            None,
        )
        .await;
        assert_eq!(response.error.unwrap().code, ErrorCode::PermissionDenied);
    }
    host.shutdown().await;
}
