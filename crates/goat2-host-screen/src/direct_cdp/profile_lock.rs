//! Atomic PID/heartbeat profile lock and `DevToolsActivePort` TCP liveness probe.

use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Name of the atomic lockfile created inside a managed Chromium profile directory.
const LOCK_FILE_NAME: &str = ".goat2-cdp.lock";
/// Maximum atomic acquire retries when reclaiming a stale lockfile.
const MAX_ACQUIRE_ATTEMPTS: usize = 4;

/// Why acquiring a managed profile lock failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProfileLockError {
    AlreadyHeld { pid: u32 },
    Io(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LockPayload {
    pid: u32,
    started_at_ms: u64,
    heartbeat_ms: u64,
    nonce: String,
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn random_nonce() -> String {
    let mut rng = rand::rng();
    format!("{:016x}{:016x}", rng.next_u64(), rng.next_u64())
}

#[cfg(unix)]
fn pid_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let Ok(raw_pid) = i32::try_from(pid) else {
        return false;
    };
    // SAFETY: `kill(pid, 0)` performs a signal-0 existence check without delivering any signal.
    let rc = unsafe { libc::kill(raw_pid, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(unix))]
fn pid_is_alive(pid: u32) -> bool {
    pid != 0
}

fn read_lock_payload(path: &Path) -> Option<LockPayload> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<LockPayload>(&raw).ok()
}

/// Ownership-checked RAII profile lock created atomically via `O_EXCL` (`create_new(true)`).
#[derive(Debug)]
pub(crate) struct ProfileLock {
    path: PathBuf,
    pid: u32,
    started_at_ms: u64,
    nonce: String,
}

/// Grace window before an unparseable lockfile is treated as corrupt (guards against non-atomic writers).
const CORRUPT_LOCK_GRACE: Duration = Duration::from_secs(2);

/// Atomically publishes `bytes` to `path` by writing+fsyncing a unique sibling temp file and
/// linking it via `hard_link` (atomic `AlreadyExists` with complete contents on first visibility).
fn atomic_create_lockfile(profile_dir: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = profile_dir.join(format!("{LOCK_FILE_NAME}.tmp-{}", random_nonce()));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    drop(file);
    let link_res = std::fs::hard_link(&tmp, path);
    let _ = std::fs::remove_file(&tmp);
    link_res
}

fn lockfile_older_than(path: &Path, min_age: Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|mtime| mtime.elapsed().ok())
        .is_some_and(|age| age >= min_age)
}

