//! Who else uses an install: other data folders' services, keepalives and running hosts.
use std::path::{Path, PathBuf};

use super::{Entry, Kind, Request, install, pen};
use crate::host_process::HostJson;
use crate::keepalive;
use crate::service::definitions;

/// A process of this user that runs from an install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub exe: PathBuf,
}

impl Process {
    fn name(&self) -> String {
        let name = self.exe.file_name().unwrap_or_default().to_string_lossy();
        name.trim_end_matches(" (deleted)").to_owned()
    }

    /// A Pen 2 node, or a host that serves: what loses its files when the install goes.
    fn needs_install(&self) -> bool {
        let name = self.name();
        name.starts_with("goat2-pen")
            || (name == "goat2-host" && keepalive::serves_a_host(self.pid) != Some(false))
    }
}

/// Every process of this user that runs from `prefix`, except this one (Linux and macOS; empty on Windows, which
/// refuses to delete a running program itself).
#[must_use]
pub fn processes_in(prefix: &Path) -> Vec<Process> {
    let Ok(root) = std::fs::canonicalize(prefix) else {
        return Vec::new();
    };
    crate::process_identity::executables()
        .into_iter()
        .filter(|(pid, exe)| *pid != std::process::id() && exe.starts_with(&root))
        .map(|(pid, exe)| Process { pid, exe })
        .collect()
}

/// The host `data_dir`'s record names, while its process runs.
pub(super) fn live_host(data_dir: &Path) -> Option<HostJson> {
    crate::host_process::read_host_json(&data_dir.join("host.json"))
        .filter(|record| !crate::host_process::record_gone(record))
}

/// Whether `text` (a service definition) starts something from this install: it names a folder of the prefix, or a
/// launcher that leads there. Definitions escape paths, so every spelling is looked for.
pub(super) fn names_install(text: &str, request: &Request) -> bool {
    let mut needles = Vec::new();
    let mut roots = vec![request.prefix.clone()];
    roots.extend(std::fs::canonicalize(&request.prefix));
    for root in roots {
        for folder in ["versions", "current", "bin"] {
            needles.push(root.join(folder).to_string_lossy().into_owned());
        }
    }
    if !install::owned_launchers(request).is_empty() {
        needles.push(request.bin.join("goat2").to_string_lossy().into_owned());
        needles.push("%h/.local/bin/goat2".to_owned());
    }
    needles.iter().any(|needle| {
        let systemd = needle
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%");
        let xml = needle
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        text.contains(needle.as_str()) || text.contains(&systemd) || text.contains(&xml)
    })
}

/// Everyone but `request.data_dir` who uses its install, in words for a person. Whatever cannot be read counts as
/// a user: an install someone may still need is never removed.
pub(super) fn other_users(request: &Request) -> Vec<String> {
    let mut found = Vec::new();
    match crate::update::activation::service_definitions(Some(&request.home)) {
        None => found.push("a service definition that cannot be read".to_owned()),
        Some(all) => {
            let own = definitions::own_names(&request.data_dir);
            let pen = pen::own_names(request);
            for (path, text) in all {
                let ours = own
                    .iter()
                    .map(String::as_str)
                    .chain(pen.into_iter().flatten())
                    .any(|name| definitions::is_named(&path, name));
                if !ours && names_install(&text, request) {
                    found.push(format!("the service {}", path.display()));
                }
            }
        }
    }
    found.extend(windows_tasks(&request.data_dir));
    match keepalive::owner(&request.prefix, &request.data_dir) {
        Ok(keepalive::Owner::Other(script)) => {
            found.push(format!("the keepalive of {}", script.data_dir.display()))
        }
        Ok(_) => {}
        Err(e) => found.push(e),
    }
    let own_host = live_host(&request.data_dir).map(|record| record.pid);
    let starting = keepalive::starting_hosts(&request.data_dir);
    for process in processes_in(&request.prefix) {
        if process.name() == "goat2-host"
            && process.needs_install()
            && Some(process.pid) != own_host
            && !starting.contains(&process.pid)
            && !own_host
                .is_some_and(|host| crate::process_identity::descends_from(process.pid, host))
        {
            found.push(format!("a running goat2-host (pid {})", process.pid));
        }
    }
    found.sort();
    found.dedup();
    found
}

/// Other GOAT tasks of this user in Task Scheduler. Their commands are not read: any of them may start this install.
#[cfg(windows)]
fn windows_tasks(data_dir: &Path) -> Vec<String> {
    use crate::service::systemd::{ManagerRunner, ProcessRunner};
    let own = crate::service::windows_task_name(data_dir).to_lowercase();
    match ProcessRunner.run(
        "schtasks.exe",
        &["/Query", "/FO", "CSV", "/NH"],
        std::time::Duration::from_secs(30),
    ) {
        Err(_) => vec!["Task Scheduler, which did not answer".to_owned()],
        Ok(out) => out
            .stdout
            .lines()
            .filter_map(|line| line.strip_prefix('"')?.split('"').next())
            .filter(|name| {
                let name = name.to_lowercase();
                name.contains("goat2-") && name != own
            })
            .map(|name| format!("the scheduled task {name}"))
            .collect(),
    }
}

#[cfg(not(windows))]
fn windows_tasks(_: &Path) -> Vec<String> {
    Vec::new()
}

/// Hosts and Pen 2 nodes that still run from the install once this data folder's host has stopped. Its own helpers
/// get ten seconds to follow it.
pub(super) fn still_running(request: &Request) -> Vec<String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let left: Vec<String> = processes_in(&request.prefix)
            .iter()
            .filter(|p| p.needs_install())
            .map(|p| format!("a running {} (pid {})", p.name(), p.pid))
            .collect();
        if left.is_empty() || std::time::Instant::now() >= deadline {
            return left;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// Helpers that outlive their host on purpose (open terminals keep hc running). Deleting their program does not stop
/// them, so the report names them.
pub(super) fn left_running(request: &Request) -> Vec<Entry> {
    processes_in(&request.prefix)
        .iter()
        .filter(|p| !p.needs_install())
        .map(|p| {
            Entry::new(
                Kind::Process,
                None,
                format!(
                    "{} (pid {}) still runs and ends with the terminals or work it keeps",
                    p.name(),
                    p.pid
                ),
            )
        })
        .collect()
}
