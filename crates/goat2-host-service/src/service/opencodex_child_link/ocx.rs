//! The `ocx-child` commands GOAT runs: `connect status --json`, `attach ... --key-stdin` and
//! `detach --json --expect-link` (OpenCodex `native/ocx-child/src/cli.rs`). None of their output is passed on or
//! logged: only exit codes and the parsed connect state.
//!
//! They run through the spawn lock with a hidden console and a scrubbed environment. On Windows a stopped status or
//! detach ends with everything it started ([ProcessTree]), since the `ocx-child` on PATH may be a launcher whose real
//! program would go on. `attach` runs outside any job of GOAT's: it starts the daemon, which asks to break away and does
//! not start where a job refuses that. A job that allows it is no way out either: under a host in a job of its own that
//! refuses it (Task Scheduler) the daemon would start, stay in that job and end with it.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use goat2_contracts::opencodex_child_link::OpenCodexLinkKey;
use goat2_engine_api::spawn_guard::{NoConsoleWindow, ProcessTree, spawn_locked};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};

/// The most `connect status` output read.
const MAX_STATUS_BYTES: u64 = 64 * 1024;

/// How an `ocx-child` command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    /// Its exit code (None: ended by a signal).
    Exited(Option<i32>),
    /// Past its deadline: killed and reaped.
    TimedOut,
    /// It could not be started.
    NotStarted,
}

/// What `ocx-child connect status --json` said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Connect {
    Disconnected,
    Connected {
        link_id: Option<String>,
        tunnel_port: Option<u16>,
    },
    /// `invalid`, an unreadable answer or a failed command.
    Unknown,
}

fn command(ocx: &Path) -> Command {
    // Not found when agents can change it and the Vault fence is on.
    let start = goat2_host_kit::fenced_start::unfenced_blocking(ocx);
    let (ocx, first) = start.unwrap_or_else(|error| {
        tracing::warn!(%error, "ocx is not started because of the Vault fence");
        ("/nonexistent/changed-by-agents".into(), Vec::new())
    });
    let mut cmd = Command::new(ocx);
    cmd.args(first);
    if let Some(path) = goat2_engine_api::vault_fence::program::unchangeable_path() {
        cmd.env("PATH", path);
    }
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    cmd.no_console_window();
    cmd.kill_on_drop(true);
    cmd
}

/// Starts a command that starts nothing which has to outlive it when it is stopped.
fn spawn_owned(cmd: &mut Command) -> std::io::Result<(Child, ProcessTree)> {
    ProcessTree::spawn(cmd, |cmd| spawn_locked(|| cmd.spawn()))
}

async fn settle(mut child: Child, tree: ProcessTree, timeout: Duration) -> End {
    match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => {
            tree.release();
            End::Exited(status.code())
        }
        Ok(Err(_)) => End::Exited(None),
        Err(_) => {
            tree.kill(&mut child);
            let _ = child.wait().await;
            End::TimedOut
        }
    }
}

/// `ocx-child connect status --json`: only an exact `disconnected` or `connected` answer counts.
pub(super) async fn connect_status(ocx: &Path, timeout: Duration) -> Connect {
    let mut cmd = command(ocx);
    cmd.args(["connect", "status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok((mut child, tree)) = spawn_owned(&mut cmd) else {
        return Connect::Unknown;
    };
    let Some(stdout) = child.stdout.take() else {
        return Connect::Unknown;
    };
    let read = async {
        let mut out = Vec::new();
        let _ = stdout.take(MAX_STATUS_BYTES).read_to_end(&mut out).await;
        out
    };
    let Ok(out) = tokio::time::timeout(timeout, read).await else {
        tree.kill(&mut child);
        let _ = child.wait().await;
        return Connect::Unknown;
    };
    if settle(child, tree, timeout).await != End::Exited(Some(0)) {
        return Connect::Unknown;
    }
    parse_connect(&out)
}

pub(super) fn parse_connect(out: &[u8]) -> Connect {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(out) else {
        return Connect::Unknown;
    };
    match value.get("state").and_then(serde_json::Value::as_str) {
        Some("disconnected") => Connect::Disconnected,
        Some("connected") => Connect::Connected {
            link_id: value
                .pointer("/link/linkId")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            tunnel_port: value
                .pointer("/link/tunnelPort")
                .and_then(serde_json::Value::as_u64)
                .and_then(|p| u16::try_from(p).ok()),
        },
        _ => Connect::Unknown,
    }
}

/// `ocx-child attach --link-id <id> --tunnel-port <port> --key-stdin` with `{"apiKeyId","key"}` on stdin.
///
/// Credential boundary: this is the only place GOAT hands the link key on, and stdin is the only way it goes (never
/// argv or the environment). The payload buffer is zeroized when dropped; stdin is closed right after the write.
/// `ocx-child` then keeps the key in its own state on this machine, which its own detach removes (OpenCodex's
/// custody, not GOAT's).
pub(super) async fn attach(
    ocx: &Path,
    link_id: &str,
    api_key_id: &str,
    key: &OpenCodexLinkKey,
    tunnel_port: u16,
    timeout: Duration,
) -> End {
    let mut cmd = command(ocx);
    cmd.arg("attach")
        .arg("--link-id")
        .arg(link_id)
        .arg("--tunnel-port")
        .arg(tunnel_port.to_string())
        .arg("--key-stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Not spawn_owned: the daemon has to start and stay (see the module's notes).
    let Ok(mut child) = spawn_locked(|| cmd.spawn()) else {
        return End::NotStarted;
    };
    if let Some(mut stdin) = child.stdin.take() {
        // Both values are checked shapes (letters, digits and `_ . : -`): nothing to escape in JSON.
        let mut payload = zeroize::Zeroizing::new(String::with_capacity(96 + api_key_id.len()));
        payload.push_str("{\"apiKeyId\":\"");
        payload.push_str(api_key_id);
        payload.push_str("\",\"key\":\"");
        payload.push_str(key.expose());
        payload.push_str("\"}\n");
        // A child that ended early refuses the write; its exit code says why.
        let _ = tokio::time::timeout(timeout, stdin.write_all(payload.as_bytes())).await;
        drop(stdin);
    }
    settle(child, ProcessTree::default(), timeout).await
}

/// `ocx-child detach --json --expect-link <id>`: exit 0 also when nothing is attached; 5 another link; 6 residue.
pub(super) async fn detach(ocx: &Path, link_id: &str, timeout: Duration) -> End {
    let mut cmd = command(ocx);
    cmd.args(["detach", "--json", "--expect-link", link_id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok((child, tree)) = spawn_owned(&mut cmd) else {
        return End::NotStarted;
    };
    settle(child, tree, timeout).await
}

#[cfg(all(test, windows))]
#[path = "ocx_windows_tests.rs"]
mod windows_tests;
