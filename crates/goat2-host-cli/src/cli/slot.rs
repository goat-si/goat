//! Bounded local slot runner for isolated workspace jobs (`goat2 slot run`).
//!
//! Acquires an exclusive slot lease under `<data_dir>/slots/<slot_id>.lock` using cross-platform
//! OS file locking (`std::fs::File::try_lock`) with owner metadata, prepares an isolated scratch
//! directory `<data_dir>/slots/work/<slot_id>`, executes the requested command with `GOAT_SLOT_ID`
//! and `GOAT_SLOT_DIR` injected, enforces a bounded timeout and SIGINT/SIGTERM cancellation with
//! clean child/process-group kill and reaping, captures bounded stdout/stderr without losing
//! partial bytes on drain timeout, scrubs secret values, and always releases the lease on drop.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use super::args::SlotRunArgs;
use super::client::scrub_text;
use super::{CliOutcome, EXIT_ERROR};

/// Exit code returned when interrupted by SIGINT (Ctrl-C).
pub const EXIT_SIGINT: i32 = 130;
/// Exit code returned when terminated by SIGTERM.
pub const EXIT_SIGTERM: i32 = 143;

/// Default pool size when `--max-slots` is not supplied.
pub const DEFAULT_MAX_SLOTS: u32 = 4;
/// Upper bound on `--max-slots`.
pub const MAX_SLOTS_LIMIT: u32 = 64;
/// Default job timeout in seconds.
pub const DEFAULT_TIMEOUT_SECS: u64 = 300;
/// Upper bound on `--timeout-secs` (24 hours).
pub const MAX_TIMEOUT_SECS: u64 = 86_400;
/// Default wait budget in seconds (`0` = fail immediately with `slot_busy`).
pub const DEFAULT_WAIT_SECS: u64 = 0;
/// Upper bound on `--wait-secs` (1 hour).
pub const MAX_WAIT_SECS: u64 = 3_600;
/// Maximum slot name length.
pub const MAX_SLOT_NAME_LEN: usize = 64;
/// Maximum bytes retained per output stream (`stdout` and `stderr`) to prevent OOM.
pub const MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// Maximum time to wait for stream reader tasks to drain after child termination.
const STREAM_DRAIN_WAIT: Duration = Duration::from_secs(2);
/// Initial polling backoff when `--wait-secs > 0`.
const WAIT_INITIAL_BACKOFF: Duration = Duration::from_millis(25);
/// Maximum polling backoff when `--wait-secs > 0`.
const WAIT_MAX_BACKOFF: Duration = Duration::from_millis(200);

/// Metadata stored inside `<data_dir>/slots/<slot_id>.lock`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SlotLockMetadata {
    pub pid: u32,
    pub acquired_at: String,
    pub slot: String,
}

/// Validates a `--slot` name against path traversal and unsafe path characters.
pub fn validate_slot_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_SLOT_NAME_LEN {
        return false;
    }
    if name.contains("..") || name.contains('/') || name.contains('\\') || name.contains('\0') {
        return false;
    }
    let bytes = name.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Validates an environment variable key for `--env KEY=VALUE`.
pub fn validate_env_key(key: &str) -> bool {
    if key.is_empty() || key.len() > 256 {
        return false;
    }
    let bytes = key.as_bytes();
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

/// Exclusive lease on one slot lockfile; releasing on [`Drop`] clears owner metadata and unlocks
/// the OS file handle without unlinking the file, avoiding unlink/recreate races across platforms.
pub struct SlotLease {
    slot_id: String,
    slot_dir: PathBuf,
    lock_path: PathBuf,
    lock_file: File,
}

impl SlotLease {
    /// Identifier of the acquired slot (e.g. `slot-0` or a validated `--slot` name).
    pub fn slot_id(&self) -> &str {
        &self.slot_id
    }

    /// Isolated scratch working directory for this slot (`<data_dir>/slots/work/<slot_id>`).
    pub fn slot_dir(&self) -> &Path {
        &self.slot_dir
    }

    /// Path of the lock file guarding this slot.
    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }
}

