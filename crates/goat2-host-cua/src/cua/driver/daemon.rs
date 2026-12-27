//! The embedded driver daemon: its private socket endpoint, metadata and the request/response exchange.

use super::*;

/// Grace window between graceful shutdown (`SIGTERM` on Unix; `shutdown` RPC + stdin liveness EOF
/// on Windows) and forceful process-tree termination (`SIGKILL` / `TerminateJobObject`).
pub(super) const SIGTERM_GRACE: Duration = Duration::from_millis(200);
/// Maximum time `CuaDriver::shutdown` waits for `rmcp`'s `client.cancel().await` on `McpStdio`
/// before escalating to process-group termination (prevents a hung `spawn_blocking` worker inside
/// `cua-driver` from stalling stdin EOF cleanup past `shutdown_driver_cancel_safe`'s budget).
pub(super) const MCP_CANCEL_GRACE: Duration = Duration::from_millis(500);

pub(super) const SIGTERM_POLL: Duration = Duration::from_millis(10);

/// Maximum time to wait for a newly spawned embedded daemon to pass its `metadata` handshake.
pub(super) const DAEMON_START_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(test)]
thread_local! {
    /// Test-only: a longer handshake limit for the calling test's thread (`#[tokio::test]` runs
    /// the driver start on that thread), so a slow fake driver under load is not cut off by it.
    static DAEMON_START_TIMEOUT_OVERRIDE: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

/// Test-only: overrides [DAEMON_START_TIMEOUT] for driver starts on the current thread until the
/// returned guard drops (also on panic), which restores the previous value. Its only callers are
/// Unix tests.
#[cfg(all(test, unix))]
#[must_use = "the override ends when the guard drops"]
pub(crate) fn override_daemon_start_timeout_for_current_thread(
    timeout: Duration,
) -> DaemonStartTimeoutGuard {
    let previous = DAEMON_START_TIMEOUT_OVERRIDE.with(|cell| cell.replace(Some(timeout)));
    DaemonStartTimeoutGuard { previous }
}

#[cfg(all(test, unix))]
pub(crate) struct DaemonStartTimeoutGuard {
    pub(super) previous: Option<Duration>,
}

#[cfg(all(test, unix))]
impl Drop for DaemonStartTimeoutGuard {
    fn drop(&mut self) {
        DAEMON_START_TIMEOUT_OVERRIDE.with(|cell| cell.set(self.previous));
    }
}

pub(super) fn daemon_start_timeout() -> Duration {
    #[cfg(test)]
    if let Some(timeout) = DAEMON_START_TIMEOUT_OVERRIDE.with(std::cell::Cell::get) {
        return timeout;
    }
    DAEMON_START_TIMEOUT
}

/// Bounded timeout for fast best-effort cursor/shutdown daemon RPCs.
pub(super) const DAEMON_CONTROL_TIMEOUT: Duration = Duration::from_millis(500);

/// Socket file name inside the verified `0700` Unix `state_dir`.
#[cfg(unix)]
pub(super) const DAEMON_SOCKET_FILE: &str = "cua-driver.sock";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DaemonObservationOrigin {
    Direct,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct DaemonRequest {
    pub(super) method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) args: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) observation_origin: Option<DaemonObservationOrigin>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct DaemonResponse {
    pub(super) ok: bool,
    #[serde(default)]
    pub(super) result: Option<Value>,
    #[serde(default)]
    pub(super) error: Option<String>,
    #[serde(default)]
    pub(super) exit_code: Option<i32>,
}

#[derive(Debug, serde::Deserialize)]
pub(super) struct DaemonMetadata {
    pub(super) driver_version: String,
    pub(super) embedded: bool,
    #[serde(default)]
    #[allow(dead_code)]
    pub(super) pid: u32,
    /// Optional answers the daemon offers (window_reads.rs). Released drivers leave the field out.
    #[serde(default)]
    pub(super) capabilities: Vec<String>,
}

#[cfg(unix)]
pub(super) fn verify_private_dir(dir: &Path) -> std::io::Result<()> {
    super::unix_socket_guard::create_and_verify_private_dir(dir)
}

#[cfg(unix)]
pub(super) fn remove_socket_if_socket(path: &Path) {
    use std::os::unix::fs::FileTypeExt as _;
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket()) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(unix)]
pub(super) const UNIX_SUN_PATH_LIMIT: usize = 104;

