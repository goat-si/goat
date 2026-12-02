//! Bounded local slot runner for isolated workspace jobs (`goat2 slot run`).
//!
//! Acquires an exclusive slot lease under `<data_dir>/slots/<slot_id>.lock` (using kernel `flock`
//! on Unix plus owner metadata with stale-lock recovery), prepares an isolated scratch directory
//! `<data_dir>/slots/work/<slot_id>`, executes the requested command with `GOAT_SLOT_ID` and
//! `GOAT_SLOT_DIR` injected, enforces a bounded timeout with clean child/process-group kill and
//! reaping, captures bounded stdout/stderr, scrubs secret values, and always releases the lease
//! on drop.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use super::args::SlotRunArgs;
use super::client::scrub_text;
use super::{CliOutcome, EXIT_ERROR};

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

/// Exclusive lease on one slot lockfile; releasing on [`Drop`] removes the lockfile while still
/// holding the lock so contenders never observe an unlink race.
pub struct SlotLease {
    slot_id: String,
    slot_dir: PathBuf,
    lock_path: PathBuf,
    #[allow(dead_code)]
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
        // Remove the lockfile before `self.lock_file` is closed (releasing flock on Unix).
        // Contenders verifying inode identity after acquiring flock will retry cleanly if they
        // opened this inode right before unlink.
        let _ = std::fs::remove_file(&self.lock_path);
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

    // Bounded retries handle the narrow race where a previous owner unlinks the lockfile between
    // `create_new` seeing AlreadyExists and our `open` + `flock` + inode verification.
    for _ in 0..8 {
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut file) => {
                #[cfg(unix)]
                {
                    if !try_flock_exclusive(&file)? {
                        return Ok(AcquireAttempt::Busy);
                    }
                    use std::os::unix::fs::PermissionsExt;
                    let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
                }
                write_lock_metadata(&mut file, slot_id)?;
                ensure_private_dir(&slot_dir)?;
                return Ok(AcquireAttempt::Acquired(SlotLease {
                    slot_id: slot_id.to_owned(),
                    slot_dir,
                    lock_path,
                    lock_file: file,
                }));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                match recover_or_busy(&lock_path, &slot_dir, slot_id)? {
                    RecoverOutcome::Acquired(lease) => return Ok(AcquireAttempt::Acquired(lease)),
                    RecoverOutcome::Busy => return Ok(AcquireAttempt::Busy),
                    RecoverOutcome::Retry => continue,
                }
            }
            Err(err) => return Err(err),
        }
    }

    Ok(AcquireAttempt::Busy)
}

enum RecoverOutcome {
    Acquired(SlotLease),
    Busy,
    Retry,
}

fn recover_or_busy(
    lock_path: &Path,
    slot_dir: &Path,
    slot_id: &str,
) -> std::io::Result<RecoverOutcome> {
    let mut file = match OpenOptions::new().read(true).write(true).open(lock_path) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(RecoverOutcome::Retry),
        Err(err) => return Err(err),
    };

    #[cfg(unix)]
    {
        if !try_flock_exclusive(&file)? {
            return Ok(RecoverOutcome::Busy);
        }
        // Verify the locked fd still refers to the current path on disk (guards against unlink race).
        if !same_inode(&file, lock_path) {
            return Ok(RecoverOutcome::Retry);
        }
        // We hold the kernel exclusive flock on the current lockfile inode: no active slot runner
        // holds it. Inspect existing metadata for observability, then reclaim cleanly.
        let mut raw = String::new();
        let _ = file.read_to_string(&mut raw);
        if let Ok(existing) = serde_json::from_str::<SlotLockMetadata>(&raw) {
            let alive = is_pid_alive(existing.pid);
            tracing::debug!(
                slot = %slot_id,
                stale_pid = existing.pid,
                stale_pid_alive = alive,
                "recovering unheld slot lockfile"
            );
        }
        write_lock_metadata(&mut file, slot_id)?;
        ensure_private_dir(slot_dir)?;
        Ok(RecoverOutcome::Acquired(SlotLease {
            slot_id: slot_id.to_owned(),
            slot_dir: slot_dir.to_path_buf(),
            lock_path: lock_path.to_path_buf(),
            lock_file: file,
        }))
    }

    #[cfg(not(unix))]
    {
        let mut raw = String::new();
        let _ = file.read_to_string(&mut raw);
        let stale = match serde_json::from_str::<SlotLockMetadata>(&raw) {
            Ok(existing) => !is_pid_alive(existing.pid),
            Err(_) => true,
        };
        drop(file);
        if !stale {
            return Ok(RecoverOutcome::Busy);
        }
        let _ = std::fs::remove_file(lock_path);
        Ok(RecoverOutcome::Retry)
    }
}