impl Drop for SlotLease {
    fn drop(&mut self) {
        // Clear owner metadata while still holding the OS lock, then unlock before the file
        // handle closes. Never unlink the lockfile so contenders always synchronize on the same
        // file inode and OS locks remain sound on every platform.
        let _ = self.lock_file.set_len(0);
        let _ = self.lock_file.flush();
        let _ = self.lock_file.unlock();
    }
}

enum AcquireAttempt {
    Acquired(SlotLease),
    Busy,
}

/// Attempts to acquire an exclusive slot lease (either a specific named slot or the first free
/// slot in `0..max_slots`), polling with bounded backoff up to `wait_timeout`.
pub async fn acquire_slot(
    data_dir: &Path,
    named_slot: Option<&str>,
    max_slots: u32,
    wait_timeout: Duration,
) -> Result<SlotLease, CliOutcome> {
    if let Some(name) = named_slot
        && !validate_slot_name(name)
    {
        return Err(CliOutcome::error(
            "invalid_slot_name",
            "invalid --slot name: must be 1-64 safe characters without path separators or '..'",
        ));
    }

    let slots_dir = data_dir.join("slots");
    ensure_private_dir(&slots_dir).map_err(|err| {
        CliOutcome::error(
            "slot_io_error",
            format!(
                "failed to prepare slots directory: {}",
                scrub_text(&err.to_string(), &[])
            ),
        )
    })?;
    let work_root = slots_dir.join("work");
    ensure_private_dir(&work_root).map_err(|err| {
        CliOutcome::error(
            "slot_io_error",
            format!(
                "failed to prepare slots work directory: {}",
                scrub_text(&err.to_string(), &[])
            ),
        )
    })?;

    let candidates: Vec<String> = match named_slot {
        Some(name) => vec![name.to_owned()],
        None => (0..max_slots).map(|idx| format!("slot-{idx}")).collect(),
    };

    let deadline = Instant::now() + wait_timeout;
    let mut backoff = WAIT_INITIAL_BACKOFF;

    loop {
        for slot_id in &candidates {
            match try_acquire_one(&slots_dir, &work_root, slot_id) {
                Ok(AcquireAttempt::Acquired(lease)) => return Ok(lease),
                Ok(AcquireAttempt::Busy) => continue,
                Err(err) => {
                    return Err(CliOutcome::error(
                        "slot_io_error",
                        format!(
                            "failed to acquire slot lock: {}",
                            scrub_text(&err.to_string(), &[])
                        ),
                    ));
                }
            }
        }

        let now = Instant::now();
        if wait_timeout.is_zero() || now >= deadline {
            let detail = match named_slot {
                Some(name) => format!("slot '{name}' is busy"),
                None => format!("all {max_slots} slots are busy"),
            };
            return Err(CliOutcome::error("slot_busy", detail));
        }

        let sleep_for = backoff.min(deadline.saturating_duration_since(now));
        tokio::time::sleep(sleep_for).await;
        backoff = (backoff * 2).min(WAIT_MAX_BACKOFF);
    }
}

fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    let existed = path.exists();
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    if !existed {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = existed;
    Ok(())
}

fn write_lock_metadata(file: &mut File, slot_id: &str) -> std::io::Result<()> {
    let meta = SlotLockMetadata {
        pid: std::process::id(),
        acquired_at: crate::util::now_rfc3339(),
        slot: slot_id.to_owned(),
    };
    let encoded = serde_json::to_vec(&meta)
        .map_err(|err| std::io::Error::other(format!("failed to encode lock metadata: {err}")))?;
    file.set_len(0)?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&encoded)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}

fn try_acquire_one(
    slots_dir: &Path,
    work_root: &Path,
    slot_id: &str,
) -> std::io::Result<AcquireAttempt> {
    let lock_path = slots_dir.join(format!("{slot_id}.lock"));
    let slot_dir = work_root.join(slot_id);

    let mut open_opts = OpenOptions::new();
    open_opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.mode(0o600);
    }

    let mut file = open_opts.open(&lock_path)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(AcquireAttempt::Busy),
        Err(TryLockError::Error(err)) => return Err(err),
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
    }

    // We now hold the exclusive OS lock on this lockfile. Inspect any leftover metadata from a
    // crashed previous owner for diagnostics, then overwrite it cleanly.
    let mut raw = String::new();
    let _ = file.read_to_string(&mut raw);
    if !raw.trim().is_empty()
        && let Ok(existing) = serde_json::from_str::<SlotLockMetadata>(&raw)
    {
        tracing::debug!(
            slot = %slot_id,
            stale_pid = existing.pid,
            "recovering unheld slot lockfile"
        );
    }

    write_lock_metadata(&mut file, slot_id)?;
    ensure_private_dir(&slot_dir)?;
    Ok(AcquireAttempt::Acquired(SlotLease {
        slot_id: slot_id.to_owned(),
        slot_dir,
        lock_path,
        lock_file: file,
    }))
}

