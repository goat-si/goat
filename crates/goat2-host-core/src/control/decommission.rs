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

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    MachineDecommissionMode, MachineDecommissionOptions, MachineDecommissionPowerOff,
    MachineDecommissionRecord, MachineDecommissionStage as Stage,
    MachineDecommissionStageStatus as Status, MachineDecommissionState as State,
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

/// The hub's decommission records, next to its other machine state.
pub const RECORDS_FILE: &str = "machine-decommissions.json";
/// The machine's own marker of an accepted finalize (it answers a repeated finalize from it).
pub const FINALIZE_MARKER: &str = "decommission-finalize.json";

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn clamp(message: &str) -> String {
    message
        .chars()
        .filter(|c| !c.is_control())
        .take(400)
        .collect()
}

// ---- side effects ------------------------------------------------------------------------------------------

/// The decommission's effects outside this host's own state; tests replace them per data folder.
#[async_trait]
pub trait DecommissionHooks: Send + Sync {
    /// The machine: leave the Pen 2 mesh (its Pen node files go with it).
    async fn pen_leave(&self, host: &Host) -> Result<(), String>;
    /// The machine: start the detached finalizer (stop and uninstall the host, wipe).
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
}

/// The real effects: this machine's Pen control socket and the detached finalizer process.
pub struct SystemDecommissionHooks;

#[async_trait]
impl DecommissionHooks for SystemDecommissionHooks {
    async fn pen_leave(&self, host: &Host) -> Result<(), String> {
        crate::identity::pen_request_within(
            &host.inner.opts.data_dir,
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
        let ls = crate::identity::pen_ls(&host.inner.opts.data_dir)
            .await
            .map_err(|e| format!("{e:?}"))?;
        Ok(pen_member(&ls, pen_node_id).is_some())
    }

    async fn pen_revoke(&self, host: &Host, pen_node_id: &str) -> Result<(), String> {
        let ls = crate::identity::pen_ls(&host.inner.opts.data_dir)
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
            &host.inner.opts.data_dir,
            json!({"op": "revoke", "subject": subject}),
            Duration::from_secs(30),
        )
        .await
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
    }
}

/// The member of a Pen `ls` answer with this node id.
fn pen_member<'a>(ls: &'a Value, pen_node_id: &str) -> Option<&'a Value> {
    ls.get("members")?
        .as_array()?
        .iter()
        .find(|m| m.get("nodeId").and_then(Value::as_str) == Some(pen_node_id))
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
        .get(&host.inner.opts.data_dir)
        .cloned()
        .unwrap_or_else(|| Arc::new(SystemDecommissionHooks))
}

// ---- the hub's records -------------------------------------------------------------------------------------

/// The hub's decommission records, persisted on every change.
pub struct DecommissionStore {
    path: PathBuf,
    records: Mutex<BTreeMap<String, MachineDecommissionRecord>>,
    drivers: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    watchers: Mutex<HashSet<String>>,
}