/// Computes and prepares a private Unix daemon socket path, falling back to `$XDG_RUNTIME_DIR`
/// (strictly verified `0700` owned by euid, never mutated), `$TMPDIR/goat2-cua-<uid>/` (`0700` +
/// `flock`), or `/tmp/goat2-cua-<uid>/` (`0700` + `flock`) when `<state_dir>/cua-driver.sock`
/// would exceed the 104-byte `sockaddr_un.sun_path` cap (`WL-208` / `G2-DSK-5` 1g).
#[cfg(unix)]
#[allow(dead_code)]
pub(crate) fn prepare_unix_daemon_endpoint_with_runtime(
    state_dir: &Path,
    xdg_runtime_dir: Option<&Path>,
) -> std::io::Result<String> {
    prepare_unix_daemon_endpoint_with_env(state_dir, xdg_runtime_dir, None)
}

/// Like [prepare_unix_daemon_endpoint_with_runtime], also accepting an explicit `tmpdir`
/// candidate (`$TMPDIR`) between `$XDG_RUNTIME_DIR` and `/tmp/goat2-cua-<uid>`.
#[cfg(unix)]
pub(crate) fn prepare_unix_daemon_endpoint_with_env(
    state_dir: &Path,
    xdg_runtime_dir: Option<&Path>,
    tmpdir: Option<&Path>,
) -> std::io::Result<String> {
    let (endpoint, _lock) =
        prepare_unix_daemon_endpoint_with_env_locked(state_dir, xdg_runtime_dir, tmpdir)?;
    Ok(endpoint)
}

/// Prepares the private Unix daemon socket path and returns any acquired fallback-directory
/// `flock` handle so the caller holds the lock across daemon spawn and socket binding.
#[cfg(unix)]
pub(super) fn prepare_unix_daemon_endpoint_with_env_locked(
    state_dir: &Path,
    xdg_runtime_dir: Option<&Path>,
    tmpdir: Option<&Path>,
) -> std::io::Result<(String, Option<super::unix_socket_guard::PrivateDirFlock>)> {
    use super::unix_socket_guard::{
        PrivateDirFlock, acquire_private_dir_flock_bounded, create_and_verify_private_dir,
        verify_ancestor_chain, verify_existing_private_dir,
    };
    use sha2::{Digest, Sha256};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::FileTypeExt as _;

    verify_private_dir(state_dir)?;
    let primary = state_dir.join(DAEMON_SOCKET_FILE);
    let mut dir_lock: Option<PrivateDirFlock> = None;
    let sock_path = if primary.as_os_str().as_bytes().len() < UNIX_SUN_PATH_LIMIT {
        primary
    } else {
        let digest = Sha256::digest(state_dir.as_os_str().as_bytes());
        let hash = format!(
            "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            digest[0], digest[1], digest[2], digest[3], digest[4], digest[5]
        );
        // 1) $XDG_RUNTIME_DIR: strictly verify existing 0700 + ancestor chain; NEVER mutate it.
        let runtime_candidate = xdg_runtime_dir
            .filter(|p| !p.as_os_str().is_empty())
            .and_then(|rt| {
                verify_existing_private_dir(rt).ok()?;
                let candidate = rt.join(format!("goat2-cua-{hash}.sock"));
                (candidate.as_os_str().as_bytes().len() < UNIX_SUN_PATH_LIMIT).then_some(candidate)
            });
        if let Some(candidate) = runtime_candidate {
            candidate
        } else {
            // SAFETY: geteuid has no preconditions and cannot fail.
            let uid = unsafe { libc::geteuid() };
            // 2) $TMPDIR (absolute, verified ancestor chain) -> <TMPDIR>/goat2-cua-<uid> (0700 + flock).
            let tmpdir_candidate = tmpdir
                .filter(|p| !p.as_os_str().is_empty() && p.is_absolute())
                .and_then(|tmp| {
                    let fallback_dir = tmp.join(format!("goat2-cua-{uid}"));
                    // Require `tmp` itself to already exist and pass the ancestor chain check.
                    verify_ancestor_chain(&fallback_dir).ok()?;
                    create_and_verify_private_dir(&fallback_dir).ok()?;
                    let candidate = fallback_dir.join(format!("s-{hash}.sock"));
                    if candidate.as_os_str().as_bytes().len() >= UNIX_SUN_PATH_LIMIT {
                        return None;
                    }
                    let lock = acquire_private_dir_flock_bounded(&fallback_dir).ok()?;
                    Some((candidate, lock))
                });
            if let Some((candidate, lock)) = tmpdir_candidate {
                dir_lock = Some(lock);
                candidate
            } else {
                // 3) /tmp/goat2-cua-<uid> (0700 + flock).
                let fallback_dir = PathBuf::from(format!("/tmp/goat2-cua-{uid}"));
                create_and_verify_private_dir(&fallback_dir)?;
                dir_lock = Some(acquire_private_dir_flock_bounded(&fallback_dir)?);
                let candidate = fallback_dir.join(format!("s-{hash}.sock"));
                if candidate.as_os_str().as_bytes().len() >= UNIX_SUN_PATH_LIMIT {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!(
                            "embedded daemon socket path exceeds Unix sun_path limit: {}",
                            candidate.display()
                        ),
                    ));
                }
                candidate
            }
        }
    };

    if !sock_path.starts_with(state_dir) {
        let shared = dir_lock.as_ref().and_then(|_| sock_path.parent());
        goat2_engine_api::vault_fence::hide_from_agents(shared.unwrap_or(&sock_path))?;
    }

    if let Ok(meta) = std::fs::symlink_metadata(&sock_path) {
        if meta.file_type().is_socket() {
            std::fs::remove_file(&sock_path)?;
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "refusing to overwrite non-socket at {}",
                    sock_path.display()
                ),
            ));
        }
    }
    let endpoint = sock_path.into_os_string().into_string().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "embedded daemon socket path is not valid UTF-8",
        )
    })?;
    Ok((endpoint, dir_lock))
}