/// Checks whether a PID appears alive on Unix (used by tests verifying child reaping).
#[cfg(all(test, unix))]
pub(crate) fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let Ok(raw_pid) = i32::try_from(pid) else {
            return false;
        };
        // SAFETY: `kill(pid, 0)` performs existence/permission check without sending a signal.
        let rc = unsafe { libc::kill(raw_pid, 0) };
        if rc == 0 {
            return true;
        }
        let err = std::io::Error::last_os_error();
        err.raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// Returns true when an environment variable name indicates a secret/credential.
fn is_secret_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    if upper.ends_with("_KEY") {
        return true;
    }
    const INDICATORS: [&str; 12] = [
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "API_KEY",
        "PRIVATE_KEY",
        "ACCESS_KEY",
        "AUTH",
        "CREDENTIAL",
        "COOKIE",
        "BEARER",
        "JWT",
    ];
    if INDICATORS.iter().any(|ind| upper.contains(ind)) {
        return true;
    }
    // Match PAT as a standalone name or underscore-delimited segment so benign keys like PATH,
    // PATTERN, or PATCH are not treated as secrets.
    upper == "PAT"
        || upper.starts_with("PAT_")
        || upper.ends_with("_PAT")
        || upper.contains("_PAT_")
}

/// Returns true when a value looks like an opaque secret token (>= 16 chars, no whitespace).
fn is_opaque_token_value(value: &str) -> bool {
    value.len() >= 16 && !value.chars().any(char::is_whitespace)
}

/// Collects only secret-like `--env` values for verbatim output scrubbing so short/benign values
/// like `DEBUG=1` or `NODE_ENV=production` do not corrupt normal output.
pub(crate) fn collect_secret_env_values(env: &[(String, String)]) -> Vec<String> {
    env.iter()
        .filter_map(|(key, value)| {
            let should_scrub =
                (is_secret_env_key(key) && value.len() >= 4) || is_opaque_token_value(value);
            should_scrub.then(|| value.clone())
        })
        .collect()
}

/// Executes `goat2 slot run` using the configured timeout and wait budget.
pub async fn execute(data_dir: &Path, args: &SlotRunArgs) -> CliOutcome {
    execute_with_options(
        data_dir,
        args,
        Duration::from_secs(args.timeout_secs),
        Duration::from_secs(args.wait_secs),
        None,
    )
    .await
}

