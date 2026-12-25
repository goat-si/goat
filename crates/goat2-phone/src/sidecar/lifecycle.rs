//! Supervised sidecar process lifecycle helpers: graceful `SIGTERM` (`1.5s` grace -> `SIGKILL`)
//! teardown and bounded `32 KiB` `stderr` ring capture for crash diagnostics.

use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use goat2_engine_api::process::StderrTail;
use goat2_engine_api::spawn_guard::ProcessTree;
#[cfg(unix)]
use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
use tokio::io::AsyncReadExt;

/// Bounded `stderr` capture ring capacity (`32 KiB`) for actionable sidecar crash diagnostics.
pub const SIDECAR_STDERR_RING_BYTES: usize = 32 * 1024;

/// Graceful `SIGTERM` wait window before escalating to `SIGKILL` (`1.5s`).
pub const GRACEFUL_SHUTDOWN_GRACE: Duration = Duration::from_millis(1_500);

/// Final reap timeout after `SIGKILL`.
const FORCE_KILL_REAP_TIMEOUT: Duration = Duration::from_millis(500);

/// Thread-safe bounded `32 KiB` ring buffer capturing a child process's `stderr` tail.
#[derive(Debug, Clone)]
pub struct StderrRingBuffer {
    inner: Arc<StdMutex<StderrTail>>,
    max_bytes: usize,
}

impl Default for StderrRingBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl StderrRingBuffer {
    pub fn new() -> Self {
        Self::with_max_bytes(SIDECAR_STDERR_RING_BYTES)
    }

    pub fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            inner: Arc::new(StdMutex::new(StderrTail::with_max_bytes(max_bytes))),
            max_bytes,
        }
    }

    pub fn clear(&self) {
        *self.inner.lock().unwrap_or_else(|e| e.into_inner()) =
            StderrTail::with_max_bytes(self.max_bytes);
    }

    pub fn push(&self, chunk: &[u8]) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(chunk);
    }

    pub fn is_truncated(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_truncated()
    }

    pub fn snapshot(&self) -> String {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).text()
    }
}

/// Spawns a background drain task reading `stderr` into `ring` until EOF so the sidecar never
/// blocks on a full pipe and its latest `32 KiB` of diagnostics remain inspectable on crash.
pub(crate) fn spawn_stderr_drain(
    mut stderr: tokio::process::ChildStderr,
    ring: StderrRingBuffer,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        loop {
            match stderr.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => ring.push(&buf[..n]),
            }
        }
    })
}

/// Synchronously terminates the sidecar process tree: sends `SIGKILL` to the Unix process group
/// while the leader is unreaped (without `unsafe`), closes the Windows kill-on-close Job Object,
/// and sends a direct kill to the child handle.
pub(crate) fn kill_child_tree_now(child: &mut tokio::process::Child, tree: &ProcessTree) {
    #[cfg(unix)]
    if let Some(pid) = child.id()
        && pid > 1
    {
        send_unix_signal(pid, "-KILL");
    }
    tree.close();
    let _ = child.start_kill();
}

/// Sends `SIGTERM` to the spawned sidecar's process group on Unix (without `unsafe` code),
/// waits up to [`GRACEFUL_SHUTDOWN_GRACE`] (`1.5s`) for clean exit, and escalates to `SIGKILL`
/// (process group on Unix, Job Object close on Windows) + bounded reap if still alive.
pub(crate) async fn graceful_shutdown_child(child: &mut tokio::process::Child, tree: &ProcessTree) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        tree.close();
        return;
    }

    #[cfg(unix)]
    {
        if let Some(pid) = child.id()
            && pid > 1
        {
            send_unix_signal(pid, "-TERM");
            if tokio::time::timeout(GRACEFUL_SHUTDOWN_GRACE, child.wait())
                .await
                .is_ok()
            {
                tree.close();
                return;
            }
        }
    }

    kill_child_tree_now(child, tree);
    let _ = tokio::time::timeout(FORCE_KILL_REAP_TIMEOUT, child.wait()).await;
}

#[cfg(unix)]
fn send_unix_signal(pid: u32, signal: &str) {
    // Sidecar children are spawned with `process_group(0)`, so `-pid` targets the process group
    // led by the unreaped child. Fall back to signalling `pid` directly if group signal fails.
    let pgid_arg = format!("-{pid}");
    let Ok(kill) = goat2_engine_api::vault_fence::program::unchangeable("kill") else {
        return;
    };
    let mut group_cmd = std::process::Command::new(&kill);
    group_cmd
        .no_console_window()
        .args([signal, "--", &pgid_arg])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let group_ok = spawn_locked(|| group_cmd.spawn())
        .and_then(|mut child| child.wait())
        .is_ok_and(|s| s.success());
    if !group_ok {
        let pid_arg = pid.to_string();
        let mut pid_cmd = std::process::Command::new(&kill);
        pid_cmd
            .no_console_window()
            .args([signal, "--", &pid_arg])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Ok(mut child) = spawn_locked(|| pid_cmd.spawn()) {
            let _ = child.wait();
        }
    }
}
