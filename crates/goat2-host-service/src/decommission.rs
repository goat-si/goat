//! The decommission finalizer (#4437): the last thing a retired machine runs for itself. The host starts it
//! detached ([crate::service::auto_update::start_detached_command]) once it has left the Pen 2 mesh; it stops and
//! uninstalls this machine's GOAT 2 host (or stops a host no service manager runs), removes the wipe targets the
//! host planned (each checked again, see [goat2_fleet::decommission::check_wipe_path]) and writes a receipt next to
//! its plan file in the temp folder. Agents of this machine can change files there, so the finalizer gets the plan's digest
//! as an argument and does nothing with another plan.

use std::path::{Path, PathBuf};

use goat2_fleet::decommission::{WipeCategory, WipeRoots, WipeTarget, execute_wipe};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// `goat2-host decommission-finalize --plan <file> --sha256 <digest of the file>`.
pub const FINALIZE_SUBCOMMAND: &str = "decommission-finalize";

/// One path the finalizer removes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinalizeWipeItem {
    pub category: String,
    pub path: PathBuf,
}

/// What the finalizer does, written by the host before it starts it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FinalizePlan {
    pub device_id: String,
    pub data_dir: PathBuf,
    pub home: PathBuf,
    pub uninstall: bool,
    pub wipe: Vec<FinalizeWipeItem>,
    /// Nothing happens before this (the host's answer to the hub leaves first).
    pub not_before_ms: u64,
    /// The host writes this file once it has left the Pen 2 mesh (its Pen node files live in the data folder, so
    /// nothing is stopped or removed before). Past `go_deadline_ms` the finalizer goes on without it.
    #[serde(default)]
    pub go_file: Option<PathBuf>,
    #[serde(default)]
    pub go_deadline_ms: u64,
    pub receipt_path: PathBuf,
}

/// The finalizer's side effects outside the wipe (the tests stand in for them).
pub trait FinalizeEffects {
    /// Stop and uninstall this machine's GOAT 2 host.
    fn uninstall_host(&self, data_dir: &Path) -> Result<Value, String>;
    fn wait_until(&self, unix_ms: u64);
    /// Waits until `go_file` exists or `deadline_ms` passed; true when it exists.
    fn wait_for_go(&self, go_file: &Path, deadline_ms: u64) -> bool;
    /// Takes the data folder's store lock (a host holds it while it runs) and keeps it while the guard lives, so no
    /// host starts on the data folder while it is removed.
    fn lock_store(&self, data_dir: &Path) -> Result<Box<dyn std::any::Any>, String>;
}

/// The store lock file a host holds on its data folder.
pub const STORE_LOCK: &str = "store.lock";

/// How long the finalizer waits for an update that is running: it stops the host and starts one itself.
const UPDATE_WAIT: std::time::Duration = std::time::Duration::from_secs(300);

/// The real effects: the service manager's uninstall, or a plain stop when no service runs the host.
#[derive(Default)]
pub struct SystemEffects {
    /// Taken before the host is stopped and held until the data folder is dealt with, so no update starts a host.
    update_lock: std::cell::RefCell<Option<crate::update::activation::UpdateLock>>,
}

impl FinalizeEffects for SystemEffects {
    fn uninstall_host(&self, data_dir: &Path) -> Result<Value, String> {
        let home = crate::config::home_dir().ok_or("no HOME, so the service cannot be found")?;
        let prefixes = crate::keepalive::candidate_prefixes();
        // The lock covers the launchers too, so one install's lock is enough.
        if let Some(prefix) = prefixes.iter().find(|p| p.is_dir()) {
            *self.update_lock.borrow_mut() = Some(
                crate::update::activation::lock_update_within(prefix, UPDATE_WAIT)
                    .map_err(|e| format!("nothing was stopped: {e}"))?,
            );
        }
        retire_host(data_dir, &home, &prefixes)
    }

