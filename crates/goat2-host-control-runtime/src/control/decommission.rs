//! Staged machine decommission (`machine.decommission`, #4437), built on the fleet-wide drain of #4438:
//! drain -> wait for active runs -> remote uninstall/wipe -> Pen 2 leave -> fleet-wide forget -> power-off hook.
//!
//! The hub keeps one [MachineDecommissionRecord] per machine in `<data>/machine-decommissions.json`: every stage has
//! a receipt, a call with the same options resumes from the first unfinished stage, and a finished stage never runs
//! again. While the machine still has active runs (`wait_for_active_runs`) a watcher checks again on its own and
//! carries on once the last run ended. The machine itself answers `PeerRpcBody::MachineDecommission`: `plan` (read
//! only) and `finalize` (it leaves the mesh, then a detached finalizer stops and uninstalls its host and removes only
//! the planned paths). Nothing destructive runs without the person's confirmation: `confirm` must name the machine,
//! and an agent's call needs a person's approval of that exact plan (control gate).

mod machine_side;
mod opencodex;
mod stages;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    MachineDecommissionMode, MachineDecommissionPowerOff, MachineDecommissionRecord,
    MachineDecommissionStage as Stage, MachineDecommissionStageStatus as Status,
    MachineDecommissionState as State,
};
use goat2_fleet::admission::DrainState;
use goat2_fleet::decommission::{self as plan, StageUpdate, WipeRoots};
use goat2_host_peer::rpc::{
    MachineDecommissionStep, MachineDecommissionTargetRequest, MachineDrainAction, PeerRpcBody,
};
use goat2_host_service::decommission::{FinalizePlan, FinalizeWipeItem};
use serde_json::{Value, json};

use crate::api::{ErrorCode, SurfaceResult, WsHost};
use crate::core::Host;
use crate::mcp::remote_dispatch::{FleetPeerCap, MachineDrainAnswer, fleet_peer_call};

pub use machine_side::{handle_peer_decommission, handle_peer_forget};
pub use stages::ask_peer_to_forget;
pub(super) use stages::forget_control;
use stages::*;

// The records, outcomes, options summary and hook checks live in goat2-host-ports (Wave F).
pub use goat2_host_ports::control::decommission::{
    DecommissionRequest, DecommissionStore, FINALIZE_MARKER, RECORDS_FILE, options_summary,
};
use goat2_host_ports::control::decommission::{
    Outcome, clamp, handed_off, now_ms, pen_member, poweroff_command, record_value, tail,
    target_request, write_marker,
};

// ---- side effects ------------------------------------------------------------------------------------------

/// The decommission's effects outside this host's own state; tests replace them per data folder.
#[async_trait]
pub trait DecommissionHooks: Send + Sync {
    /// The machine: leave the Pen 2 mesh (its Pen node files go with it).
    async fn pen_leave(&self, host: &Host) -> Result<(), String>;
    /// The machine: start the detached finalizer (stop, uninstall, wipe). It may block, so it runs on a blocking thread.
    fn start_finalizer(&self, plan: &FinalizePlan) -> Result<Value, String>;
    /// The hub: whether `pen_node_id` is still a member of this hub's mesh.
    async fn pen_member_present(&self, host: &Host, pen_node_id: &str) -> Result<bool, String>;
    /// The hub: revoke `pen_node_id` from the mesh.
    async fn pen_revoke(&self, host: &Host, pen_node_id: &str) -> Result<(), String>;
    /// How often a waiting decommission checks the machine's runs again.
    fn poll_interval(&self) -> Duration {
        Duration::from_secs(5)
    }
    /// How long the hub waits for the machine to leave the mesh before it revokes it.
    fn pen_leave_wait(&self) -> Duration {
        Duration::from_secs(90)
    }
    /// How long the machine waits after answering `finalize` before its teardown starts (so the answer reaches the hub).
    fn finalize_delay(&self) -> Duration {
        Duration::from_secs(2)
    }
    /// How long the hub waits for the machine's teardown to be handed off (its own wipes done, finalizer started).
    fn finalize_wait(&self) -> Duration {
        Duration::from_secs(30 * 60)
    }
    /// How long the machine waits for the hub to read its hand-off receipt before it leaves the mesh anyway.
    fn ack_wait(&self) -> Duration {
        Duration::from_secs(30)
    }
    /// The machine (device `device_id` on the pinned Pen node `pen_node_id`): one `opencodex_child_link` request over
    /// Pen 2 (the OpenCodex cleanup before its teardown).
    async fn opencodex_child_link(
        &self,
        host: &Host,
        device_id: &str,
        pen_node_id: &str,
        request: goat2_contracts::opencodex_child_link::OpenCodexChildLinkRequest,
    ) -> goat2_host_ports::control::decommission_opencodex::ChildLinkAnswer {
        opencodex::child_link_rpc(host, device_id, pen_node_id, request).await
    }
    /// The hub: its own OpenCodex Home links (`ocx link status --json`).
    async fn opencodex_home_links(
        &self,
        host: &Host,
    ) -> goat2_host_service::service::opencodex_home_links::HomeLinksRead {
        host.fleet_updater().local_home_links().await
    }
    /// The hub: a plain `ocx link revoke` of one of its own OpenCodex Home links.
    async fn opencodex_home_revoke(&self, host: &Host, link_id: &str) -> bool {
        host.fleet_updater().local_home_link_revoke(link_id).await
    }
    /// The OpenCodex cleanup's budgets: the machine (status and detach together), then this hub's own OpenCodex.
    fn opencodex_budgets(&self) -> (Duration, Duration) {
        (
            goat2_host_ports::control::decommission_opencodex::CHILD_BUDGET,
            goat2_host_ports::control::decommission_opencodex::HOME_BUDGET,
        )
    }
}

