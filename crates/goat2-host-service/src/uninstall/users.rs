//! Who else uses an install: other data folders' services, keepalives and running hosts.
use std::path::{Path, PathBuf};

#[cfg(windows)]
use super::tasks;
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
        let name = name.trim_end_matches(" (deleted)");
        name.strip_suffix(".exe").unwrap_or(name).to_owned()
    }

    /// A Pen 2 node, or a host that serves: what loses its files when the install goes.
    fn needs_install(&self) -> bool {
        let name = self.name();
        name.starts_with("goat2-pen")
            || (name == "goat2-host" && keepalive::serves_a_host(self.pid) != Some(false))
    }
}

/// Every process of this user that runs from `prefix`, except this one.
#[must_use]
pub fn processes_in(prefix: &Path) -> Vec<Process> {
    let Ok(root) = std::fs::canonicalize(prefix) else {
        return Vec::new();
    };
    crate::process_identity::executables()
        .into_iter()
        .map(|(pid, exe)| (pid, std::fs::canonicalize(&exe).unwrap_or(exe)))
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
/// launcher that leads there.
pub(super) fn names_install(text: &str, request: &Request) -> bool {
    let mut roots = vec![request.prefix.clone()];
    roots.extend(std::fs::canonicalize(&request.prefix));
    let roots: Vec<String> = roots
        .iter()
        .map(|root| root.to_string_lossy().into_owned())
        .collect();
    let mut launchers = Vec::new();
    if !install::owned_launchers(request).is_empty() {
        launchers.push(request.bin.join("goat2").to_string_lossy().into_owned());
        launchers.push("%h/.local/bin/goat2".to_owned());
    }
    names_any(text, &roots, launchers, cfg!(windows))
}

/// Whether `text` names `versions`, `current` or `bin` of one of `roots`, or one of `launchers`. Definitions escape paths,
/// so every spelling is looked for. Windows paths ignore case and take both separators, and a resolved one starts with
/// `\\?\`, which a task does not have.
fn names_any(text: &str, roots: &[String], launchers: Vec<String>, windows: bool) -> bool {
    let fold = |s: &str| {
        if windows {
            s.to_lowercase().replace('/', "\\")
        } else {
            s.to_owned()
        }
    };
    let mut needles = launchers;
    for root in roots {
        let root = if windows {
            crate::service::task::plain_windows_path(Path::new(root))
                .to_string_lossy()
                .into_owned()
        } else {
            root.clone()
        };
        let root = root.trim_end_matches(['/', '\\']);
        needles.extend(["versions", "current", "bin"].map(|folder| format!("{root}/{folder}")));
    }
    let text = fold(text);
    needles.iter().any(|needle| {
        let needle = fold(needle);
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
            let mut own = match definitions::own(&request.data_dir, &request.home) {
                definitions::Own::Ours(list) => list.into_iter().filter_map(|r| r.path).collect(),
                _ => Vec::new(),
            };
            own.extend(pen::definition_files(request));
            for (path, text) in all {
                let ours = own.iter().any(|file| definitions::belongs_to(&path, file));
                if !ours && names_install(&text, request) {
                    found.push(format!("the service {}", path.display()));
                }
            }
        }
    }
    #[cfg(windows)]
    match tasks::other_users(request) {
        Ok(tasks) => found.extend(tasks),
        Err(e) => found.push(format!("a scheduled task that cannot be read ({e})")),
    }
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
        // The goat2 that started this command ends with it.
        .filter(|p| {
            !p.needs_install() && !crate::process_identity::descends_from(std::process::id(), p.pid)
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_task_names_the_install_its_resolved_prefix_leads_to() {
        let roots = [r"\\?\C:\Users\A & B\goat2-host".to_owned()];
        let names = |text: &str| names_any(text, &roots, Vec::new(), true);
        assert!(names(
            r"<Command>C:\Users\A &amp; B\goat2-host\versions\v1\goat2-pen.exe</Command>"
        ));
        assert!(names(
            r"<Command>c:\users\a &amp; b\GOAT2-HOST\current\goat2-host-1\goat2-host.exe</Command>"
        ));
        assert!(!names(
            r"<Command>C:\Users\A &amp; B\other\versions\v1\goat2-pen.exe</Command>"
        ));
    }
}