#[cfg(unix)]
fn try_flock_exclusive(file: &File) -> std::io::Result<bool> {
    use std::os::unix::io::AsRawFd;
    // SAFETY: `file.as_raw_fd()` is an open file descriptor owned by `file`.
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        return Ok(true);
    }
    let err = std::io::Error::last_os_error();
    if err.kind() == std::io::ErrorKind::WouldBlock
        || err.raw_os_error() == Some(libc::EWOULDBLOCK)
        || err.raw_os_error() == Some(libc::EAGAIN)
    {
        return Ok(false);
    }
    Err(err)
}

#[cfg(unix)]
fn same_inode(file: &File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(fd_meta) = file.metadata() else {
        return false;
    };
    let Ok(path_meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    fd_meta.dev() == path_meta.dev() && fd_meta.ino() == path_meta.ino()
}

/// Checks whether a PID appears alive on the current OS (used for stale lock diagnostics/fallback).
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
    let extra_secrets: Vec<String> = args
        .env
        .iter()
        .map(|(_, value)| value.clone())
        .filter(|v| !v.is_empty())
        .collect();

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

    let mut cmd = Command::new(&args.command[0]);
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
    let mut child = match cmd.spawn() {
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
        .map(|out| tokio::spawn(read_bounded(out, MAX_OUTPUT_BYTES)));
    let stderr_task = child
        .stderr
        .take()
        .map(|err| tokio::spawn(read_bounded(err, MAX_OUTPUT_BYTES)));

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

    let (exit_code, timed_out) = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => (status.code(), false),
        Ok(Err(err)) => {
            terminate_and_reap(&mut child, child_pid).await;
            return CliOutcome::error(
                "wait_failed",
                format!(
                    "failed waiting for command: {}",
                    scrub_text(&err.to_string(), &extra_secrets)
                ),
            );
        }
        Err(_) => {
            terminate_and_reap(&mut child, child_pid).await;
            (None, true)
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
    if stdout_cap.truncated {
        payload["stdoutTruncated"] = json!(true);
    }
    if stderr_cap.truncated {
        payload["stderrTruncated"] = json!(true);
    }

    if !timed_out && exit_code == Some(0) {
        CliOutcome::Applied(payload)
    } else {
        let propagated_exit = match (timed_out, exit_code) {
            (false, Some(code)) if code != 0 => code,
            _ => EXIT_ERROR,
        };
        CliOutcome::Exited {
            exit_code: propagated_exit,
            payload,
        }
    }
}

async fn terminate_and_reap(child: &mut tokio::process::Child, child_pid: Option<u32>) {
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

    let _ = child.kill().await;
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}

struct CapturedStream {
    bytes: Vec<u8>,
    truncated: bool,
}

async fn read_bounded<R: AsyncRead + Unpin>(mut reader: R, cap: usize) -> CapturedStream {
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                let remaining = cap.saturating_sub(kept.len());
                if remaining > 0 {
                    let take = remaining.min(n);
                    kept.extend_from_slice(&buf[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    CapturedStream {
        bytes: kept,
        truncated,
    }
}

async fn collect_stream(task: Option<tokio::task::JoinHandle<CapturedStream>>) -> CapturedStream {
    let Some(task) = task else {
        return CapturedStream {
            bytes: Vec::new(),
            truncated: false,
        };
    };
    let abort_handle = task.abort_handle();
    match tokio::time::timeout(STREAM_DRAIN_WAIT, task).await {
        Ok(Ok(captured)) => captured,
        Ok(Err(_)) | Err(_) => {
            abort_handle.abort();
            CapturedStream {
                bytes: Vec::new(),
                truncated: true,
            }
        }
    }
}