/// The real effects: this machine's Pen control socket and the detached finalizer process.
pub struct SystemDecommissionHooks;

#[async_trait]
impl DecommissionHooks for SystemDecommissionHooks {
    async fn pen_leave(&self, host: &Host) -> Result<(), String> {
        crate::identity::pen_request_within(
            &host.options().data_dir,
            json!({"op": "leave"}),
            Duration::from_secs(60),
        )
        .await
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
    }

    fn start_finalizer(&self, plan: &FinalizePlan) -> Result<Value, String> {
        goat2_host_service::decommission::start_finalizer(plan)
    }

    async fn pen_member_present(&self, host: &Host, pen_node_id: &str) -> Result<bool, String> {
        let ls = crate::identity::pen_ls(&host.options().data_dir)
            .await
            .map_err(|e| format!("{e:?}"))?;
        Ok(pen_member(&ls, pen_node_id).is_some())
    }

    async fn pen_revoke(&self, host: &Host, pen_node_id: &str) -> Result<(), String> {
        let ls = crate::identity::pen_ls(&host.options().data_dir)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let Some(subject) = pen_member(&ls, pen_node_id)
            .and_then(|m| m.get("signPub"))
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            // Gone meanwhile: nothing to revoke.
            return Ok(());
        };
        crate::identity::pen_request_within(
            &host.options().data_dir,
            json!({"op": "revoke", "subject": subject}),
            Duration::from_secs(30),
        )
        .await
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
    }
}

static HOOKS: OnceLock<Mutex<HashMap<PathBuf, Arc<dyn DecommissionHooks>>>> = OnceLock::new();

/// Replaces the decommission effects of the host on `data_dir` (tests).
pub fn set_decommission_hooks(data_dir: &Path, hooks: Arc<dyn DecommissionHooks>) {
    HOOKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(data_dir.to_path_buf(), hooks);
}

fn hooks_for(host: &Host) -> Arc<dyn DecommissionHooks> {
    HOOKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&host.options().data_dir)
        .cloned()
        .unwrap_or_else(|| Arc::new(SystemDecommissionHooks))
}

static STORES: OnceLock<Mutex<HashMap<PathBuf, Arc<DecommissionStore>>>> = OnceLock::new();

/// This hub's decommission records. The first call for a data folder also picks up every decommission a restart
/// interrupted (running or waiting) and carries it on.
pub fn store_for_host(host: &Host) -> Arc<DecommissionStore> {
    let mut map = STORES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if let Some(store) = map.get(&host.options().data_dir) {
        return store.clone();
    }
    let store = Arc::new(DecommissionStore::load(&host.options().data_dir));
    map.insert(host.options().data_dir.clone(), store.clone());
    drop(map);
    if tokio::runtime::Handle::try_current().is_ok() {
        for r in store.list() {
            if matches!(r.state, State::Running | State::Waiting) {
                spawn_watcher(host, &r.node_id);
            }
        }
    }
    store
}

