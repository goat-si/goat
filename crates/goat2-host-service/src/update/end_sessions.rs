//! On Linux an update that switches a link takes away what protects it in a running session: the kernel drops a mount from a name
//! that another file replaces. So the hosts end their fenced sessions first, and start none until the switch is done.
//!
//! On macOS the rules of a session name the paths, so they still hold after a switch.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::host_process::{HostJson, LocalConn, read_host_json};

const ROUTE: &str = "/lifecycle/end-fenced-sessions";
/// The channels' data folders in the home folder. A host of any of them may protect the same link.
const DATA_FOLDERS: [&str; 3] = [".goat2", ".goat2-release", ".goat2-dev"];
/// Longer than a host takes to end its sessions or to say that it cannot.
const LIMIT: Duration = Duration::from_secs(40);

/// Hosts that start no fenced session until this is dropped.
#[derive(Debug, Default)]
pub struct FencedSessionsEnded(Vec<HostJson>);

impl Drop for FencedSessionsEnded {
    fn drop(&mut self) {
        for host in &self.0 {
            let _ = ask(host, "x-goat-switch-done: 1\r\n");
        }
    }
}

/// Call this before a link of the installation changes, and hold the result until it has. `home` is the home folder of
/// the hosts that may protect the link. An error means that a host with such sessions could not end them. A host without
/// them, or an older one that has no fence, is no reason to wait.
pub fn end_fenced_sessions(home: Option<&Path>) -> Result<FencedSessionsEnded, String> {
    if !cfg!(target_os = "linux") {
        return Ok(FencedSessionsEnded::default());
    }
    let folders = home.map(|home| DATA_FOLDERS.map(|name| home.join(name)));
    end_in(&folders.into_iter().flatten().collect::<Vec<_>>())
}

fn end_in(data_dirs: &[PathBuf]) -> Result<FencedSessionsEnded, String> {
    let mut ended = FencedSessionsEnded::default();
    for data_dir in data_dirs {
        let Some(host) = read_host_json(&data_dir.join("host.json")) else {
            continue;
        };
        match ask(&host, "") {
            Some(200) => ended.0.push(host),
            // Not there, or it does not know the question.
            None | Some(404 | 405) => {}
            Some(_) => return Err(refusal(data_dir)),
        }
    }
    Ok(ended)
}

fn refusal(data_dir: &Path) -> String {
    format!(
        "Agents behind the Vault fence are still running for {}, and the update would take away part of their fence. Stop them and try again.",
        data_dir.display()
    )
}

/// The host's answer, None when it is not the one that wrote this record.
fn ask(host: &HostJson, headers: &str) -> Option<u16> {
    let mut conn = LocalConn::open(host.port, LIMIT)?;
    let (_, health) = conn.request("GET", "/health", None)?;
    if host.instance.is_empty() || health["instance"].as_str() != Some(host.instance.as_str()) {
        return None;
    }
    let answer = conn.request_with("POST", ROUTE, host.token.as_deref(), headers);
    // It is the right host, so no answer is a failure.
    Some(answer.map_or(500, |(status, _)| status))
}

#[cfg(test)]
#[path = "end_sessions_tests.rs"]
pub(crate) mod tests;
