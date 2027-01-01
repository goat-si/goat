//! `goat2 uninstall`: takes one data folder's GOAT 2 server off this machine.
//!
//! [plan] lists every item first and changes nothing; [apply] makes the plan again, removes exactly those items and
//! checks each one's ownership once more right before it goes. An install prefix can serve several data folders (and so
//! several channels): while another one uses it, its launchers and versions all stay and the report says who uses them.
//! The data folder stays unless it is asked for. The callers in crates above add what they own (the Chrome bridge, a
//! running Pen 2 node) through [Extra].

use std::path::PathBuf;

use serde::Serialize;

use crate::keepalive;
use crate::service::definitions;

mod data;
mod install;
mod pen;
#[cfg(windows)]
pub(crate) mod tasks;
mod users;

pub use users::processes_in;

/// What an entry of a [Plan] or [Report] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Keepalive,
    Service,
    Host,
    PenService,
    PenNode,
    ChromeBridge,
    Launcher,
    Version,
    InstallFile,
    Data,
    /// A process that keeps running.
    Process,
}

/// One thing that goes, stays or failed, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    pub detail: String,
}

impl Entry {
    pub fn new(kind: Kind, path: impl Into<Option<PathBuf>>, detail: impl Into<String>) -> Self {
        Self {
            kind,
            path: path.into(),
            detail: detail.into(),
        }
    }
}

/// Which install to take off, and from where. Every path is explicit, so a test never reaches a real one.
#[derive(Debug, Clone)]
pub struct Request {
    pub data_dir: PathBuf,
    pub home: PathBuf,
    /// The install whose launchers and versions go.
    pub prefix: PathBuf,
    /// Every prefix whose keepalive may keep this data folder's host ([keepalive::candidate_prefixes]).
    pub keepalive_prefixes: Vec<PathBuf>,
    /// The launcher folder (`~/.local/bin`; `<prefix>\bin` on Windows).
    pub bin: PathBuf,
    /// The Linux desktop app this command came with, when it did.
    pub app: Option<PathBuf>,
    pub purge_data: bool,
}

impl Request {
    /// The install this command itself belongs to, else the default prefix.
    pub fn for_this_machine(data_dir: PathBuf, purge_data: bool) -> Result<Self, String> {
        let home = crate::config::home_dir().ok_or("no HOME, so nothing can be looked up")?;
        let keepalive_prefixes = keepalive::candidate_prefixes();
        // The plain spelling: a trailing slash would make a link look like the folder it leads to.
        let data_dir: PathBuf = data_dir.components().collect();
        let prefix = keepalive_prefixes
            .first()
            .cloned()
            .ok_or("cannot find the install folder")?;
        let bin = if cfg!(windows) {
            prefix.join("bin")
        } else {
            home.join(".local/bin")
        };
        let prefix = crate::service::task::plain_windows_path(&prefix);
        Ok(Self {
            data_dir,
            home,
            prefix,
            keepalive_prefixes,
            bin,
            app: std::env::current_exe()
                .ok()
                .and_then(|exe| crate::desktop_link::app_of(&exe)),
            purge_data,
        })
    }
}

/// What an uninstall would do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// What goes, in order.
    pub remove: Vec<Entry>,
    /// What belongs to someone else, or cannot be shown to be GOAT's.
    pub skipped: Vec<Entry>,
    /// What stays on purpose.
    pub kept: Vec<Entry>,
    /// Why a real run refuses before it changes anything.
    pub blockers: Vec<String>,
}

/// What an uninstall did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub removed: Vec<Entry>,
    pub skipped: Vec<Entry>,
    pub kept: Vec<Entry>,
    pub failed: Vec<Entry>,
}

/// The parts of an uninstall that live in crates above this one. Called once the host is stopped and before any
/// launcher, version or data goes.
pub trait Extra {
    fn plan(&self, request: &Request, plan: &mut Plan);
    fn apply(&self, request: &Request, report: &mut Report);
}

