//! What `goat2 uninstall` removes that the service crate does not know: the Chrome bridge registration and a Pen 2
//! node that still runs from the install once its host has stopped.

use std::path::Path;
use std::time::{Duration, Instant};

use goat2_host_screen::chrome_bridge::installer::InstallEnv;
use goat2_host_screen::chrome_bridge::uninstall::{self as chrome, Registration};
use goat2_host_service::uninstall::{Entry, Extra, Kind, Plan, Report, Request, processes_in};
use serde_json::json;

use crate::connect::{PenControlTransport, UnixPenControlTransport};

pub(super) struct HostExtra {
    chrome: InstallEnv,
}

fn entry(kind: Kind, r: Registration) -> Entry {
    Entry::new(kind, r.path, r.detail)
}

fn call_pen(request: &Request, op: &str) -> Option<serde_json::Value> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let pen = UnixPenControlTransport::new(&request.data_dir);
    rt.block_on(pen.call(json!({"op": op}))).ok()
}

fn runs_from_install(request: &Request, pid: u32) -> bool {
    processes_in(&request.prefix).iter().any(|p| p.pid == pid)
}

/// The pid of this data folder's node, when it answers and runs from the install that goes. A node started from
/// anywhere else is none of this uninstall's business.
fn node_pid(request: &Request) -> Option<u32> {
    if !request.data_dir.join("pen").is_dir() {
        return None;
    }
    let status = call_pen(request, "status")?;
    let pid = u32::try_from(status["pid"].as_u64()?).ok()?;
    runs_from_install(request, pid).then_some(pid)
}

/// Asks a node to stop and waits until it is gone; false when it still runs after the wait. Pen records an explicit stop in
/// the down file, and a host never starts a node with that record: a reinstall on the kept data folder would stay offline.
/// A record that was there before is the person's and stays.
fn stop_node(down: &Path, ask: impl FnOnce(), gone: impl Fn() -> bool, wait: Duration) -> bool {
    let was_down = down.exists();
    ask();
    let deadline = Instant::now() + wait;
    while !gone() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if !was_down {
        let _ = std::fs::remove_file(down);
    }
    true
}

impl HostExtra {
    pub(super) fn new(request: &Request) -> Result<Self, String> {
        Ok(Self {
            chrome: InstallEnv::from_system(request.data_dir.clone(), None)?,
        })
    }
}

impl Extra for HostExtra {
    fn plan(&self, request: &Request, plan: &mut Plan) {
        if let Some(pid) = node_pid(request) {
            plan.remove.push(Entry::new(
                Kind::PenNode,
                None,
                format!("stop the Pen 2 node (pid {pid})"),
            ));
        }
        let pen = request.data_dir.join("pen");
        if pen.join("identity.json").is_file() && !pen.join("left").exists() {
            plan.kept.push(Entry::new(
                Kind::PenNode,
                None,
                if request.purge_data {
                    "the other machines still list this one; run goat2-pen leave first, or forget it on another machine afterwards"
                } else {
                    "this machine stays a member of its mesh; run goat2-pen leave first to leave it"
                },
            ));
        }
        let found = chrome::plan(&self.chrome);
        plan.remove.extend(
            found
                .owned
                .into_iter()
                .map(|r| entry(Kind::ChromeBridge, r)),
        );
        plan.skipped.extend(
            found
                .foreign
                .into_iter()
                .map(|r| entry(Kind::ChromeBridge, r)),
        );
        // A host's own check for its parents does not exist on Windows; a thread's shell carries these markers.
        if cfg!(windows)
            && crate::cli::domains::auth_cmd::detect_thread_env_var(|name| std::env::var_os(name))
                .is_some()
        {
            plan.blockers.push(
                "this command runs in a GOAT thread, whose host it would stop; run it from a terminal outside GOAT"
                    .to_owned(),
            );
        }
    }

    fn apply(&self, request: &Request, report: &mut Report) {
        if let Some(pid) = node_pid(request) {
            let stopped = stop_node(
                &request.data_dir.join("pen/down"),
                || {
                    let _ = call_pen(request, "stop");
                },
                || !runs_from_install(request, pid),
                Duration::from_secs(10),
            );
            if !stopped {
                report.failed.push(Entry::new(
                    Kind::PenNode,
                    None,
                    format!("the Pen 2 node (pid {pid}) did not stop; stop it with goat2-pen down, and after a reinstall start it with goat2-pen up"),
                ));
            } else {
                report.removed.push(Entry::new(
                    Kind::PenNode,
                    None,
                    format!("stopped the Pen 2 node (pid {pid})"),
                ));
            }
        }
        let done = chrome::remove(&self.chrome);
        report.removed.extend(
            done.removed
                .into_iter()
                .map(|r| entry(Kind::ChromeBridge, r)),
        );
        report.failed.extend(
            done.failed
                .into_iter()
                .map(|r| entry(Kind::ChromeBridge, r)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopping_a_node_leaves_no_down_record_that_would_keep_a_reinstall_offline() {
        let dir = tempfile::tempdir().unwrap();
        let down = dir.path().join("down");
        let ask = || std::fs::write(&down, "").unwrap();
        assert!(stop_node(&down, ask, || down.exists(), Duration::ZERO));
        assert!(!down.exists());

        // Taken down by the person before: still down afterwards.
        ask();
        assert!(stop_node(&down, ask, || true, Duration::ZERO));
        assert!(down.exists());

        // A node that did not stop keeps the record of the stop it was asked for.
        std::fs::remove_file(&down).unwrap();
        assert!(!stop_node(&down, ask, || false, Duration::ZERO));
        assert!(down.exists());
    }
}
