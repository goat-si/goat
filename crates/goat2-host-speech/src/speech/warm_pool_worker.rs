//! Process-tree supervision and JSON-line RPC handle for a resident speech worker process.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};

use super::WorkerKey;

/// Maximum single JSON reply line accepted from a speech worker (1 MiB).
const MAX_REPLY_BYTES: u64 = 1024 * 1024;
/// Short reap window after an escalated kill.
const POST_KILL_REAP_TIMEOUT: Duration = Duration::from_millis(250);

/// Every live speech worker process (checked out or idling in the warm pool), reachable without
/// holding any async session lock so shutdown can terminate every worker immediately.
#[derive(Default)]
pub(crate) struct WorkerProcessRegistry {
    next: AtomicU64,
    live: Mutex<HashMap<u64, WorkerProc>>,
}

pub(crate) struct WorkerProc {
    tree: goat2_engine_api::spawn_guard::ProcessTree,
    /// The worker's pid, which leads its Unix process group; Windows closes the job instead.
    #[cfg(unix)]
    pid: Option<u32>,
    /// Records the worker's process group in `host.json` while it lives so a SIGKILLed host's
    /// worker is still cleaned up on recovery.
    _group: Option<goat2_engine_api::owned_groups::OwnedGroup>,
}

impl WorkerProc {
    /// Ends the worker and everything it started: the Windows job, or the Unix process group.
    /// Must only be called while the leader child is still unreaped so the PGID cannot be reused.
    fn kill(&self) {
        self.tree.close();
        #[cfg(unix)]
        if let Some(pgid) = self.pid.and_then(|pid| libc::pid_t::try_from(pid).ok())
            && pgid > 1
        {
            // SAFETY: signals only the process group led by our unreaped child.
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
            }
        }
    }
}

impl WorkerProcessRegistry {
    pub(crate) fn register(self: &Arc<Self>, proc: WorkerProc) -> WorkerRegistration {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.live
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, proc);
        WorkerRegistration {
            procs: self.clone(),
            id,
            reaped: false,
        }
    }

    pub(crate) fn kill_all(&self) -> usize {
        let live = self.live.lock().unwrap_or_else(|p| p.into_inner());
        for proc in live.values() {
            proc.kill();
        }
        live.len()
    }
}

/// A worker's entry in [`WorkerProcessRegistry`]. Placed as the first field of [`WarmWorker`] so
/// it drops before [`Child`]: the process group is ended while its leader is still unreaped, then
/// `Child` drops with `kill_on_drop(true)`.
pub(crate) struct WorkerRegistration {
    procs: Arc<WorkerProcessRegistry>,
    id: u64,
    reaped: bool,
}

impl WorkerRegistration {
    /// Immediately terminates the tracked process tree while the leader is still unreaped.
    fn kill_now(&mut self) {
        if self.reaped {
            return;
        }
        self.reaped = true;
        let mut live = self.procs.live.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(proc) = live.remove(&self.id) {
            proc.kill();
        }
    }
}

impl Drop for WorkerRegistration {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        let mut live = self.procs.live.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(proc) = live.remove(&self.id) {
            proc.kill();
        }
    }
}

/// Error kind from a single JSON-line request to a [`WarmWorker`].
#[derive(Debug)]
pub(crate) enum WorkerRequestError {
    /// Stdin write or stdout read failed or reached premature EOF (worker died/crashed).
    Transport(&'static str),
    /// Worker did not answer before the request timeout.
    Timeout,
    /// Worker returned malformed JSON, mismatched request id, or `ok: false`.
    Protocol(&'static str),
}

impl WorkerRequestError {
    #[must_use]
    pub(crate) fn message(&self) -> &'static str {
        match self {
            Self::Transport(msg) | Self::Protocol(msg) => msg,
            Self::Timeout => "Speech engine timed out.",
        }
    }

    #[must_use]
    pub(crate) fn is_transport(&self) -> bool {
        matches!(self, Self::Transport(_))
    }
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UnixPeekState {
    Alive,
    ExitedUnreaped,
    AlreadyReaped,
    Error,
}

/// Peeks on Unix whether `pid` has exited WITHOUT reaping it (`WNOWAIT`), retrying `EINTR` so the
/// leader stays pinned in the kernel until its process group is terminated.
#[cfg(unix)]
pub(super) fn peek_exited_without_reap(pid: u32) -> UnixPeekState {
    let id = libc::id_t::from(pid);
    loop {
        // SAFETY: zeroed siginfo_t is valid for waitid; WNOWAIT inspects exit status without reaping.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                id,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if rc == 0 {
            return if info.si_signo != 0 {
                UnixPeekState::ExitedUnreaped
            } else {
                UnixPeekState::Alive
            };
        }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::ECHILD) => return UnixPeekState::AlreadyReaped,
            _ => return UnixPeekState::Error,
        }
    }
}