/// Lists what an uninstall of `request` does. Changes and creates nothing.
pub fn plan(request: &Request, extra: &dyn Extra) -> Plan {
    let mut plan = Plan::default();
    plan_running(request, &mut plan);
    pen::plan(request, &mut plan);
    extra.plan(request, &mut plan);
    let used_by = users::other_users(request);
    install::plan(request, &used_by, &mut plan);
    data::plan(request, &used_by, &mut plan);
    plan
}

/// The keepalive, the service and the host itself.
fn plan_running(request: &Request, plan: &mut Plan) {
    for prefix in &request.keepalive_prefixes {
        let path = prefix.join(keepalive::SCRIPT);
        match keepalive::owner(prefix, &request.data_dir) {
            Err(e) => plan.blockers.push(e),
            Ok(keepalive::Owner::Other(script)) => plan.skipped.push(Entry::new(
                Kind::Keepalive,
                path,
                format!("it keeps the host of {}", script.data_dir.display()),
            )),
            Ok(owner) => match keepalive::running(prefix) {
                Err(e) => plan.blockers.push(e),
                Ok(pid) if owner != keepalive::Owner::None => plan.remove.push(Entry::new(
                    Kind::Keepalive,
                    path,
                    pid.map_or_else(
                        || "keepalive script (not running)".to_owned(),
                        |pid| format!("stop the keepalive loop (pid {pid}) and remove its script"),
                    ),
                )),
                Ok(Some(_)) => plan.blockers.push(format!(
                    "a keepalive runs for {} but its {} is missing, so its data folder is unknown",
                    prefix.display(),
                    keepalive::SCRIPT
                )),
                Ok(None) => {}
            },
        }
    }
    // A service may be registered with another spelling of the folder, which gives its unit another name.
    let mut spellings = vec![request.data_dir.clone()];
    match definitions::own(&request.data_dir, &request.home) {
        definitions::Own::None => {}
        definitions::Own::Ours(list) => {
            spellings.extend(list.iter().map(|service| service.data_dir.clone()));
            plan.remove.extend(list.into_iter().map(|service| {
                Entry::new(
                    Kind::Service,
                    service.path,
                    "stop and remove the goat2-host service",
                )
            }));
        }
        definitions::Own::Foreign(path) => plan.skipped.push(Entry::new(
            Kind::Service,
            path,
            "it has this service's name but GOAT did not write it for this data folder",
        )),
        definitions::Own::Unknown(why) => plan.blockers.push(why),
    }
    let Some(record) = users::live_host(&request.data_dir) else {
        return;
    };
    if record.owner == crate::config::HostOwner::App {
        plan.blockers.push(format!(
            "the GOAT app runs the host of {}; quit the app first (this removes the server; {})",
            request.data_dir.display(),
            if cfg!(target_os = "linux") {
                "to remove the app itself, delete its folder"
            } else {
                "the app itself is removed with its own uninstaller"
            }
        ));
    }
    if runs_inside(&spellings, record.pid) {
        plan.blockers.push(
            "this command runs inside the GOAT host it would stop; run it from a terminal outside GOAT"
                .to_owned(),
        );
    }
    plan.remove.push(Entry::new(
        Kind::Host,
        None,
        format!("stop goat2-host (pid {})", record.pid),
    ));
}

/// Whether this command ends together with the host: it was started by it, or it runs in its systemd unit (a GOAT
/// terminal's shell outlives the host as a process, but not the unit's stop).
fn runs_inside(data_dirs: &[PathBuf], host: u32) -> bool {
    let groups = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    crate::process_identity::descends_from(std::process::id(), host)
        || data_dirs.iter().any(|dir| {
            let unit = format!("/{}.service", crate::service::unit_base(dir));
            groups
                .lines()
                .any(|line| line.ends_with(&unit) || line.contains(&format!("{unit}/")))
        })
}