#[cfg(unix)]
pub(super) type DirLock = super::unix_socket_guard::PrivateDirFlock;
#[cfg(not(unix))]
pub(super) type DirLock = std::fs::File;

/// Computes and prepares the private embedded daemon IPC endpoint for `state_dir`, returning any
/// held fallback-directory `flock` handle so the caller keeps it locked across daemon spawn and
/// socket binding.
pub(super) fn prepare_daemon_endpoint_locked(
    state_dir: &Path,
) -> std::io::Result<(String, Option<DirLock>)> {
    #[cfg(unix)]
    {
        let xdg_rt = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let tmpdir = std::env::var_os("TMPDIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        prepare_unix_daemon_endpoint_with_env_locked(
            state_dir,
            xdg_rt.as_deref(),
            tmpdir.as_deref(),
        )
    }
    #[cfg(windows)]
    {
        std::fs::create_dir_all(state_dir)?;
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        Ok((
            format!(
                r"\\.\pipe\cua-driver-host-{}-{}",
                std::process::id(),
                &nonce[..8]
            ),
            None,
        ))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = state_dir;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "embedded daemon transport is not supported on this platform",
        ))
    }
}

#[allow(dead_code)]
pub(super) fn prepare_daemon_endpoint(state_dir: &Path) -> std::io::Result<String> {
    prepare_daemon_endpoint_locked(state_dir).map(|(endpoint, _lock)| endpoint)
}

#[derive(Debug)]
pub(super) enum DaemonExchangeError {
    Transport(String),
    Protocol(String),
    TimedOut,
    Aborted,
}

pub(super) async fn daemon_exchange_raw(
    endpoint: &str,
    request: &DaemonRequest,
    deadline: tokio::time::Instant,
) -> Result<DaemonResponse, DaemonExchangeError> {
    daemon_exchange_raw_with_phase(endpoint, request, deadline, None).await
}

