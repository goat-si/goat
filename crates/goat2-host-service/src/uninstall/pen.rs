//! The Pen 2 node's OS service (`goat2-pen up` registers it). It starts a program of this install, so it goes with it:
//! left behind it would fail over and over. Membership in the mesh is not touched: the node's files are in the data
//! folder, and the host of a new install starts the node again.
use std::path::Path;
#[cfg(not(windows))]
use std::time::Duration;

use super::{Entry, Kind, Plan, Report, Request, users};
use crate::keepalive::same_folder;
#[cfg(not(windows))]
use crate::service::systemd::{ManagerRunner, ProcessRunner, manager_unit_dirs};

/// The definition files of the Pen service whose node is in `request.data_dir`: a Pen service runs its channel's
/// default node (`~/.goat2/pen`, `~/.goat2-dev/pen`), so any other data folder has none.
fn own_names(request: &Request) -> Option<[&'static str; 2]> {
    if same_folder(&request.data_dir, &request.home.join(".goat2")) {
        Some(["goat2-pen.service", "si.goat.goat2.pen.plist"])
    } else if same_folder(&request.data_dir, &request.home.join(".goat2-dev")) {
        Some(["goat2-dev-pen.service", "si.goat.goat2.dev.pen.plist"])
    } else {
        None
    }
}

/// The name of its Windows logon task without the account (service_task.go TaskPrefix).
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn own_task_prefix(request: &Request) -> Option<&'static str> {
    let [unit, _] = own_names(request)?;
    Some(if unit.contains("-dev-") {
        "goat2-dev-pen-"
    } else {
        "goat2-pen-"
    })
}

/// The files of this data folder's Pen service definitions.
pub(super) fn definition_files(request: &Request) -> Vec<std::path::PathBuf> {
    found(request).into_iter().map(|(path, _)| path).collect()
}

/// This data folder's Pen service definitions, and whether each starts a program of this install.
fn found(request: &Request) -> Vec<(std::path::PathBuf, bool)> {
    let Some(names) = own_names(request) else {
        return Vec::new();
    };
    // A task that cannot be read counts as another user of the install (users::other_users), which keeps it whole.
    #[cfg(windows)]
    if let Ok(task) = super::tasks::own_pen(request) {
        return task
            .into_iter()
            .map(|t| (t.path.into(), users::names_install(&t.xml, request)))
            .collect();
    }
    let mut found: Vec<(std::path::PathBuf, bool)> =
        crate::update::activation::service_definitions(Some(&request.home))
            .into_iter()
            .flatten()
            .filter(|(path, _)| names.iter().any(|name| path.ends_with(name)))
            .map(|(path, text)| (path, users::names_install(&text, request)))
            .collect();
    found.sort();
    found.dedup();
    found
}

pub(super) fn plan(request: &Request, plan: &mut Plan) {
    for (path, ours) in found(request) {
        if ours {
            plan.remove.push(Entry::new(
                Kind::PenService,
                path,
                "stop and remove the Pen 2 service (this machine stays a member of its mesh)",
            ));
        } else {
            plan.skipped.push(Entry::new(
                Kind::PenService,
                path,
                "it starts Pen 2 from another install",
            ));
        }
    }
}

pub(super) fn apply(request: &Request, report: &mut Report) {
    for (path, ours) in found(request) {
        if !ours {
            continue;
        }
        let entry = Entry::new(
            Kind::PenService,
            path.clone(),
            "stopped and removed the Pen 2 service",
        );
        match remove(&path) {
            Ok(()) => report.removed.push(entry),
            Err(e) => report.failed.push(Entry { detail: e, ..entry }),
        }
    }
}

#[cfg(windows)]
fn remove(path: &Path) -> Result<(), String> {
    super::tasks::remove(&path.to_string_lossy())
}

#[cfg(not(windows))]
fn remove(path: &Path) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("the service has no name")?;
    let timeout = Duration::from_secs(30);
    let run = |program: &str, args: &[&str]| {
        ProcessRunner
            .run(program, args, timeout)
            .map(|_| ())
            .map_err(|e| format!("{program} {}: {e:?}", args.join(" ")))
    };
    if let Some(label) = name.strip_suffix(".plist") {
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        // A job that is not loaded is an error here and fine: a node that still runs is looked for afterwards.
        let _ = run("launchctl", &["bootout", &format!("gui/{uid}/{label}")]);
        return std::fs::remove_file(path).map_err(|e| e.to_string());
    }
    let managed = manager_unit_dirs()?.is_some();
    if managed {
        run("systemctl", &["--user", "disable", "--now", name])?;
    } else if let Some(folder) = path.parent() {
        let link = folder.join("default.target.wants").join(name);
        if std::fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink()) {
            std::fs::remove_file(&link).map_err(|e| format!("{}: {e}", link.display()))?;
        }
    }
    std::fs::remove_file(path).map_err(|e| e.to_string())?;
    if managed {
        run("systemctl", &["--user", "daemon-reload"])?;
    }
    Ok(())
}