/// Internal runner allowing tests to pass sub-second durations and a startup-signal path that is
/// awaited before arming the execution timeout deadline.
pub(crate) async fn execute_with_options(
    data_dir: &Path,
    args: &SlotRunArgs,
    timeout: Duration,
    wait_timeout: Duration,
    ready_signal_path: Option<&Path>,
) -> CliOutcome {
    let extra_secrets = collect_secret_env_values(&args.env);

    if args.command.is_empty() || args.command[0].is_empty() {
        return CliOutcome::error("invalid_arguments", "slot run requires a command");
    }

    let work_dir = match &args.dir {
        Some(dir) => match std::fs::metadata(dir) {
            Ok(meta) if meta.is_dir() => dir.clone(),
            Ok(_) => {
                return CliOutcome::error(
                    "invalid_dir",
                    format!(
                        "--dir path is not a directory: {}",
                        scrub_text(&dir.display().to_string(), &extra_secrets)
                    ),
                );
            }
            Err(_) => {
                return CliOutcome::error(
                    "invalid_dir",
                    format!(
                        "--dir path does not exist: {}",
                        scrub_text(&dir.display().to_string(), &extra_secrets)
                    ),
                );
            }
        },
        None => match std::env::current_dir() {
            Ok(cwd) => cwd,
            Err(err) => {
                return CliOutcome::error(
                    "invalid_dir",
                    format!(
                        "failed to resolve current directory: {}",
                        scrub_text(&err.to_string(), &extra_secrets)
                    ),
                );
            }
        },
    };

    let lease =
        match acquire_slot(data_dir, args.slot.as_deref(), args.max_slots, wait_timeout).await {
            Ok(lease) => lease,
            Err(outcome) => return outcome,
        };

    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let mut cmd = Command::new(&args.command[0]);
    cmd.no_console_window();
    cmd.args(&args.command[1..])
        .current_dir(&work_dir)
        .env("GOAT_SLOT_ID", lease.slot_id())
        .env("GOAT_SLOT_DIR", lease.slot_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    for (key, value) in &args.env {
        cmd.env(key, value);
    }

    #[cfg(unix)]
    cmd.process_group(0);

    let started = Instant::now();
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
    let mut child = match goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()) {
        Ok(child) => child,
        Err(err) => {
            return CliOutcome::error(
                "spawn_failed",
                format!(
                    "failed to spawn command: {}",
                    scrub_text(&err.to_string(), &extra_secrets)
                ),
            );
        }
    };

    let child_pid = child.id();
    let stdout_task = child
        .stdout
        .take()
        .map(|out| spawn_stream_reader(out, MAX_OUTPUT_BYTES));
    let stderr_task = child
        .stderr
        .take()
        .map(|err| spawn_stream_reader(err, MAX_OUTPUT_BYTES));

    // When a test supplies a readiness marker path, wait (bounded to 10s) for the child to prove
    // it has started before arming the execution timeout deadline.
    if let Some(ready_path) = ready_signal_path {
        let ready_deadline = Instant::now() + Duration::from_secs(10);
        while !ready_path.exists() && Instant::now() < ready_deadline {
            if let Ok(Some(_)) = child.try_wait() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    enum WaitOutcome {
        Exited(Option<i32>),
        TimedOut,
        Signaled(i32),
        WaitError(std::io::Error),
    }

    let sleep = tokio::time::sleep(timeout);
    tokio::pin!(sleep);

    let wait_outcome = tokio::select! {
        res = child.wait() => match res {
            Ok(status) => WaitOutcome::Exited(status.code()),
            Err(err) => WaitOutcome::WaitError(err),
        },
        () = &mut sleep => WaitOutcome::TimedOut,
        sig_exit = wait_termination_signal() => WaitOutcome::Signaled(sig_exit),
    };

    let (exit_code, timed_out, signaled_exit) = match wait_outcome {
        WaitOutcome::Exited(code) => {
            // Kill the entire process group right after child exit and BEFORE draining streams so
            // background descendants cannot leak or keep stdout/stderr pipes open.
            kill_process_group(child_pid);
            (code, false, None)
        }
        WaitOutcome::WaitError(err) => {
            terminate_and_reap(&mut child, child_pid).await;
            drop(lease);
            return CliOutcome::error(
                "wait_failed",
                format!(
                    "failed waiting for command: {}",
                    scrub_text(&err.to_string(), &extra_secrets)
                ),
            );
        }
        WaitOutcome::TimedOut => {
            terminate_and_reap(&mut child, child_pid).await;
            (None, true, None)
        }
        WaitOutcome::Signaled(sig_exit) => {
            terminate_and_reap(&mut child, child_pid).await;
            (Some(sig_exit), false, Some(sig_exit))
        }
    };

    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let stdout_cap = collect_stream(stdout_task).await;
    let stderr_cap = collect_stream(stderr_task).await;

    let stdout = scrub_text(&String::from_utf8_lossy(&stdout_cap.bytes), &extra_secrets);
    let stderr = scrub_text(&String::from_utf8_lossy(&stderr_cap.bytes), &extra_secrets);

    let slot_id = lease.slot_id().to_owned();
    let slot_dir = lease.slot_dir().display().to_string();
    drop(lease);

    let mut payload = json!({
        "slotId": slot_id,
        "slotDir": slot_dir,
        "exitCode": exit_code,
        "timedOut": timed_out,
        "durationMs": duration_ms,
        "stdout": stdout,
        "stderr": stderr,
    });
    if signaled_exit.is_some() {
        payload["interrupted"] = json!(true);
    }
    if stdout_cap.truncated {
        payload["stdoutTruncated"] = json!(true);
    }
    if stderr_cap.truncated {
        payload["stderrTruncated"] = json!(true);
    }

    if signaled_exit.is_none() && !timed_out && exit_code == Some(0) {
        CliOutcome::Applied(payload)
    } else {
        let propagated_exit = match (signaled_exit, timed_out, exit_code) {
            (Some(sig), _, _) => sig,
            (None, false, Some(code)) if code != 0 => code,
            _ => EXIT_ERROR,
        };
        CliOutcome::Exited {
            exit_code: propagated_exit,
            payload,
        }
    }
}

async fn wait_termination_signal() -> i32 {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            res = tokio::signal::ctrl_c() => {
                if res.is_ok() {
                    EXIT_SIGINT
                } else {
                    std::future::pending().await
                }
            }
            Some(()) = async {
                match sigterm.as_mut() {
                    Some(sig) => sig.recv().await,
                    None => std::future::pending().await,
                }
            } => EXIT_SIGTERM,
        }
    }
    #[cfg(not(unix))]
    {
        if tokio::signal::ctrl_c().await.is_ok() {
            EXIT_SIGINT
        } else {
            std::future::pending().await
        }
    }
}