pub(super) async fn daemon_exchange_raw_with_phase(
    endpoint: &str,
    request: &DaemonRequest,
    deadline: tokio::time::Instant,
    connected_phase: Option<&StartupPhaseTracker>,
) -> Result<DaemonResponse, DaemonExchangeError> {
    use tokio::io::AsyncWriteExt as _;

    let payload = serde_json::to_string(request)
        .map_err(|e| DaemonExchangeError::Protocol(format!("serialize daemon request: {e}")))?
        + "\n";

    // Strict pre-delivery vs post-delivery boundary: connect retries (Windows ERROR_PIPE_BUSY)
    // occur strictly BEFORE any request bytes are written. Once bytes are written to the
    // socket/pipe, any read EOF/error/timeout returns immediately with ZERO auto-retry or
    // relaunch so side-effecting calls can never double-actuate.
    let exchange_fut = async {
        #[cfg(unix)]
        {
            let stream = tokio::net::UnixStream::connect(endpoint)
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("connect {endpoint}: {e}")))?;
            if let Some(tracker) = connected_phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let (read_half, mut write_half) = stream.into_split();
            write_half
                .write_all(payload.as_bytes())
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("write request: {e}")))?;
            write_half
                .flush()
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("flush request: {e}")))?;
            let mut reader = tokio::io::BufReader::new(read_half);
            let mut line = String::new();
            let n = reader
                .read_line(&mut line)
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("read response: {e}")))?;
            if n == 0 {
                return Err(DaemonExchangeError::Transport(
                    "daemon closed connection without response".into(),
                ));
            }
            serde_json::from_str::<DaemonResponse>(line.trim_end())
                .map_err(|e| DaemonExchangeError::Protocol(format!("parse daemon response: {e}")))
        }
        #[cfg(windows)]
        {
            const ERROR_PIPE_BUSY: i32 = 231;
            let pipe = loop {
                match tokio::net::windows::named_pipe::ClientOptions::new().open(endpoint) {
                    Ok(pipe) => break pipe,
                    Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                        if tokio::time::Instant::now() >= deadline {
                            return Err(DaemonExchangeError::TimedOut);
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    Err(e) => {
                        return Err(DaemonExchangeError::Transport(format!(
                            "connect {endpoint}: {e}"
                        )));
                    }
                }
            };
            if let Some(tracker) = connected_phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let mut pipe = tokio::io::BufReader::new(pipe);
            pipe.get_mut()
                .write_all(payload.as_bytes())
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("write request: {e}")))?;
            pipe.get_mut()
                .flush()
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("flush request: {e}")))?;
            let mut line = String::new();
            let n = pipe
                .read_line(&mut line)
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("read response: {e}")))?;
            if n == 0 {
                return Err(DaemonExchangeError::Transport(
                    "daemon closed connection without response".into(),
                ));
            }
            serde_json::from_str::<DaemonResponse>(line.trim_end())
                .map_err(|e| DaemonExchangeError::Protocol(format!("parse daemon response: {e}")))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (endpoint, payload, connected_phase);
            Err(DaemonExchangeError::Transport(
                "embedded daemon transport is unsupported on this platform".into(),
            ))
        }
    };

    tokio::time::timeout_at(deadline, exchange_fut)
        .await
        .map_err(|_| DaemonExchangeError::TimedOut)?
}

pub(super) async fn daemon_exchange_cancellable(
    endpoint: &str,
    request: &DaemonRequest,
    deadline: tokio::time::Instant,
    abort_rx: &mut tokio::sync::watch::Receiver<bool>,
    eof_rx: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<DaemonResponse, DaemonExchangeError> {
    if *abort_rx.borrow() {
        return Err(DaemonExchangeError::Aborted);
    }
    if *eof_rx.borrow() {
        return Err(DaemonExchangeError::Transport(
            "embedded daemon closed".into(),
        ));
    }
    tokio::select! {
        biased;
        _ = abort_rx.wait_for(|stopped| *stopped) => Err(DaemonExchangeError::Aborted),
        _ = eof_rx.wait_for(|closed| *closed) => Err(DaemonExchangeError::Transport(
            "embedded daemon closed".into(),
        )),
        res = daemon_exchange_raw(endpoint, request, deadline) => res,
    }
}

impl EmbeddedDaemonClient {
    /// Sends a control request on the control socket when the daemon has one, so a large read cannot hold it
    /// up. The data socket gets it only when the control socket was never reached: a request that may
    /// have been read is not sent twice.
    pub(super) async fn exchange_control(
        &self,
        request: &DaemonRequest,
        deadline: tokio::time::Instant,
        abort_rx: &mut tokio::sync::watch::Receiver<bool>,
        eof_rx: &mut tokio::sync::watch::Receiver<bool>,
    ) -> Result<DaemonResponse, DaemonExchangeError> {
        if self.reads.two_lane {
            let control = window_reads::control_endpoint(&self.endpoint);
            let unreached = format!("connect {control}: ");
            match daemon_exchange_cancellable(&control, request, deadline, abort_rx, eof_rx).await {
                Err(DaemonExchangeError::Transport(reason)) if reason.starts_with(&unreached) => {}
                answered => return answered,
            }
        }
        daemon_exchange_cancellable(&self.endpoint, request, deadline, abort_rx, eof_rx).await
    }
}

pub(super) async fn send_daemon_shutdown(endpoint: &str, timeout: Duration) {
    let req = DaemonRequest {
        method: "shutdown".into(),
        name: None,
        args: None,
        session_id: None,
        observation_origin: Some(DaemonObservationOrigin::Direct),
    };
    let _ = daemon_exchange_raw(endpoint, &req, tokio::time::Instant::now() + timeout).await;
}