impl DecommissionStore {
    fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(RECORDS_FILE);
        let mut records = BTreeMap::new();
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|v| v.get("records").cloned())
                .and_then(|v| serde_json::from_value::<Vec<MachineDecommissionRecord>>(v).ok())
            {
                Some(list) => {
                    for r in list {
                        records.insert(r.node_id.clone(), r);
                    }
                }
                None => {
                    // Never overwrite what cannot be read: move it aside and start empty.
                    let aside = path.with_extension(format!("corrupt-{}", now_ms()));
                    tracing::warn!(path = %path.display(), "unreadable decommission records moved aside");
                    let _ = std::fs::rename(&path, aside);
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!(%e, "could not read the decommission records"),
        }
        Self {
            path,
            records: Mutex::new(records),
            drivers: Mutex::new(HashMap::new()),
            watchers: Mutex::new(HashSet::new()),
        }
    }

    fn persist(&self, map: &BTreeMap<String, MachineDecommissionRecord>) -> Result<(), String> {
        let list: Vec<_> = map.values().collect();
        let text =
            serde_json::to_vec_pretty(&json!({"records": list})).map_err(|e| e.to_string())?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &self.path).map_err(|e| e.to_string())
    }

    /// The record of `node_id`.
    pub fn get(&self, node_id: &str) -> Option<MachineDecommissionRecord> {
        self.records
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(node_id)
            .cloned()
    }

    /// Every record, by device id.
    pub fn list(&self) -> Vec<MachineDecommissionRecord> {
        self.records
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// Changes one record under the lock and persists it; the change is dropped when it cannot be saved.
    fn update<T>(
        &self,
        node_id: &str,
        change: impl FnOnce(
            Option<&mut MachineDecommissionRecord>,
        ) -> Option<(MachineDecommissionRecord, T)>,
    ) -> Result<Option<T>, String> {
        let mut map = self.records.lock().unwrap_or_else(|p| p.into_inner());
        let mut current = map.get(node_id).cloned();
        let Some((next, out)) = change(current.as_mut()) else {
            return Ok(None);
        };
        let previous = map.insert(node_id.to_owned(), next);
        if let Err(e) = self.persist(&map) {
            match previous {
                Some(p) => map.insert(node_id.to_owned(), p),
                None => map.remove(node_id),
            };
            return Err(e);
        }
        Ok(Some(out))
    }

    fn driver(&self, node_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.drivers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(node_id.to_owned())
            .or_default()
            .clone()
    }
}

static STORES: OnceLock<Mutex<HashMap<PathBuf, Arc<DecommissionStore>>>> = OnceLock::new();

