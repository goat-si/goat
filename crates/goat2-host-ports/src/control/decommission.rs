//! The host-free parts of the staged machine decommission (goat2-host-core control/decommission.rs,
//! #4437): the hub's persisted records, the stage outcome and the machine's hand-off receipt, the
//! options summary a person approves, and the power-off hook checks. Moved here in host-core
//! extraction Wave F; the stages, the peer calls and the machine's teardown stay in goat2-host-core.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    MachineDecommissionMode, MachineDecommissionOptions, MachineDecommissionPowerOff,
    MachineDecommissionRecord, MachineDecommissionStageStatus as Status,
};
use goat2_fleet::decommission::{self as plan, StageUpdate};
use goat2_host_peer::rpc::MachineDecommissionTargetRequest;
use serde_json::{Value, json};

/// The hub's decommission records, next to its other machine state.
pub const RECORDS_FILE: &str = "machine-decommissions.json";
/// The machine's own marker of an accepted finalize (it answers a repeated finalize from it).
pub const FINALIZE_MARKER: &str = "decommission-finalize.json";

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

pub fn clamp(message: &str) -> String {
    message
        .chars()
        .filter(|c| !c.is_control())
        .take(400)
        .collect()
}

/// The member of a Pen `ls` answer with this node id.
pub fn pen_member<'a>(ls: &'a Value, pen_node_id: &str) -> Option<&'a Value> {
    ls.get("members")?
        .as_array()?
        .iter()
        .find(|m| m.get("nodeId").and_then(Value::as_str) == Some(pen_node_id))
}

// ---- the hub's records -------------------------------------------------------------------------------------

/// The hub's decommission records, persisted on every change.
pub struct DecommissionStore {
    pub path: PathBuf,
    pub records: Mutex<BTreeMap<String, MachineDecommissionRecord>>,
    pub drivers: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    pub watchers: Mutex<HashSet<String>>,
}

impl DecommissionStore {
    pub fn load(data_dir: &Path) -> Self {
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

    pub fn persist(&self, map: &BTreeMap<String, MachineDecommissionRecord>) -> Result<(), String> {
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
    pub fn update<T>(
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

    pub fn driver(&self, node_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.drivers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(node_id.to_owned())
            .or_default()
            .clone()
    }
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

pub fn record_value(r: &MachineDecommissionRecord) -> Value {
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

pub struct Outcome {
    pub status: Status,
    pub update: StageUpdate,
    pub active_runs: Option<u32>,
    pub wait_deadline_ms: Option<u64>,
}

impl Outcome {
    pub fn done(update: StageUpdate) -> Self {
        Self {
            status: Status::Done,
            update,
            active_runs: None,
            wait_deadline_ms: None,
        }
    }

    pub fn failed(reason: &str, message: impl Into<String>) -> Self {
        Self {
            status: Status::Failed,
            update: StageUpdate::detail(clamp(&message.into())).with_reason(reason),
            active_runs: None,
            wait_deadline_ms: None,
        }
    }
}

/// The machine's hand-off receipt: what it removed itself (confirmed) and what its detached finalizer does after it
/// left the mesh (stop and uninstall the host, the data folder), whose receipt stays on the machine.
pub fn handed_off(request: MachineDecommissionTargetRequest, mut receipt: Value) -> Outcome {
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

/// The configured power-off hook for `node_id` and its resolved argv, checked on disk.
pub fn poweroff_command(
    data_dir: &Path,
    node_id: &str,
    name: Option<&str>,
    pen_node_id: Option<&str>,
) -> Result<(plan::PowerOffHook, Vec<String>), (&'static str, String)> {
    let path = data_dir.join(plan::HOOKS_FILE);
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

pub fn check_program(program: &Path) -> Result<(), (&'static str, String)> {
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

pub fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let chars: Vec<char> = text.chars().collect();
    let start = chars.len().saturating_sub(800);
    chars[start..].iter().collect::<String>().trim().to_owned()
}

pub fn write_marker(path: &Path, value: &Value) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// The machine's side of a decommission request: what it removes itself and whether it interrupts its runs.
pub fn target_request(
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