fn kill_process_group(child_pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = child_pid
        && let Ok(raw_pid) = i32::try_from(pid)
    {
        // SAFETY: child was spawned in its own process group (`process_group(0)`), so killing
        // `-raw_pid` terminates the child and any subprocesses it spawned.
        unsafe {
            libc::kill(-raw_pid, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = child_pid;
}

async fn terminate_and_reap(child: &mut tokio::process::Child, child_pid: Option<u32>) {
    kill_process_group(child_pid);
    let _ = child.start_kill();
    let _ = child.kill().await;
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}

pub(crate) struct CapturedStream {
    pub(crate) bytes: Vec<u8>,
    pub(crate) truncated: bool,
}

type SharedCapture = Arc<Mutex<(Vec<u8>, bool)>>;

pub(crate) struct StreamCaptureTask {
    handle: tokio::task::JoinHandle<()>,
    shared: SharedCapture,
}

pub(crate) fn spawn_stream_reader<R: AsyncRead + Unpin + Send + 'static>(
    reader: R,
    cap: usize,
) -> StreamCaptureTask {
    let shared: SharedCapture = Arc::new(Mutex::new((Vec::new(), false)));
    let shared_clone = shared.clone();
    let handle = tokio::spawn(async move {
        read_bounded(reader, cap, shared_clone).await;
    });
    StreamCaptureTask { handle, shared }
}

async fn read_bounded<R: AsyncRead + Unpin>(mut reader: R, cap: usize, shared: SharedCapture) {
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
                let remaining = cap.saturating_sub(guard.0.len());
                if remaining > 0 {
                    let take = remaining.min(n);
                    guard.0.extend_from_slice(&buf[..take]);
                    if take < n {
                        guard.1 = true;
                    }
                } else {
                    guard.1 = true;
                }
            }
            Err(_) => break,
        }
    }
}

async fn collect_stream(task: Option<StreamCaptureTask>) -> CapturedStream {
    collect_stream_with_timeout(task, STREAM_DRAIN_WAIT).await
}

pub(crate) async fn collect_stream_with_timeout(
    task: Option<StreamCaptureTask>,
    drain_wait: Duration,
) -> CapturedStream {
    let Some(task) = task else {
        return CapturedStream {
            bytes: Vec::new(),
            truncated: false,
        };
    };
    let abort_handle = task.handle.abort_handle();
    let timed_out_or_failed = match tokio::time::timeout(drain_wait, task.handle).await {
        Ok(Ok(())) => false,
        Ok(Err(_)) | Err(_) => {
            abort_handle.abort();
            true
        }
    };
    let mut guard = task.shared.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::mem::take(&mut guard.0);
    let truncated = guard.1 || timed_out_or_failed;
    CapturedStream { bytes, truncated }
}