fn bound_member(host: &Host, node_id: &str) -> Option<(String, String)> {
    let links = host.mesh_state().pen_links()?;
    links
        .bound_members()
        .into_iter()
        .find(|(_, device, _)| device == node_id)
        .map(|(pen, _, name)| (pen, name))
}

/// Starts, resumes, previews or aborts the decommission of `req.node_id` (the control surface after its gate).
pub async fn run_decommission(host: &Host, req: DecommissionRequest) -> SurfaceResult {
    if !super::machine::validate_device_id(&req.node_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            "nodeId must start with a letter or digit and use only letters, digits, '.', '_' or '-'.",
            false,
        );
    }
    if WsHost::this_machine(host).is_some_and(|m| m.node_id == req.node_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "cannot_decommission_self",
            "A machine cannot decommission itself: run machine.decommission from another machine of the fleet.",
            false,
        );
    }
    let store = store_for_host(host);
    if req.abort {
        let res = store.update(&req.node_id, |rec| {
            let mut rec = rec?.clone();
            Some(match plan::abort(&mut rec, now_ms()) {
                Ok(started) => (rec.clone(), Ok((rec, started))),
                Err(r) => (rec, Err(r)),
            })
        });
        return match res {
            Ok(Some(Ok((rec, started)))) => SurfaceResult::ok(json!({
                "record": record_value(&rec),
                "startedStage": started.map(Stage::as_str),
                "note": match started {
                    Some(stage) => format!(
                        "Aborted: the {} stage had already started; it finishes and its outcome is recorded, and nothing after it runs.",
                        stage.as_str()
                    ),
                    None if plan::machine_side_started(&rec) => "Aborted: the machine had already started its own teardown, which runs to its end; only the hub's remaining stages were stopped.".to_owned(),
                    None => "Aborted: the machine stays drained; machine.uncordon returns it to work.".to_owned(),
                },
            })),
            Ok(Some(Err(r))) => {
                SurfaceResult::err(ErrorCode::FailedPrecondition, r.reason, r.message, false)
            }
            Ok(None) => SurfaceResult::err(
                ErrorCode::NotFound,
                "decommission_not_found",
                "No decommission of this machine is on record.",
                false,
            ),
            Err(e) => persist_error(&e),
        };
    }
    if let Err(r) = plan::validate_options(&req.options) {
        return SurfaceResult::err(ErrorCode::InvalidRequest, r.reason, r.message, false);
    }
    let member = bound_member(host, &req.node_id);
    if req.dry_run {
        return SurfaceResult::ok(
            json!({ "record": record_value(&preview(host, &req, member).await) }),
        );
    }
    let confirmed = req.confirm.as_deref().is_some_and(|c| {
        c == req.node_id
            || member
                .as_ref()
                .is_some_and(|(_, name)| !name.is_empty() && c == name)
    });
    if !confirmed {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "confirmation_required",
            "A decommission is destructive: pass confirm with the machine's device id (or its name) exactly, after a dryRun preview.",
            false,
        );
    }
    if req.options.power_off == MachineDecommissionPowerOff::ProviderHook
        && let Err((reason, message)) = poweroff_command(
            &host.options().data_dir,
            &req.node_id,
            member.as_ref().map(|m| m.1.as_str()),
            member.as_ref().map(|m| m.0.as_str()),
        )
    {
        return SurfaceResult::err(ErrorCode::FailedPrecondition, reason, message, false);
    }
    let now = now_ms();
    let started = store.update(&req.node_id, |rec| match rec {
        Some(rec) => {
            let mut next = rec.clone();
            Some(match plan::resume(&mut next, &req.options, now) {
                Ok(()) => (next, Ok(())),
                Err(r) => (rec.clone(), Err(r)),
            })
        }
        None => member.as_ref().map(|(pen, name)| {
            (
                plan::new_record(
                    &req.node_id,
                    Some(name.clone()).filter(|n| !n.is_empty()),
                    Some(pen.clone()),
                    req.options,
                    false,
                    now,
                ),
                Ok(()),
            )
        }),
    });
    match started {
        Ok(Some(Ok(()))) => {}
        Ok(Some(Err(r))) => {
            return SurfaceResult::err(ErrorCode::FailedPrecondition, r.reason, r.message, false);
        }
        Ok(None) => {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "machine_not_found",
                "No remote machine is bound to that device id on this host.",
                false,
            );
        }
        Err(e) => return persist_error(&e),
    }
    drive(host, &req.node_id).await;
    match store.get(&req.node_id) {
        Some(rec) => SurfaceResult::ok(json!({ "record": record_value(&rec) })),
        None => SurfaceResult::err(
            ErrorCode::Internal,
            "internal",
            "the record went missing",
            true,
        ),
    }
}