/// This hub's decommission records. The first call for a data folder also picks up every decommission a restart
/// interrupted (running or waiting) and carries it on.
pub fn store_for_host(host: &Host) -> Arc<DecommissionStore> {
    let mut map = STORES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if let Some(store) = map.get(&host.inner.opts.data_dir) {
        return store.clone();
    }
    let store = Arc::new(DecommissionStore::load(&host.inner.opts.data_dir));
    map.insert(host.inner.opts.data_dir.clone(), store.clone());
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

// ---- the call --------------------------------------------------------------------------------------------

/// One `machine.decommission` call.
#[derive(Debug, Clone)]
pub struct DecommissionRequest {
    pub node_id: String,
    pub options: MachineDecommissionOptions,
    pub dry_run: bool,
    /// The machine's device id or name, typed by the person: required for a real run.
    pub confirm: Option<String>,
    pub abort: bool,
}

fn record_value(r: &MachineDecommissionRecord) -> Value {
    serde_json::to_value(r).unwrap_or(Value::Null)
}

/// A short, stable description of the options (the person approves exactly this).
#[must_use]
pub fn options_summary(o: &MachineDecommissionOptions) -> String {
    let mut wipe = Vec::new();
    if o.wipe.goat_data {
        wipe.push("goatData");
    }
    if o.wipe.worktrees {
        wipe.push("worktrees");
    }
    if o.wipe.provider_auth {
        wipe.push("providerAuth");
    }
    if o.wipe.caches {
        wipe.push("caches");
    }
    format!(
        "mode={};wait={}s;uninstall={};wipe={};leaveMesh={};forgetAcrossFleet={};powerOff={}",
        match o.mode {
            MachineDecommissionMode::WaitForActiveRuns => "wait_for_active_runs",
            MachineDecommissionMode::FailIfBusy => "fail_if_busy",
            MachineDecommissionMode::InterruptAndStop => "interrupt_and_stop",
        },
        o.wait_timeout_secs,
        o.uninstall,
        if wipe.is_empty() {
            "none".to_owned()
        } else {
            wipe.join(",")
        },
        o.leave_mesh,
        o.forget_across_fleet,
        match o.power_off {
            MachineDecommissionPowerOff::None => "none",
            MachineDecommissionPowerOff::ProviderHook => "provider_hook",
        }
    )
}

fn bound_member(host: &Host, node_id: &str) -> Option<(String, String)> {
    let links = host
        .inner
        .pen_links
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()?;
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
            host,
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
            host,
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
    rec.state = State::Planned;
    rec
}

fn other_hubs(host: &Host, node_id: &str) -> Vec<String> {
    let links = host
        .inner
        .pen_links
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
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

fn target_request(
    o: &MachineDecommissionOptions,
    operation: u64,
) -> MachineDecommissionTargetRequest {
    MachineDecommissionTargetRequest {
        uninstall: o.uninstall,
        wipe: o.wipe,
        leave_mesh: o.leave_mesh,
        interrupt_runs: o.mode == MachineDecommissionMode::InterruptAndStop,
        operation,
    }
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
        let running = store.update(node_id, |r| {
            let r = r?;
            if r.state == State::Aborted {
                return None;
            }
            let mut next = r.clone();
            if next
                .stage(stage)
                .is_some_and(|s| s.status != Status::Waiting)
            {
                plan::set_stage(
                    &mut next,
                    stage,
                    Status::Running,
                    StageUpdate::default(),
                    now,
                );
            }
            Some((next, ()))
        });
        match running {
            Ok(Some(())) => {}
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(node = %node_id, %e, "decommission record could not be saved; stopping");
                return;
            }
        }
        let outcome = run_stage(host, &store.get(node_id).unwrap_or(rec), stage).await;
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
        .get(&host.inner.opts.data_dir)
        .cloned()
}

struct Outcome {
    status: Status,
    update: StageUpdate,
    active_runs: Option<u32>,
    wait_deadline_ms: Option<u64>,
}

impl Outcome {
    fn done(update: StageUpdate) -> Self {
        Self {
            status: Status::Done,
            update,
            active_runs: None,
            wait_deadline_ms: None,
        }
    }

    fn failed(reason: &str, message: impl Into<String>) -> Self {
        Self {
            status: Status::Failed,
            update: StageUpdate::detail(clamp(&message.into())).with_reason(reason),
            active_runs: None,
            wait_deadline_ms: None,
        }
    }
}

#[allow(clippy::result_large_err)] // reason: a stage outcome is built once per stage, as SurfaceResult in machine::resolve_drain_node
fn answer_failure(answer: MachineDrainAnswer) -> Result<Value, Outcome> {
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

async fn machine_call(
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

async fn run_stage(host: &Host, rec: &MachineDecommissionRecord, stage: Stage) -> Outcome {
    match stage {
        Stage::Drain => stage_drain(host, rec).await,
        Stage::WaitRuns => stage_wait_runs(host, rec).await,
        Stage::UninstallWipe => {
            stage_finalize(host, rec, target_request(&rec.options, rec.created_at_ms)).await
        }
        Stage::PenLeave => stage_pen_leave(host, rec).await,
        Stage::FleetForget => stage_fleet_forget(host, rec).await,
        Stage::PoweroffHook => stage_poweroff(host, rec).await,
    }
}

async fn stage_drain(host: &Host, rec: &MachineDecommissionRecord) -> Outcome {
    match super::machine::set_machine_drain(host, &rec.node_id, MachineDrainAction::Drain).await {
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

async fn stage_wait_runs(host: &Host, rec: &MachineDecommissionRecord) -> Outcome {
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

async fn stage_finalize(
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

/// The machine's hand-off receipt: what it removed itself (confirmed) and what its detached finalizer does after it
/// left the mesh (stop and uninstall the host, the data folder), whose receipt stays on the machine.
fn handed_off(request: MachineDecommissionTargetRequest, mut receipt: Value) -> Outcome {
    let wiped = receipt
        .get("wiped")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let not_removed = wiped
        .iter()
        .filter(|w| {
            !matches!(
                w.get("outcome").and_then(Value::as_str),
                Some("removed" | "absent" | "link_removed")
            )
        })
        .count();
    if not_removed > 0 {
        let mut o = Outcome::failed(
            "wipe_incomplete",
            format!("The machine could not remove {not_removed} path(s)."),
        );
        o.update.data = Some(receipt);
        return o;
    }
    let finalizer = request.uninstall || request.wipe.goat_data;
    let mut detail = format!("The machine removed {} path(s) itself", wiped.len());
    if finalizer {
        // After it left the mesh nothing reaches this hub from it: what the finalizer does is handed off, not seen.
        let mut unverified = Vec::new();
        if request.uninstall {
            unverified.push("uninstall");
        }
        if request.wipe.goat_data {
            unverified.push("goatData");
        }
        receipt["unverified"] = json!(unverified);
        detail.push_str("; its finalizer then stops and uninstalls its host and removes its data folder once it left the mesh. This hub cannot see that part finish (its receipt stays on the machine)");
    }
    detail.push('.');
    let mut update = StageUpdate::detail(detail).with_data(receipt);
    if finalizer {
        update = update.with_reason("handed_off");
    }
    Outcome::done(update)
}

async fn stage_pen_leave(host: &Host, rec: &MachineDecommissionRecord) -> Outcome {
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

async fn stage_fleet_forget(host: &Host, rec: &MachineDecommissionRecord) -> Outcome {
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
    let data = json!({"hubs": hubs, "local": local});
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
    Outcome::done(StageUpdate::detail("Every hub of the fleet forgot the machine.").with_data(data))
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

async fn peer_forget(host: &Host, hub: &str, device_id: &str) -> MachineDrainAnswer {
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

/// Forgets `device_id` on this host: its binding (and hidden flag) and this host's own drain entry for it.
fn forget_locally(host: &Host, device_id: &str) -> bool {
    let links = host
        .inner
        .pen_links
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let forgotten = links.is_some_and(|l| l.forget(device_id));
    let registry = super::machine::drain_registry_for_host(host);
    if registry.state(device_id) != DrainState::Active
        && let Err(e) = registry.uncordon(device_id)
    {
        tracing::warn!(node = %device_id, %e, "could not drop a forgotten machine's drain entry");
    }
    host.inner.sched.touch();
    forgotten
}

/// The configured power-off hook for `node_id` and its resolved argv, checked on disk.
fn poweroff_command(
    host: &Host,
    node_id: &str,
    name: Option<&str>,
    pen_node_id: Option<&str>,
) -> Result<(plan::PowerOffHook, Vec<String>), (&'static str, String)> {
    let path = host.inner.opts.data_dir.join(plan::HOOKS_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err((
                "poweroff_hook_missing",
                format!(
                    "No power-off hook is configured: add one for this machine to {} on this hub ({{\"machines\": {{\"{node_id}\": {{\"provider\": \"aws\", \"argv\": [\"/abs/path/stop-vm\", \"{{name}}\"]}}}}}}).",
                    plan::HOOKS_FILE
                ),
            ));
        }
        Err(e) => {
            return Err((
                "poweroff_hook_unreadable",
                format!("{}: {e}", plan::HOOKS_FILE),
            ));
        }
    };
    let hook = plan::hook_for_machine(&text, node_id)
        .map_err(|r| (r.reason, r.message))?
        .ok_or_else(|| {
            (
                "poweroff_hook_missing",
                format!(
                    "{} has no hook for {node_id} and no default.",
                    plan::HOOKS_FILE
                ),
            )
        })?;
    let argv = plan::resolve_hook_argv(
        &hook,
        &plan::HookVars {
            node_id,
            name,
            pen_node_id,
        },
    )
    .map_err(|r| (r.reason, r.message))?;
    check_program(Path::new(&argv[0]))?;
    Ok((hook, argv))
}

fn check_program(program: &Path) -> Result<(), (&'static str, String)> {
    let meta = std::fs::metadata(program).map_err(|e| {
        (
            "invalid_poweroff_hook",
            format!("The hook program {} cannot be used: {e}", program.display()),
        )
    })?;
    if !meta.is_file() {
        return Err((
            "invalid_poweroff_hook",
            format!("The hook program {} is not a file.", program.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        if mode & 0o111 == 0 {
            return Err((
                "invalid_poweroff_hook",
                format!("The hook program {} is not executable.", program.display()),
            ));
        }
        if mode & 0o002 != 0 {
            return Err((
                "invalid_poweroff_hook",
                format!(
                    "The hook program {} is writable by anyone; refusing to run it.",
                    program.display()
                ),
            ));
        }
    }
    Ok(())
}

fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let chars: Vec<char> = text.chars().collect();
    let start = chars.len().saturating_sub(800);
    chars[start..].iter().collect::<String>().trim().to_owned()
}

async fn stage_poweroff(host: &Host, rec: &MachineDecommissionRecord) -> Outcome {
    let (hook, argv) = match poweroff_command(
        host,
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
    let mut std_cmd = std::process::Command::new(&argv[0]);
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

// ---- the machine's side ----------------------------------------------------------------------------------

fn wipe_roots(host: &Host) -> Option<WipeRoots> {
    let home = goat2_host_service::config::home_dir()?;
    let data_dir = std::path::absolute(&host.inner.opts.data_dir).ok()?;
    Some(WipeRoots { home, data_dir })
}

/// The machine answers the hub that decommissions it (`PeerRpcBody::MachineDecommission`, #4437).
pub async fn handle_peer_decommission(
    host: &Host,
    step: MachineDecommissionStep,
    confirm_device_id: &str,
    request: MachineDecommissionTargetRequest,
) -> SurfaceResult {
    let Some(me) = WsHost::this_machine(host) else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "machine_identity_unknown",
            "This machine does not know its own device id yet; try again in a moment.",
            true,
        );
    };
    if confirm_device_id != me.node_id {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "confirm_mismatch",
            "The decommission names another machine; nothing was changed.",
            false,
        );
    }
    let Some(roots) = wipe_roots(host) else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "home_unknown",
            "This machine cannot tell its home folder, so it plans no wipe.",
            false,
        );
    };
    let targets = match plan::plan_wipe(&request.wipe, &roots) {
        Ok(t) => t,
        Err(r) => return SurfaceResult::err(ErrorCode::InvalidRequest, r.reason, r.message, false),
    };
    let wipe_json: Vec<Value> = targets
        .iter()
        .map(|t| json!({"category": t.category.as_str(), "path": t.path, "exists": std::fs::symlink_metadata(&t.path).is_ok()}))
        .collect();
    let active_runs = super::machine::active_runs_for_machine(host, &me.node_id).unwrap_or(0);
    let drain = super::machine::machine_drain_state(host, &me.node_id);
    let marker = host.inner.opts.data_dir.join(FINALIZE_MARKER);
    let earlier = std::fs::read(&marker)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    if step == MachineDecommissionStep::Plan {
        // Reading a hand-off receipt is the hub's acknowledgement: from then on the machine may leave the mesh.
        let mut finalize = earlier.clone();
        if let Some(m) = finalize.as_mut()
            && m.get("phase").and_then(Value::as_str) == Some("handed_off")
            && m.get("acknowledged") != Some(&json!(true))
        {
            m["acknowledged"] = json!(true);
            if let Err(e) = write_marker(&marker, m) {
                tracing::warn!(%e, "decommission: could not record the hub's acknowledgement");
            }
        }
        return SurfaceResult::ok(json!({
            "nodeId": me.node_id,
            "drainState": drain.as_str(),
            "acceptingPlacements": drain.is_accepting_placements(),
            "activeRuns": active_runs,
            "wipe": wipe_json,
            "finalizing": earlier.is_some(),
            "finalize": finalize,
        }));
    }
    // A teardown already under way (or handed off) answers its receipt; a failed one, or one a restart cut short
    // before its hand-off, starts again.
    let in_flight = TEARDOWNS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(&marker);
    let request_value = serde_json::to_value(request).unwrap_or(Value::Null);
    if let Some(mut earlier) = earlier {
        let phase = earlier.get("phase").and_then(Value::as_str).unwrap_or("");
        if phase == "handed_off" || (phase == "wiping" && in_flight) {
            // Only the same operation with the same request gets this receipt; another one never passes for it.
            if earlier.get("request") != Some(&request_value) {
                return SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "teardown_mismatch",
                    "This machine already runs a different teardown; nothing was changed.",
                    false,
                );
            }
            earlier["alreadyFinalizing"] = json!(true);
            return SurfaceResult::ok(earlier);
        }
    }
    if drain.is_accepting_placements() {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "not_drained",
            format!(
                "This machine is {} and still takes new work; drain it first.",
                drain.as_str()
            ),
            false,
        );
    }
    if active_runs > 0 && !request.interrupt_runs {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "active_runs_remaining",
            format!("This machine still has {active_runs} active run(s); nothing was changed."),
            true,
        );
    }
    if request.wipe.goat_data && !(request.uninstall && request.leave_mesh) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_options",
            "Wiping the GOAT 2 data folder needs uninstall and leaveMesh.",
            false,
        );
    }
    let interrupted = if request.interrupt_runs {
        interrupt_local_runs(host).await
    } else {
        0
    };
    let mut receipt = json!({
        "accepted": true,
        "nodeId": me.node_id,
        "acceptedAtMs": now_ms(),
        "uninstall": request.uninstall,
        "leaveMesh": request.leave_mesh,
        "interruptedRuns": interrupted,
        "wipe": wipe_json,
        "phase": "wiping",
        "acknowledged": false,
        "request": request_value,
    });
    if let Err(e) = write_marker(&marker, &receipt) {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "persist_failed",
            format!("Could not record the accepted teardown: {e}"),
            true,
        );
    }
    TEARDOWNS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(marker.clone());
    let answer = receipt.clone();
    let hooks = hooks_for(host);
    let host = host.clone();
    let device_id = me.node_id.clone();
    tokio::spawn(async move {
        run_teardown(
            &host,
            hooks,
            &marker,
            &mut receipt,
            request,
            targets,
            roots,
            &device_id,
        )
        .await;
        TEARDOWNS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&marker);
    });
    SurfaceResult::ok(answer)
}

/// The machine's teardowns under way in this process, by marker path.
static TEARDOWNS: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn write_marker(path: &Path, value: &Value) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// The machine's own teardown after it answered `finalize`: remove the non-data targets itself (receipts), start
/// the detached finalizer for the rest (uninstall, data folder), record the hand-off, wait for the hub to read it,
/// leave the mesh, then let the finalizer go. A finalizer that cannot start fails the teardown before the machine
/// leaves, so the hub sees it and can retry.
#[allow(clippy::too_many_arguments)] // reason: one teardown task owns the parts the finalize handler checked; a struct would only rename them
async fn run_teardown(
    host: &Host,
    hooks: Arc<dyn DecommissionHooks>,
    marker: &Path,
    receipt: &mut Value,
    request: MachineDecommissionTargetRequest,
    targets: Vec<plan::WipeTarget>,
    roots: WipeRoots,
    device_id: &str,
) {
    tokio::time::sleep(hooks.finalize_delay()).await;
    let (data, own): (Vec<_>, Vec<_>) = targets
        .into_iter()
        .partition(|t| t.category == plan::WipeCategory::GoatData);
    let own_roots = roots.clone();
    let wiped = tokio::task::spawn_blocking(move || plan::execute_wipe(&own, &own_roots))
        .await
        .unwrap_or_default();
    receipt["wiped"] = Value::Array(
        wiped
            .iter()
            .map(|(t, o)| {
                let message = match o {
                    plan::WipeOutcome::Refused(m) | plan::WipeOutcome::Failed(m) => Some(m.clone()),
                    _ => None,
                };
                json!({"category": t.category.as_str(), "path": t.path, "outcome": o.as_str(), "message": message})
            })
            .collect(),
    );
    let not_removed = wiped
        .iter()
        .filter(|(_, o)| {
            !matches!(
                o,
                plan::WipeOutcome::Removed
                    | plan::WipeOutcome::Absent
                    | plan::WipeOutcome::LinkRemoved
            )
        })
        .count();
    if not_removed > 0 {
        // Nothing more is stopped or removed and the machine stays in the mesh: the hub sees the failure and a retry
        // starts over.
        receipt["phase"] = json!("failed");
        receipt["reason"] = json!("wipe_incomplete");
        receipt["message"] = json!(format!(
            "The machine could not remove {not_removed} path(s) (see wiped); it stopped its teardown and stays in the mesh."
        ));
        if let Err(e) = write_marker(marker, receipt) {
            tracing::warn!(%e, "decommission: could not record the failed wipe");
        }
        return;
    }
    let mut go_file = None;
    if request.uninstall || !data.is_empty() {
        let receipt_path = goat2_host_service::decommission::receipt_path(device_id);
        let go = receipt_path.with_extension("go");
        let now = now_ms();
        let deadline = now
            .saturating_add(u64::try_from(hooks.ack_wait().as_millis()).unwrap_or(u64::MAX))
            .saturating_add(120_000);
        let fin = FinalizePlan {
            device_id: device_id.to_owned(),
            data_dir: roots.data_dir.clone(),
            home: roots.home.clone(),
            uninstall: request.uninstall,
            wipe: data
                .iter()
                .map(|t| FinalizeWipeItem {
                    category: t.category.as_str().to_owned(),
                    path: t.path.clone(),
                })
                .collect(),
            not_before_ms: now,
            go_file: Some(go.clone()),
            go_deadline_ms: deadline,
            receipt_path,
        };
        match hooks.start_finalizer(&fin) {
            Ok(started) => {
                receipt["finalizer"] = started;
                go_file = Some(go);
            }
            Err(e) => {
                receipt["phase"] = json!("failed");
                receipt["reason"] = json!("finalizer_failed");
                receipt["message"] = json!(clamp(&format!(
                    "The machine could not start its finalizer ({e}); it stays in the mesh and nothing else was stopped."
                )));
                if let Err(e) = write_marker(marker, receipt) {
                    tracing::warn!(%e, "decommission: could not record the failed teardown");
                }
                return;
            }
        }
    }
    receipt["phase"] = json!("handed_off");
    if let Err(e) = write_marker(marker, receipt) {
        tracing::warn!(%e, "decommission: could not record the hand-off");
    }
    if request.leave_mesh {
        let until = tokio::time::Instant::now() + hooks.ack_wait();
        while tokio::time::Instant::now() < until {
            let acked = std::fs::read(marker)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .is_some_and(|m| m.get("acknowledged") == Some(&json!(true)));
            if acked {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        if let Err(e) = hooks.pen_leave(host).await {
            tracing::warn!(%e, "decommission: leaving the Pen 2 mesh failed; the hub revokes this machine");
        }
    }
    if let Some(go) = go_file
        && let Err(e) = std::fs::write(&go, b"go")
    {
        tracing::warn!(%e, "decommission: could not let the finalizer go; it goes on at its deadline");
    }
}

/// Interrupts every active run on this machine (`interrupt_and_stop`); answers how many were asked to stop.
async fn interrupt_local_runs(host: &Host) -> u32 {
    let mut n = 0;
    for card in host.inner.store.cards() {
        if card.archived_at.is_some() || card.active_run_id.is_none() {
            continue;
        }
        let args = crate::api::InterruptArgs {
            thread_id: card.id.clone(),
            run_id: card.active_run_id.clone(),
            reason: Some("This machine is being decommissioned.".to_owned()),
            stopped_by: None,
            stop_cascade: false,
            client_request_id: None,
        };
        if host.interrupt_thread(args, false).await.is_ok() {
            n += 1;
        }
    }
    n
}

/// A hub that decommissioned `device_id` asks this machine to forget it too (`PeerRpcBody::MachineForget`).
pub fn handle_peer_forget(host: &Host, device_id: &str) -> SurfaceResult {
    if !super::machine::validate_device_id(device_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            "invalid deviceId",
            false,
        );
    }
    if WsHost::this_machine(host).is_some_and(|m| m.node_id == device_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "cannot_forget_self",
            "A machine does not forget itself.",
            false,
        );
    }
    let forgotten = forget_locally(host, device_id);
    SurfaceResult::ok(json!({"deviceId": device_id, "forgotten": forgotten}))
}

// ---- MCP -------------------------------------------------------------------------------------------------

/// `machine.decommission`: a dry run needs no approval; abort needs settings.write; a real run needs a person's
/// approval of this exact machine and plan (control gate), plus `confirm`.
pub(crate) async fn mcp_decommission(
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
            format!("{node_id}|{}", options_summary(&options))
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
pub(crate) fn mcp_decommission_status(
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