impl ProfileLock {
    /// Atomically acquires `<profile_dir>/.goat2-cdp.lock`, reclaiming stale locks whose PID is
    /// dead or whose heartbeat has expired past `stale_after`.
    pub(crate) fn acquire(
        profile_dir: &Path,
        stale_after: Duration,
    ) -> Result<Self, ProfileLockError> {
        let path = profile_dir.join(LOCK_FILE_NAME);
        let pid = std::process::id();
        let stale_ms = u64::try_from(stale_after.as_millis()).unwrap_or(u64::MAX);

        for _ in 0..MAX_ACQUIRE_ATTEMPTS {
            let now = now_epoch_ms();
            let nonce = random_nonce();
            let payload = LockPayload {
                pid,
                started_at_ms: now,
                heartbeat_ms: now,
                nonce: nonce.clone(),
            };
            let serialized =
                serde_json::to_vec(&payload).map_err(|e| ProfileLockError::Io(e.to_string()))?;

            match atomic_create_lockfile(profile_dir, &path, &serialized) {
                Ok(()) => {
                    return Ok(Self {
                        path,
                        pid,
                        started_at_ms: now,
                        nonce,
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    let Some(existing) = read_lock_payload(&path) else {
                        if !lockfile_older_than(&path, CORRUPT_LOCK_GRACE) {
                            return Err(ProfileLockError::AlreadyHeld { pid: 0 });
                        }
                        let reclaim_tmp = profile_dir
                            .join(format!("{LOCK_FILE_NAME}.reclaim-{}", random_nonce()));
                        if std::fs::rename(&path, &reclaim_tmp).is_ok() {
                            let _ = std::fs::remove_file(&reclaim_tmp);
                        }
                        continue;
                    };
                    let heartbeat_expired = now.saturating_sub(existing.heartbeat_ms) > stale_ms;
                    let alive = pid_is_alive(existing.pid);
                    if alive && !heartbeat_expired {
                        return Err(ProfileLockError::AlreadyHeld { pid: existing.pid });
                    }
                    // Reclaim stale lock safely: move aside with a unique temp name before unlink
                    // so concurrent reclaimers race cleanly on atomic hard_link publication.
                    let reclaim_tmp =
                        profile_dir.join(format!("{LOCK_FILE_NAME}.reclaim-{}", random_nonce()));
                    if std::fs::rename(&path, &reclaim_tmp).is_ok() {
                        let _ = std::fs::remove_file(&reclaim_tmp);
                    }
                }
                Err(err) => return Err(ProfileLockError::Io(err.to_string())),
            }
        }
        Err(ProfileLockError::Io(
            "profile lock contention exceeded retry limit".to_owned(),
        ))
    }

    #[cfg(test)]
    pub(crate) fn lock_path(&self) -> &Path {
        &self.path
    }

    /// Updates the lock's heartbeat timestamp atomically if this guard still owns the lockfile.
    pub(crate) fn touch_heartbeat(&self) -> Result<(), ProfileLockError> {
        let Some(current) = read_lock_payload(&self.path) else {
            return Err(ProfileLockError::Io("lockfile missing".to_owned()));
        };
        if current.nonce != self.nonce {
            return Err(ProfileLockError::AlreadyHeld { pid: current.pid });
        }
        let payload = LockPayload {
            pid: self.pid,
            started_at_ms: self.started_at_ms,
            heartbeat_ms: now_epoch_ms(),
            nonce: self.nonce.clone(),
        };
        let bytes =
            serde_json::to_vec(&payload).map_err(|e| ProfileLockError::Io(e.to_string()))?;
        let Some(parent) = self.path.parent() else {
            return Err(ProfileLockError::Io(
                "lockfile has no parent dir".to_owned(),
            ));
        };
        let tmp = parent.join(format!("{LOCK_FILE_NAME}.hb-{}", random_nonce()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| ProfileLockError::Io(e.to_string()))?;
        if let Err(err) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            let _ = std::fs::remove_file(&tmp);
            return Err(ProfileLockError::Io(err.to_string()));
        }
        std::fs::rename(&tmp, &self.path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            ProfileLockError::Io(e.to_string())
        })
    }
}

impl Drop for ProfileLock {
    fn drop(&mut self) {
        if let Some(existing) = read_lock_payload(&self.path)
            && existing.nonce == self.nonce
        {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Parses Chromium's `DevToolsActivePort` file (`<port>\n<ws_path>`), validating a non-zero port
/// and a `/devtools/browser/...` path free of control characters and whitespace.
pub(crate) fn parse_devtools_active_port(content: &str) -> Option<(u16, String)> {
    let mut lines = content.lines();
    let port_line = lines.next()?.trim();
    let path_line = lines.next()?.trim();
    let port: u16 = port_line.parse().ok()?;
    if port == 0 {
        return None;
    }
    if !path_line.starts_with("/devtools/browser/")
        || path_line.len() <= "/devtools/browser/".len()
        || path_line.bytes().any(|b| b <= 0x20 || b == 0x7f)
    {
        return None;
    }
    Some((port, path_line.to_owned()))
}

/// Reads `<profile_dir>/DevToolsActivePort`, validates its loopback WebSocket path, and verifies
/// TCP liveness on `127.0.0.1:<port>` within `timeout` before returning the `ws://` URL.
pub(crate) async fn probe_devtools_active_port(
    profile_dir: &Path,
    timeout: Duration,
) -> Option<String> {
    let content = tokio::fs::read_to_string(profile_dir.join("DevToolsActivePort"))
        .await
        .ok()?;
    let (port, ws_path) = parse_devtools_active_port(&content)?;
    let connect = tokio::net::TcpStream::connect(("127.0.0.1", port));
    match tokio::time::timeout(timeout, connect).await {
        Ok(Ok(_stream)) => Some(format!("ws://127.0.0.1:{port}{ws_path}")),
        _ => None,
    }
}