fn persist_error(e: &str) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Internal,
        "persist_failed",
        format!("Could not save the decommission record: {}", clamp(e)),
        true,
    )
}

/// `machine.decommission_status`: one machine's record, or all of them.
pub fn decommission_status(host: &Host, node_id: Option<&str>) -> SurfaceResult {
    let store = store_for_host(host);
    match node_id {
        Some(id) => match store.get(id) {
            Some(rec) => SurfaceResult::ok(json!({ "record": record_value(&rec) })),
            None => SurfaceResult::err(
                ErrorCode::NotFound,
                "decommission_not_found",
                "No decommission of this machine is on record.",
                false,
            ),
        },
        None => SurfaceResult::ok(json!({
            "decommissions": store.list().iter().map(record_value).collect::<Vec<_>>()
        })),
    }
}

/// A dry run: what every stage would do now, read from the machine (`plan`) where it is reachable. Nothing runs
/// and nothing is kept.
async fn preview(
    host: &Host,
    req: &DecommissionRequest,
    member: Option<(String, String)>,
) -> MachineDecommissionRecord {
    let now = now_ms();
    let mut rec = plan::new_record(
        &req.node_id,
        member
            .as_ref()
            .map(|m| m.1.clone())
            .filter(|n| !n.is_empty()),
        member.as_ref().map(|m| m.0.clone()),
        req.options,
        true,
        now,
    );
    let pending = |rec: &mut MachineDecommissionRecord, stage, update: StageUpdate| {
        if plan::stage_enabled(&req.options, stage) {
            plan::set_stage(rec, stage, Status::Pending, update, now);
        }
    };
    let drain = super::machine::machine_drain_state(host, &req.node_id);
    pending(
        &mut rec,
        Stage::Drain,
        StageUpdate::detail(format!(
            "The machine is {} now; it would be drained so no hub places new work there.",
            drain.as_str()
        ))
        .with_data(json!({"drainState": drain.as_str(), "bound": member.is_some()})),
    );
    let target = target_request(&req.options, 0);
    let answer = if member.is_some() {
        Some(
            fleet_peer_call(
                host,
                &req.node_id,
                FleetPeerCap::Decommission,
                PeerRpcBody::MachineDecommission {
                    step: MachineDecommissionStep::Plan,
                    confirm_device_id: req.node_id.clone(),
                    request: target,
                },
            )
            .await,
        )
    } else {
        None
    };
    let machine_plan = match answer {
        Some(MachineDrainAnswer::Answered(res)) => match *res {
            SurfaceResult::Ok { value, .. } => Ok(value),
            SurfaceResult::Error { error } => Err((error.reason, error.message)),
            _ => Err((
                "unexpected_answer".to_owned(),
                "The machine gave no plan.".to_owned(),
            )),
        },
        Some(MachineDrainAnswer::Outdated) => Err((
            "remote_outdated".to_owned(),
            "The machine runs an older GOAT 2 that cannot decommission itself; update it first."
                .to_owned(),
        )),
        Some(MachineDrainAnswer::Unreachable(m) | MachineDrainAnswer::Unknown(m)) => {
            Err(("peer_unreachable".to_owned(), clamp(&m)))
        }
        None => Err((
            "machine_not_found".to_owned(),
            "No remote machine is bound to that device id on this host.".to_owned(),
        )),
    };
    match &machine_plan {
        Ok(p) => {
            let runs = p.get("activeRuns").and_then(Value::as_u64).unwrap_or(0);
            rec.active_runs = u32::try_from(runs).ok();
            pending(
                &mut rec,
                Stage::WaitRuns,
                StageUpdate::detail(format!("{runs} active run(s) on the machine now."))
                    .with_data(json!({"activeRuns": runs})),
            );
            pending(
                &mut rec,
                Stage::UninstallWipe,
                StageUpdate::detail(if req.options.uninstall {
                    "The machine would stop and uninstall its GOAT 2 host and remove exactly these paths."
                } else {
                    "The machine would remove exactly these paths; its host keeps running."
                })
                .with_data(json!({"uninstall": req.options.uninstall, "wipe": p.get("wipe").cloned().unwrap_or(json!([]))})),
            );
        }
        Err((reason, message)) => {
            for stage in [Stage::WaitRuns, Stage::UninstallWipe] {
                pending(
                    &mut rec,
                    stage,
                    StageUpdate::detail(message.clone()).with_reason(reason.clone()),
                );
            }
        }
    }
    pending(
        &mut rec,
        Stage::PenLeave,
        StageUpdate::detail("The machine would leave the Pen 2 mesh; this hub revokes it if it has not left in time.")
            .with_data(json!({"penNodeId": member.as_ref().map(|m| m.0.clone())})),
    );
    let hubs: Vec<String> = other_hubs(host, &req.node_id);
    pending(
        &mut rec,
        Stage::FleetForget,
        StageUpdate::detail(format!(
            "This hub and {} other machine(s) of the fleet would forget it.",
            hubs.len()
        ))
        .with_data(json!({"hubs": hubs})),
    );
    if plan::stage_enabled(&req.options, Stage::PoweroffHook) {
        let update = match poweroff_command(
            &host.options().data_dir,
            &req.node_id,
            member.as_ref().map(|m| m.1.as_str()),
            member.as_ref().map(|m| m.0.as_str()),
        ) {
            Ok((hook, argv)) => StageUpdate::detail(format!(
                "This hub would run the {} power-off hook (without a shell, {} s deadline).",
                hook.provider, hook.timeout_secs
            ))
            .with_data(
                json!({"provider": hook.provider, "argv": argv, "timeoutSecs": hook.timeout_secs}),
            ),
            Err((reason, message)) => StageUpdate::detail(message).with_reason(reason),
        };
        pending(&mut rec, Stage::PoweroffHook, update);
    }
    opencodex::preview(host, &mut rec).await;
    rec.state = State::Planned;
    rec
}