/// How long an uninstall waits for an update that is running.
const UPDATE_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Runs the uninstall. Err: it refused before changing anything, with the plan whose blockers say why.
pub fn apply(request: &Request, extra: &dyn Extra) -> Result<Report, Box<Plan>> {
    let mut plan = plan(request, extra);
    if !plan.blockers.is_empty() {
        return Err(Box::new(plan));
    }
    // The update locks live in ~/.goat2, also for an install that never had that folder.
    let shared_home = request.home.join(".goat2");
    let had_shared_home = shared_home.exists();
    // No update may switch launchers or publish a version meanwhile.
    let lock = if request.prefix.is_dir() {
        match crate::update::activation::lock_update_within(&request.prefix, UPDATE_WAIT) {
            Ok(lock) => Some(lock),
            Err(e) => {
                plan.blockers.push(e);
                return Err(Box::new(plan));
            }
        }
    } else {
        None
    };
    let mut report = Report::default();
    let is_running = |e: &Entry| matches!(e.kind, Kind::Keepalive | Kind::Service | Kind::Host);
    let running: Vec<Entry> = plan
        .remove
        .iter()
        .filter(|e| is_running(e))
        .cloned()
        .collect();
    if let Err(why) = crate::decommission::retire_host(
        &request.data_dir,
        &request.home,
        &request.keepalive_prefixes,
    ) {
        report.failed.push(Entry::new(Kind::Host, None, why));
        report.skipped = plan.skipped;
        report.kept = plan.kept;
        let rest = plan.remove.into_iter().filter(|e| !is_running(e));
        report.kept.extend(rest.map(|e| Entry {
            detail: "not removed, because the host was not stopped".to_owned(),
            ..e
        }));
        return Ok(report);
    }
    // The install and the data folder are looked at again below; the rest of the plan's answers stand.
    let of_install =
        |e: &Entry| matches!(e.kind, Kind::Launcher | Kind::Version | Kind::InstallFile);
    report.skipped = plan
        .skipped
        .into_iter()
        .filter(|e| !of_install(e))
        .collect();
    if !request.purge_data {
        report.kept = plan.kept.into_iter().filter(|e| !of_install(e)).collect();
    }
    report.removed.extend(running);
    #[cfg(windows)]
    tasks::forget_own_one_shots(request);
    pen::apply(request, &mut report);
    extra.apply(request, &mut report);
    // Asked again now: a host may have been started from this prefix since the plan.
    let mut used_by = users::other_users(request);
    used_by.extend(users::still_running(request));
    used_by.sort();
    used_by.dedup();
    let left_running = users::left_running(request);
    install::apply(request, &used_by, &mut report);
    report.kept.extend(left_running);
    // Windows cannot delete the update locks in ~/.goat2 while this one is open.
    let lock = if cfg!(windows) { None } else { lock };
    // A purge never pulls the files from under a Pen node that did not stop.
    let pen_left = report
        .failed
        .iter()
        .any(|e| matches!(e.kind, Kind::PenNode | Kind::PenService));
    if request.purge_data && pen_left {
        report.kept.push(Entry::new(
            Kind::Data,
            request.data_dir.clone(),
            "not deleted, because the Pen 2 node in it could not be stopped",
        ));
    } else {
        data::apply(request, &used_by, &mut report);
    }
    drop(lock);
    if !had_shared_home {
        remove_own_locks(&shared_home);
    }
    Ok(report)
}

/// Takes away the lock files [apply] made in a folder that did not exist before; anything else in it stays.
fn remove_own_locks(shared_home: &std::path::Path) {
    let locks = shared_home.join("update-locks");
    for file in std::fs::read_dir(&locks).into_iter().flatten().flatten() {
        let _ = std::fs::remove_file(file.path());
    }
    let _ = std::fs::remove_dir(&locks);
    let _ = std::fs::remove_dir(shared_home);
}

#[cfg(test)]
#[path = "uninstall_tests.rs"]
mod tests;