/// A live speech worker child process with a loaded model, ready to serve dictation turns.
pub(crate) struct WarmWorker {
    /// MUST stay first so `Drop` ends the process group before `child` drops/reaps.
    registration: WorkerRegistration,
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    key: WorkerKey,
    supports_streaming: bool,
}

impl WarmWorker {
    /// Spawns `program args...`, registers its process group, and loads `model_path` with
    /// `effective_acceleration`.
    #[allow(clippy::too_many_arguments)] // -- internal spawn helper grouping explicit config values
    pub(crate) async fn spawn_and_load(
        procs: &Arc<WorkerProcessRegistry>,
        program: &Path,
        args: &[OsString],
        model_path: &Path,
        requested_acceleration: &str,
        effective_acceleration: &str,
        load_timeout: Duration,
    ) -> Result<Self, &'static str> {
        let mut command = std::process::Command::new(program);
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        goat2_engine_api::process::scrub_host_runtime_env(&mut command);
        let mut command = tokio::process::Command::from(command);
        command.kill_on_drop(true);
        // Own process group on Unix (job object on Windows via ProcessTree): ending the worker ends
        // any native subprocesses it started too.
        #[cfg(unix)]
        command.process_group(0);
        let (mut child, tree) =
            goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut command, |cmd| {
                goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            })
            .map_err(|_| "Could not start speech engine.")?;
        let (group, not_recorded) = match goat2_engine_api::owned_groups::register_child(&child) {
            Ok(group) => (group, None),
            Err(err) => (None, Some(err)),
        };
        let registration = procs.register(WorkerProc {
            tree,
            #[cfg(unix)]
            pid: child.id(),
            _group: group,
        });
        if let Some(err) = not_recorded {
            tracing::warn!(error = %err, "speech engine stopped: process group not recorded");
            drop(registration);
            return Err("Could not start speech engine.");
        }
        let stdin = child
            .stdin
            .take()
            .ok_or("Speech engine input unavailable.")?;
        let stdout = child
            .stdout
            .take()
            .ok_or("Speech engine output unavailable.")?;
        let mut worker = Self {
            registration,
            child,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            next_id: 1,
            key: WorkerKey {
                model_path: model_path.to_path_buf(),
                requested_acceleration: requested_acceleration.to_owned(),
                effective_acceleration: effective_acceleration.to_owned(),
            },
            supports_streaming: false,
        };
        let reply = worker
            .request(
                json!({
                    "kind": "load",
                    "path": model_path,
                    "acceleration": effective_acceleration,
                }),
                load_timeout,
            )
            .await
            .map_err(|err| err.message())?;
        let supports_streaming = reply
            .get("supportsStreaming")
            .and_then(Value::as_bool)
            .ok_or("Invalid speech engine response.")?;
        worker.supports_streaming = supports_streaming;
        Ok(worker)
    }

    /// Returns `true` if the child process has not exited yet.
    ///
    /// On Unix, inspects exit state without reaping (`waitid(..., WNOWAIT)`) under `procs.live` so
    /// a crashed or indeterminate leader stays pinned while its process group (`killpg`) is
    /// terminated before reaping. Never falls through to bare `try_wait()` on Unix.
    pub(crate) fn is_alive(&mut self) -> bool {
        #[cfg(unix)]
        {
            let procs = Arc::clone(&self.registration.procs);
            let mut live = procs.live.lock().unwrap_or_else(|p| p.into_inner());
            let state = match self.child.id() {
                Some(pid) => peek_exited_without_reap(pid),
                None => UnixPeekState::AlreadyReaped,
            };
            self.apply_unix_peek_locked(&mut live, state)
        }
        #[cfg(not(unix))]
        {
            let procs = Arc::clone(&self.registration.procs);
            let mut live = procs.live.lock().unwrap_or_else(|p| p.into_inner());
            match self.child.try_wait() {
                Ok(None) => true,
                Ok(Some(_)) | Err(_) => {
                    if !self.registration.reaped {
                        self.registration.reaped = true;
                        if let Some(proc) = live.remove(&self.registration.id) {
                            proc.kill();
                        }
                    }
                    false
                }
            }
        }
    }

    #[cfg(unix)]
    #[cfg_attr(not(test), allow(dead_code))] // -- exercised directly by unit tests for injected waitid errors
    pub(super) fn apply_unix_peek(&mut self, state: UnixPeekState) -> bool {
        let procs = Arc::clone(&self.registration.procs);
        let mut live = procs.live.lock().unwrap_or_else(|p| p.into_inner());
        self.apply_unix_peek_locked(&mut live, state)
    }

    #[cfg(unix)]
    fn apply_unix_peek_locked(
        &mut self,
        live: &mut HashMap<u64, WorkerProc>,
        state: UnixPeekState,
    ) -> bool {
        match state {
            UnixPeekState::Alive => true,
            UnixPeekState::ExitedUnreaped | UnixPeekState::Error => {
                // Leader is still pinned unreaped: kill its entire Unix process group before
                // reaping so zero descendants can survive and no recycled PGID can be signaled.
                if !self.registration.reaped {
                    self.registration.reaped = true;
                    if let Some(proc) = live.remove(&self.registration.id) {
                        proc.kill();
                    }
                }
                let _ = self.child.start_kill();
                let _ = self.child.try_wait();
                false
            }
            UnixPeekState::AlreadyReaped => {
                if !self.registration.reaped {
                    self.registration.reaped = true;
                    if let Some(proc) = live.remove(&self.registration.id) {
                        proc.tree.close();
                    }
                }
                false
            }
        }
    }

    #[must_use]
    pub(crate) fn key(&self) -> &WorkerKey {
        &self.key
    }

    #[must_use]
    pub(crate) fn supports_streaming(&self) -> bool {
        self.supports_streaming
    }

    /// Sends one JSON-line request and reads one bounded JSON-line reply.
    pub(crate) async fn request(
        &mut self,
        mut request: Value,
        timeout: Duration,
    ) -> Result<Value, WorkerRequestError> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        request["id"] = json!(id);
        let mut bytes = serde_json::to_vec(&request)
            .map_err(|_| WorkerRequestError::Protocol("Could not encode speech request."))?;
        bytes.push(b'\n');
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(WorkerRequestError::Transport(
                "Speech engine input unavailable.",
            ));
        };
        tokio::time::timeout(timeout, async {
            stdin
                .write_all(&bytes)
                .await
                .map_err(|_| WorkerRequestError::Transport("Speech engine input failed."))?;
            stdin
                .flush()
                .await
                .map_err(|_| WorkerRequestError::Transport("Speech engine input failed."))?;
            let mut line = Vec::new();
            let n = (&mut self.stdout)
                .take(MAX_REPLY_BYTES + 1)
                .read_until(b'\n', &mut line)
                .await
                .map_err(|_| WorkerRequestError::Transport("Speech engine output failed."))?;
            if n == 0 {
                return Err(WorkerRequestError::Transport(
                    "Invalid speech engine response.",
                ));
            }
            if n as u64 > MAX_REPLY_BYTES || line.last() != Some(&b'\n') {
                return Err(WorkerRequestError::Protocol(
                    "Invalid speech engine response.",
                ));
            }
            let reply: Value = serde_json::from_slice(&line)
                .map_err(|_| WorkerRequestError::Protocol("Invalid speech engine response."))?;
            if reply.get("id").and_then(Value::as_u64) != Some(id)
                || reply.get("ok").and_then(Value::as_bool) != Some(true)
            {
                return Err(WorkerRequestError::Protocol(
                    "Speech engine request failed.",
                ));
            }
            Ok(reply)
        })
        .await
        .map_err(|_| WorkerRequestError::Timeout)?
    }

    /// Closes stdin so the worker frees its model and closes stdout, then terminates the owned
    /// process group / Windows job while the leader is still unreaped (ending any Unix descendants
    /// without any PGID-reuse race), and finally reaps the leader child.
    pub(crate) async fn graceful_shutdown(mut self, timeout: Duration) {
        drop(self.stdin.take());
        let mut drain = [0u8; 64];
        let _ = tokio::time::timeout(timeout, async {
            loop {
                match self.stdout.read(&mut drain).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        })
        .await;
        // Leader has NOT been reaped yet so its PID/PGID is still pinned by the OS: remove from
        // `procs.live` and kill its process group / Windows job before reaping.
        self.registration.kill_now();
        let _ = self.child.start_kill();
        let _ = tokio::time::timeout(POST_KILL_REAP_TIMEOUT, self.child.wait()).await;
    }
}