fn other_hubs(host: &Host, node_id: &str) -> Vec<String> {
    let links = host.mesh_state().pen_links();
    links
        .map(|l| {
            l.bound_members()
                .into_iter()
                .map(|(_, device, _)| device)
                .filter(|d| d != node_id)
                .collect()
        })
        .unwrap_or_default()
}

// ---- the driver ------------------------------------------------------------------------------------------

/// Runs stages until the record is done, waits, fails or is aborted. One driver per machine at a time.
pub async fn drive(host: &Host, node_id: &str) {
    let store = store_for_host(host);
    let driver = store.driver(node_id);
    let _held = driver.lock().await;
    loop {
        let Some(rec) = store.get(node_id) else {
            return;
        };
        if matches!(
            rec.state,
            State::Done | State::Failed | State::Aborted | State::Planned
        ) {
            return;
        }
        let Some(stage) = plan::next_stage(&rec) else {
            return;
        };
        let now = now_ms();
        // The one call that starts the OpenCodex cleanup stage for the first time marks, in the same record write, that
        // an attempt began; only that call may look its targets up. Any later call (a retry, or a resume after a
        // restart or a lost save) acts only on targets an attempt kept, else on nothing.
        let running = store.update(node_id, |r| {
            let r = r?;
            if r.state == State::Aborted {
                return None;
            }
            let mut next = r.clone();
            let mut first_cleanup = false;
            if next
                .stage(stage)
                .is_some_and(|s| s.status != Status::Waiting)
            {
                if plan::opencodex_cleanup_stage(&next) == Some(stage)
                    && let Some(receipt) = next
                        .stages
                        .iter_mut()
                        .find(|s| s.stage == stage && s.attempts == 0)
                {
                    first_cleanup = true;
                    receipt.data = Some(
                        goat2_host_ports::control::decommission_opencodex::with_summary(
                            receipt.data.take(),
                            goat2_host_ports::control::decommission_opencodex::attempt_started(),
                        ),
                    );
                }
                plan::set_stage(
                    &mut next,
                    stage,
                    Status::Running,
                    StageUpdate::default(),
                    now,
                );
            }
            Some((next, first_cleanup))
        });
        let first_cleanup = match running {
            Ok(Some(first)) => first,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(node = %node_id, %e, "decommission record could not be saved; stopping");
                return;
            }
        };
        let outcome = run_stage(
            host,
            &store.get(node_id).unwrap_or(rec),
            stage,
            first_cleanup,
        )
        .await;
        let waiting = outcome.status == Status::Waiting;
        let stop = outcome.status != Status::Done;
        let mut aborted = false;
        let saved = store.update(node_id, |r| {
            let r = r?;
            // An abort that came while this stage ran keeps the record aborted; the stage's real outcome is still
            // recorded (its side effect happened), and nothing after it runs.
            aborted = r.state == State::Aborted;
            let mut next = r.clone();
            if let Some(runs) = outcome.active_runs {
                next.active_runs = Some(runs);
            }
            if let Some(deadline) = outcome.wait_deadline_ms {
                next.wait_deadline_ms = Some(deadline);
            }
            plan::set_stage(&mut next, stage, outcome.status, outcome.update, now_ms());
            Some((next, ()))
        });
        if !matches!(saved, Ok(Some(()))) || aborted {
            return;
        }
        if waiting {
            spawn_watcher(host, node_id);
        }
        if stop {
            return;
        }
    }
}