    fn lock_store(&self, data_dir: &Path) -> Result<Box<dyn std::any::Any>, String> {
        let path = data_dir.join(STORE_LOCK);
        if std::fs::symlink_metadata(&path)
            .is_ok_and(|m| !m.is_file() || m.file_type().is_symlink())
        {
            return Err("the store lock is not a regular file".into());
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| format!("cannot open the store lock: {e}"))?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match file.try_lock() {
                Ok(()) => {
                    // Windows cannot delete the update lock (~/.goat2/update-locks) while it is open; from here on
                    // the store lock keeps a host out.
                    if cfg!(windows) {
                        self.update_lock.borrow_mut().take();
                    }
                    return Ok(Box::new(file));
                }
                Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Err(_) => return Err("a host holds the data folder's store lock".into()),
            }
        }
    }

    fn wait_for_go(&self, go_file: &Path, deadline_ms: u64) -> bool {
        loop {
            if go_file.exists() {
                let _ = std::fs::remove_file(go_file);
                return true;
            }
            if now_ms() >= deadline_ms {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }

    fn wait_until(&self, unix_ms: u64) {
        loop {
            let now = now_ms();
            if now >= unix_ms {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis((unix_ms - now).min(1000)));
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// How long a host the keepalive had just started may take to come up and stop again.
const STARTED_HOST_WAIT: std::time::Duration = std::time::Duration::from_secs(90);

/// Ends everything that runs or restarts `data_dir`'s host, in the order that keeps it from coming back: first the
/// keepalive loop of every prefix in `prefixes` that keeps this data folder ([crate::keepalive::stop]; it starts a
/// missing host again within 30 s), then the managed service (which stops the host), or the host itself when no service
/// manager runs it. Succeeds only once no start of a host on this data folder is left and its store lock is free, which
/// proves no host still runs on it; any failure keeps its reason. A keepalive that cannot be proven to be this data
/// folder's, or a service that stays registered, is a failure: either would start the host again.
///
/// The caller holds the update lock ([crate::update::activation::lock_update]): an update in progress stops the host
/// and starts one itself.
pub fn retire_host(data_dir: &Path, home: &Path, prefixes: &[PathBuf]) -> Result<Value, String> {
    use crate::keepalive::{self, StopOutcome};
    let mut loops = Vec::new();
    let mut keepalives = Vec::new();
    for prefix in prefixes {
        match keepalive::stop(prefix, data_dir)
            .map_err(|e| format!("the keepalive was not stopped, so nothing else was: {e}"))?
        {
            StopOutcome::None => {}
            StopOutcome::Other(other) => {
                keepalives.push(json!({"prefix": prefix, "outcome": "kept", "dataDir": other}));
            }
            StopOutcome::Stopped(stopped) => {
                keepalives.push(
                    json!({"prefix": stopped.prefix, "outcome": "stopped", "pid": stopped.pid}),
                );
                loops.push(stopped);
            }
        }
    }
    let service = uninstall_service(data_dir, home)?;
    let host_json = data_dir.join("host.json");
    if let Some(unit) = crate::host_process::read_host_json(&host_json)
        .filter(|record| !crate::host_process::record_gone(record))
        .and_then(|record| systemd_unit_of(record.pid))
    {
        return Err(format!(
            "the host still runs in the systemd unit {unit}, which would start it again; remove that unit first"
        ));
    }
    let mut stopped = host_json
        .exists()
        .then(|| crate::host_process::request_stop(data_dir));
    // A host that is coming up has no host.json and no store lock at first: only its command line shows it.
    let deadline = std::time::Instant::now() + STARTED_HOST_WAIT;
    loop {
        // In this order: a start the loop had forked turns into a host between the two looks, never the other way.
        let mut starting: Vec<u32> = loops.iter().flat_map(|l| l.pending_starts()).collect();
        starting.extend(keepalive::starting_hosts(data_dir));
        if starting.is_empty() {
            break;
        }
        if host_json.exists() {
            stopped = Some(crate::host_process::request_stop(data_dir));
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "a host for this data folder still runs or starts (pid {starting:?}); stop: {}",
                match &stopped {
                    Some(Err(e)) => e.as_str(),
                    _ => "it never answered",
                }
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let mut out = json!({"service": service});
    if !keepalives.is_empty() {
        out["keepalive"] = Value::Array(keepalives);
    }
    match &stopped {
        Some(Ok(s)) => out["stopped"] = s.clone(),
        Some(Err(e)) => out["stopError"] = json!(e),
        None => {}
    }
    if !data_dir.is_dir() {
        return Ok(out);
    }
    match crate::host_process::ensure_host_absent(data_dir) {
        Ok(()) => Ok(out),
        Err(e) => Err(format!(
            "the host on this data folder may still run ({e}); stop: {}",
            match &stopped {
                None => "not tried",
                Some(Ok(_)) => "ok",
                Some(Err(e)) => e.as_str(),
            }
        )),
    }
}

/// Removes every service registered for this data folder, each with the spelling of the folder it was registered with.
/// An error the service manager gave counts only while such a service is registered; without one there is nothing that
/// would start the host again.
fn uninstall_service(data_dir: &Path, home: &Path) -> Result<Value, String> {
    use crate::service::{definitions, dispatch, systemd};
    let uninstall =
        |dir: &Path| dispatch(systemd::ServiceCommand::Uninstall, dir).map_err(|(_, e)| e);
    let services = match definitions::own(data_dir, home) {
        definitions::Own::Ours(services) => services,
        // Nothing on disk: the service manager may still hold a job of this name.
        definitions::Own::None => {
            return Ok(
                uninstall(data_dir).unwrap_or_else(|e| json!({"installed": false, "note": e}))
            );
        }
        definitions::Own::Foreign(path) => {
            return Ok(json!({"installed": false, "foreign": path}));
        }
        definitions::Own::Unknown(why) => {
            return Err(format!("the service was not uninstalled: {why}"));
        }
    };
    let mut removed = Vec::new();
    for service in services {
        let no_manager =
            || cfg!(target_os = "linux") && matches!(systemd::manager_unit_dirs(), Ok(None));
        match (uninstall(&service.data_dir), &service.path) {
            (Ok(_), _) => {}
            (Err(_), Some(path)) if no_manager() => {
                systemd::remove_unloaded(path, &service.data_dir)
                    .map_err(|e| format!("the service was not uninstalled: {e}"))?;
            }
            (Err(e), _) => return Err(format!("the service was not uninstalled: {e}")),
        }
        removed.push(json!({"path": service.path, "dataDir": service.data_dir}));
    }
    // Asked again: a manager's "done" for a unit in one folder says nothing about the same unit in another.
    match definitions::own(data_dir, home) {
        definitions::Own::Ours(_) => {
            Err("the service was not uninstalled: it is still registered".into())
        }
        definitions::Own::Unknown(why) => Err(format!("the service was not uninstalled: {why}")),
        _ => Ok(json!({"installed": false, "removed": removed})),
    }
}

/// The GOAT host unit whose main process is `pid`: systemd would start the host again a few seconds after a stop. Being in
/// the unit's group is not enough, a host started from a terminal of another GOAT host is in that host's group.
fn systemd_unit_of(pid: u32) -> Option<String> {
    use crate::service::systemd::{ManagerRunner, ProcessRunner};
    let groups = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let (group, unit) = groups
        .lines()
        .filter_map(|line| line.rsplit_once('/'))
        .find(|(_, unit)| unit.starts_with("goat2-host") && unit.ends_with(".service"))?;
    let mut args = vec!["show", "--property=MainPID", "--value", unit];
    if group.contains("/user@") {
        args.insert(0, "--user");
    }
    let shown = ProcessRunner
        .run("systemctl", &args, std::time::Duration::from_secs(10))
        .ok()?;
    (shown.stdout.trim() == pid.to_string()).then(|| unit.to_owned())
}

/// Runs `plan`: uninstall (when asked), then the wipe. Every step gets a receipt entry; a failed uninstall still
/// wipes only targets outside the data folder (the data folder of a host that may still run is kept).
pub fn run_finalizer(plan: &FinalizePlan, effects: &dyn FinalizeEffects) -> Value {
    effects.wait_until(plan.not_before_ms);
    let mut receipt = json!({"deviceId": plan.device_id, "startedAtMs": now_ms()});
    if let Some(go) = &plan.go_file {
        receipt["go"] = json!(effects.wait_for_go(go, plan.go_deadline_ms));
    }
    let mut host_stopped = !plan.uninstall;
    if plan.uninstall {
        match effects.uninstall_host(&plan.data_dir) {
            Ok(report) => {
                host_stopped = true;
                receipt["uninstall"] = json!({"status": "done", "report": report});
            }
            Err(e) => receipt["uninstall"] = json!({"status": "failed", "message": e}),
        }
    }
    let roots = WipeRoots {
        home: plan.home.clone(),
        data_dir: plan.data_dir.clone(),
    };
    let mut targets = Vec::new();
    let mut data_item = None;
    let mut wiped = Vec::new();
    for item in &plan.wipe {
        let Some(category) = WipeCategory::parse(&item.category) else {
            wiped.push(json!({"category": item.category, "path": item.path, "outcome": "refused", "message": "unknown category"}));
            continue;
        };
        if category == WipeCategory::GoatData && host_stopped {
            data_item = Some(item);
            continue;
        }
        if category == WipeCategory::GoatData && !host_stopped {
            wiped.push(json!({"category": item.category, "path": item.path, "outcome": "kept", "message": "the host was not stopped"}));
            continue;
        }
        targets.push(WipeTarget {
            category,
            path: item.path.clone(),
        });
    }
    for (t, outcome) in execute_wipe(&targets, &roots) {
        let message = match &outcome {
            goat2_fleet::decommission::WipeOutcome::Refused(m)
            | goat2_fleet::decommission::WipeOutcome::Failed(m) => Some(m.clone()),
            _ => None,
        };
        wiped.push(json!({"category": t.category.as_str(), "path": t.path, "outcome": outcome.as_str(), "message": message}));
    }
    // The data folder goes last, under its store lock.
    if let Some(item) = data_item {
        wiped.push(wipe_data_folder(&roots, item, effects, &[]));
    }
    receipt["wipe"] = Value::Array(wiped);
    receipt["finishedAtMs"] = json!(now_ms());
    receipt
}

/// Removes the data folder while holding its store lock (no host can start on it meanwhile), then the lock and the
/// folder itself. Names in `keep` stay, and so does the folder that holds them.
pub(crate) fn wipe_data_folder(
    roots: &WipeRoots,
    item: &FinalizeWipeItem,
    effects: &dyn FinalizeEffects,
    keep: &[&str],
) -> Value {
    let target = WipeTarget {
        category: WipeCategory::GoatData,
        path: item.path.clone(),
    };
    // A data folder that is itself a link: only the link goes (execute_wipe never follows it).
    if std::fs::symlink_metadata(&item.path).is_ok_and(|m| m.file_type().is_symlink()) {
        let (_, outcome) = execute_wipe(std::slice::from_ref(&target), roots)
            .pop()
            .unwrap_or((
                target,
                goat2_fleet::decommission::WipeOutcome::Failed("no outcome".into()),
            ));
        return json!({"category": item.category, "path": item.path, "outcome": outcome.as_str(), "message": "only the link was removed; the folder it leads to keeps its data"});
    }
    let held = match effects.lock_store(&roots.data_dir) {
        Ok(guard) => guard,
        Err(e) => {
            return json!({"category": item.category, "path": item.path, "outcome": "kept", "message": e});
        }
    };
    let spared: Vec<&str> = keep.iter().copied().chain([STORE_LOCK]).collect();
    let contents = goat2_fleet::decommission::execute_wipe_contents(&target, roots, &spared);
    if let Err(outcome) = contents {
        drop(held);
        let message = match &outcome {
            goat2_fleet::decommission::WipeOutcome::Refused(m)
            | goat2_fleet::decommission::WipeOutcome::Failed(m) => Some(m.clone()),
            _ => None,
        };
        return json!({"category": item.category, "path": item.path, "outcome": outcome.as_str(), "message": message});
    }
    // Unlink the lock file while still holding it (Unix allows it; Windows keeps it until the guard is dropped), then
    // remove the folder without recursion: a host a keepalive started in the gap has written into it, so the removal
    // fails and that new data is kept, never deleted.
    let lock_path = item.path.join(STORE_LOCK);
    let unlinked_held = std::fs::remove_file(&lock_path).is_ok();
    drop(held);
    if !unlinked_held {
        let _ = std::fs::remove_file(&lock_path);
    }
    if !keep.is_empty() {
        return json!({"category": item.category, "path": item.path, "outcome": "removed", "message": format!("{} stay: other GOAT data folders use them", keep.join(" and "))});
    }
    let (outcome, message) = match std::fs::remove_dir(&item.path) {
        Ok(()) => ("removed", None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ("absent", None),
        Err(e) => (
            "failed",
            Some(format!(
                "the folder was emptied, but something wrote into it after the lock was released ({e}); kept"
            )),
        ),
    };
    json!({"category": item.category, "path": item.path, "outcome": outcome, "message": message})
}

/// The finalizer's argv.
#[must_use]
pub fn finalize_argv(exe: &Path, plan_path: &Path, digest: &str) -> Vec<String> {
    vec![
        exe.to_string_lossy().into_owned(),
        FINALIZE_SUBCOMMAND.to_owned(),
        "--plan".to_owned(),
        plan_path.to_string_lossy().into_owned(),
        "--sha256".to_owned(),
        digest.to_owned(),
    ]
}

/// The digest of a plan file with this content.
#[must_use]
pub fn plan_digest(text: &[u8]) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(text);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Agents may have put a link at `path`, so a new file takes its place. Nothing is written through it.
fn write_receipt(path: &Path, text: &str) -> std::io::Result<()> {
    let new = path.with_extension(format!("{}.new", uuid::Uuid::new_v4().simple()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&new)?;
    std::io::Write::write_all(&mut file, text.as_bytes())?;
    drop(file);
    std::fs::rename(&new, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&new);
    })
}

/// Writes `plan` to the temp folder (outside every wipe target) and starts the finalizer detached.
pub fn start_finalizer(plan: &FinalizePlan) -> Result<Value, String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("cannot find this host's binary: {e}"))?;
    let plan_path = plan.receipt_path.with_extension("plan.json");
    let text = serde_json::to_vec_pretty(plan).map_err(|e| e.to_string())?;
    let digest = plan_digest(&text);
    let log = plan.receipt_path.with_extension("log");
    // Nobody knows the name yet, so nothing can stand in the way of the log.
    for (path, text) in [(&log, &[][..]), (&plan_path, &text)] {
        goat2_engine_api::private_fs::create_private_file(path)
            .and_then(|mut file| std::io::Write::write_all(&mut file, text))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    let placement = crate::service::auto_update::start_detached_command(
        &finalize_argv(&exe, &plan_path, &digest),
        &log,
        "goat2-decommission",
    )?;
    Ok(
        json!({"placement": placement, "planPath": plan_path, "receiptPath": plan.receipt_path, "logPath": log}),
    )
}

/// Where a decommission of `device_id` keeps its plan, receipt and log: the temp folder, never a wipe target.
#[must_use]
pub fn receipt_path(device_id: &str) -> PathBuf {
    let safe: String = device_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    // Nobody can know the name before the files are there.
    let tag = uuid::Uuid::new_v4().simple();
    std::env::temp_dir().join(format!("goat2-decommission-{safe}-{}-{tag}.json", now_ms()))
}

/// `goat2-host decommission-finalize --plan <file> --sha256 <digest>`: exit 0 when every step finished, 1 otherwise.
pub fn run_from_args(args: &[String]) -> i32 {
    let (plan_path, digest) = match args {
        [flag, path, second, digest] if flag == "--plan" && second == "--sha256" => {
            (PathBuf::from(path), digest)
        }
        _ => {
            eprintln!("usage: goat2-host {FINALIZE_SUBCOMMAND} --plan <file> --sha256 <digest>");
            return 2;
        }
    };
    let plan: FinalizePlan = match std::fs::read(&plan_path)
        .map_err(|e| e.to_string())
        .and_then(|b| {
            if plan_digest(&b) != *digest {
                return Err("the plan was changed after the host wrote it".to_owned());
            }
            serde_json::from_slice(&b).map_err(|e| e.to_string())
        }) {
        Ok(plan) => plan,
        Err(e) => {
            eprintln!(
                "goat2-host {FINALIZE_SUBCOMMAND}: cannot read {}: {e}",
                plan_path.display()
            );
            return 2;
        }
    };
    let receipt = run_finalizer(&plan, &SystemEffects::default());
    let text = serde_json::to_string_pretty(&receipt).unwrap_or_default();
    if let Err(e) = write_receipt(&plan.receipt_path, &text) {
        eprintln!(
            "cannot write the receipt {}: {e}",
            plan.receipt_path.display()
        );
    }
    println!("{text}");
    let ok = receipt["uninstall"]["status"] != "failed"
        && receipt["wipe"].as_array().is_some_and(|w| {
            w.iter().all(|i| {
                matches!(
                    i["outcome"].as_str(),
                    Some("removed" | "absent" | "link_removed")
                )
            })
        });
    if ok { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake {
        uninstall: Result<Value, String>,
        calls: RefCell<Vec<String>>,
    }

    impl FinalizeEffects for Fake {
        fn uninstall_host(&self, data_dir: &Path) -> Result<Value, String> {
            self.calls
                .borrow_mut()
                .push(format!("uninstall {}", data_dir.display()));
            self.uninstall.clone()
        }
        fn wait_until(&self, unix_ms: u64) {
            self.calls.borrow_mut().push(format!("wait {unix_ms}"));
        }
        fn wait_for_go(&self, _: &Path, deadline_ms: u64) -> bool {
            self.calls.borrow_mut().push(format!("go {deadline_ms}"));
            true
        }
        fn lock_store(&self, data_dir: &Path) -> Result<Box<dyn std::any::Any>, String> {
            // While the lock is held, everything but the lock file goes; the folder itself goes after.
            self.calls
                .borrow_mut()
                .push(format!("lock {}", data_dir.join("host.json").exists()));
            Ok(Box::new(()))
        }
    }

    fn plan(base: &Path, uninstall: bool) -> FinalizePlan {
        let home = base.join("home");
        let data = home.join(".goat2");
        std::fs::create_dir_all(data.join("worktrees/x")).unwrap();
        std::fs::create_dir_all(home.join(".cache/goat2")).unwrap();
        std::fs::write(data.join("host.json"), b"{}").unwrap();
        std::fs::write(data.join(STORE_LOCK), b"").unwrap();
        FinalizePlan {
            device_id: "cc-11".into(),
            data_dir: data.clone(),
            home: home.clone(),
            uninstall,
            wipe: vec![
                FinalizeWipeItem {
                    category: "worktrees".into(),
                    path: data.join("worktrees"),
                },
                FinalizeWipeItem {
                    category: "caches".into(),
                    path: home.join(".cache/goat2"),
                },
                FinalizeWipeItem {
                    category: "caches".into(),
                    path: home.clone(),
                },
                FinalizeWipeItem {
                    category: "goatData".into(),
                    path: data.clone(),
                },
            ],
            not_before_ms: 42,
            go_file: Some(base.join("go")),
            go_deadline_ms: 99,
            receipt_path: base.join("receipt.json"),
        }
    }

    #[test]
    fn the_finalizer_waits_uninstalls_then_wipes_and_refuses_unsafe_paths() {
        let dir = tempfile::tempdir().unwrap();
        let p = plan(dir.path(), true);
        let fake = Fake {
            uninstall: Ok(json!({"installed": false})),
            calls: RefCell::default(),
        };
        let receipt = run_finalizer(&p, &fake);
        assert_eq!(fake.calls.borrow()[0], "wait 42");
        assert_eq!(
            fake.calls.borrow()[1],
            "go 99",
            "nothing stops before the host left the mesh"
        );
        assert!(fake.calls.borrow()[2].starts_with("uninstall"));
        assert_eq!(
            fake.calls.borrow()[3],
            "lock true",
            "the data folder is locked before anything in it goes"
        );
        assert_eq!(receipt["uninstall"]["status"], "done");
        let outcomes: Vec<_> = receipt["wipe"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["outcome"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            outcomes,
            vec!["removed", "removed", "refused", "removed"],
            "{receipt}"
        );
        assert!(!p.data_dir.exists());
        assert!(p.home.exists(), "the home folder itself is never removed");
    }

    #[test]
    fn a_failed_uninstall_keeps_the_running_hosts_data_folder() {
        let dir = tempfile::tempdir().unwrap();
        let p = plan(dir.path(), true);
        let fake = Fake {
            uninstall: Err("systemctl failed".into()),
            calls: RefCell::default(),
        };
        let receipt = run_finalizer(&p, &fake);
        assert_eq!(receipt["uninstall"]["status"], "failed");
        let data = receipt["wipe"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["category"] == "goatData")
            .unwrap()
            .clone();
        assert_eq!(data["outcome"], "kept");
        assert!(p.data_dir.join("host.json").parent().unwrap().exists());
    }

    #[test]
    fn the_plan_file_round_trips_and_the_argv_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let p = plan(dir.path(), false);
        let text = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<FinalizePlan>(&text).unwrap(), p);
        let argv = finalize_argv(
            Path::new("/opt/goat2-host"),
            Path::new("/tmp/p.json"),
            &plan_digest(b"abc"),
        );
        assert_eq!(
            argv,
            vec![
                "/opt/goat2-host",
                FINALIZE_SUBCOMMAND,
                "--plan",
                "/tmp/p.json",
                "--sha256",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ]
        );
        assert_eq!(run_from_args(&["--nope".into()]), 2);
        assert!(
            receipt_path("cc/11 x")
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("goat2-decommission-cc_11_x-")
        );
    }

    #[test]
    fn a_plan_that_was_changed_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = plan(dir.path(), false);
        let digest = plan_digest(&serde_json::to_vec_pretty(&p).unwrap());
        p.not_before_ms = 0;
        p.go_file = None;
        let file = dir.path().join("p.json");
        std::fs::write(&file, serde_json::to_vec(&p).unwrap()).unwrap();
        let data = p.data_dir.join("host.json");
        assert!(data.exists());
        let args = |digest: &str| {
            ["--plan", file.to_str().unwrap(), "--sha256", digest].map(str::to_owned)
        };
        assert_eq!(run_from_args(&args(&digest)), 2);
        assert!(data.exists() && !p.receipt_path.exists());
        // The same file with its own digest runs.
        let own = plan_digest(&std::fs::read(&file).unwrap());
        assert_ne!(run_from_args(&args(&own)), 2);
        assert!(p.receipt_path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_receipt_is_not_written_through_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let (kept, receipt) = (dir.path().join("kept"), dir.path().join("receipt.json"));
        std::fs::write(&kept, "the person's").unwrap();
        std::os::unix::fs::symlink(&kept, &receipt).unwrap();
        write_receipt(&receipt, "{}").unwrap();
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "the person's");
        assert_eq!(std::fs::read_to_string(&receipt).unwrap(), "{}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