/// Checks a waiting (or restart-interrupted) decommission again every poll interval until it is no longer waiting.
fn spawn_watcher(host: &Host, node_id: &str) {
    let store = store_for_host_no_resume(host);
    if let Some(store) = &store
        && !store
            .watchers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(node_id.to_owned())
    {
        return;
    }
    let host = host.clone();
    let node_id = node_id.to_owned();
    let interval = hooks_for(&host).poll_interval();
    tokio::spawn(async move {
        let mut first = true;
        loop {
            if !first {
                tokio::time::sleep(interval).await;
            }
            first = false;
            let store = store_for_host(&host);
            match store.get(&node_id).map(|r| r.state) {
                Some(State::Waiting | State::Running) => {}
                _ => break,
            }
            Box::pin(drive(&host, &node_id)).await;
            if store.get(&node_id).map(|r| r.state) != Some(State::Waiting) {
                break;
            }
        }
        if let Some(store) = store_for_host_no_resume(&host) {
            store
                .watchers
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&node_id);
        }
    });
}

fn store_for_host_no_resume(host: &Host) -> Option<Arc<DecommissionStore>> {
    STORES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&host.options().data_dir)
        .cloned()
}

// ---- MCP -------------------------------------------------------------------------------------------------

/// `machine.decommission`: a dry run needs no approval; abort needs settings.write; a real run needs a person's
/// approval of this exact machine and plan (control gate), plus `confirm`.
pub async fn mcp_decommission(
    host: &Host,
    caller: &crate::api::Caller,
    args: crate::api::MachineDecommissionArgs,
) -> SurfaceResult {
    let node_id = match super::machine::resolve_drain_node(
        host,
        args.node_id.as_deref(),
        args.host.as_deref(),
    ) {
        Ok(id) => id,
        Err(res) => return res,
    };
    let options = args.options();
    let _fenced = if args.dry_run {
        None
    } else {
        let target = if args.abort {
            format!("abort:{node_id}")
        } else {
            let name = match WsHost::this_machine(host) {
                Some(this) if this.node_id == node_id => Some(this.name),
                _ => bound_member(host, &node_id).map(|(_, name)| name),
            };
            let plan = options_summary(&options);
            format!("{node_id}|{plan}\n{}", name.unwrap_or_default())
        };
        match super::gate::fence_and_authorize_write(
            host,
            caller,
            "machine.decommission",
            Some(&target),
        )
        .await
        {
            Ok(guard) => Some(guard),
            Err(res) => return res,
        }
    };
    let mut res = run_decommission(
        host,
        DecommissionRequest {
            node_id,
            options,
            dry_run: args.dry_run,
            confirm: args.confirm,
            abort: args.abort,
        },
    )
    .await;
    if let SurfaceResult::Ok { ref mut value, .. } = res {
        super::redact_host_value(host, value);
    }
    res
}

/// `machine.decommission_status`.
pub fn mcp_decommission_status(
    host: &Host,
    args: crate::api::MachineDecommissionStatusArgs,
) -> SurfaceResult {
    if args.node_id.is_none() && args.host.is_none() {
        return decommission_status(host, None);
    }
    // A forgotten machine no longer resolves by host; its device id still names its record.
    let node_id = match (&args.node_id, &args.host) {
        (Some(id), None) => id.clone(),
        _ => match super::machine::resolve_drain_node(
            host,
            args.node_id.as_deref(),
            args.host.as_deref(),
        ) {
            Ok(id) => id,
            Err(res) => return res,
        },
    };
    decommission_status(host, Some(&node_id))
}
