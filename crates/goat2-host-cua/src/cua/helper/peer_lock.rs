//! The helper peer lock: which GOAT host may update the managed helper, and deferral to a live peer.

use super::*;

/// Subdirectory under `<root>` holding per-peer `.lock` files for live helper sessions (`DF-106`).
pub const HELPER_PEER_LOCKS_DIR: &str = "locks";

/// Clock skew margin when comparing lock-file mtimes against the most recent OS boot (`DF-106`).
pub(super) const PEER_LOCK_BOOT_TIME_SKEW_MS: u64 = 5_000;

/// Active peer process holding a lock on the managed helper directory (`DF-106`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperPeerLockHolder {
    pub lock_path: PathBuf,
    pub pid: Option<u32>,
    pub owner: Option<String>,
}

/// RAII guard for a cross-process peer lock file under `<root>/locks/<pid>-<uuid>.lock` (`DF-106`).
#[derive(Debug)]
pub struct HelperPeerLockGuard {
    pub(super) path: PathBuf,
    pub(super) released: bool,
}

impl HelperPeerLockGuard {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn release(&mut self) {
        if !self.released {
            self.released = true;
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Drop for HelperPeerLockGuard {
    fn drop(&mut self) {
        self.release();
    }
}

/// Returns whether `pid` is currently alive and owned by the current user (`DF-106`).
///
/// `<root>/locks` is `0700` per-user on Unix, so `EPERM` indicates a recycled PID owned by another
/// user (such as a root daemon after reboot) and returns `false`, matching GOAT 1's peer-lock rule.
pub fn default_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
            return false;
        };
        // SAFETY: `kill(pid, 0)` performs a liveness check without sending a signal.
        unsafe { libc::kill(raw_pid, 0) == 0 }
    }
    #[cfg(windows)]
    {
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const STILL_ACTIVE: u32 = 259;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn OpenProcess(
                dw_desired_access: u32,
                b_inherit_handle: i32,
                dw_process_id: u32,
            ) -> *mut std::ffi::c_void;
            fn GetExitCodeProcess(h_process: *mut std::ffi::c_void, lp_exit_code: *mut u32) -> i32;
            fn CloseHandle(h_object: *mut std::ffi::c_void) -> i32;
        }
        // SAFETY: read-only process status query; handle is always closed when non-null.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut code) != 0;
            let _ = CloseHandle(handle);
            ok && code == STILL_ACTIVE
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        true
    }
}

/// Best-effort epoch milliseconds of the most recent OS boot (used to prune pre-boot stale locks).
pub fn default_boot_time_ms() -> u64 {
    #[cfg(target_os = "macos")]
    {
        let mut mib = [libc::CTL_KERN, libc::KERN_BOOTTIME];
        let mut tv = libc::timeval {
            tv_sec: 0,
            tv_usec: 0,
        };
        let mut size = std::mem::size_of::<libc::timeval>();
        // SAFETY: reading kern.boottime into a properly sized `libc::timeval`.
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                2,
                (&mut tv as *mut libc::timeval).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 && tv.tv_sec > 0 {
            let secs = tv.tv_sec as u64;
            let micros = tv.tv_usec.max(0) as u64;
            return secs.saturating_mul(1000).saturating_add(micros / 1000);
        }
        0
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(stat) = std::fs::read_to_string("/proc/stat") {
            for line in stat.lines() {
                if let Some(rest) = line.strip_prefix("btime ")
                    && let Ok(secs) = rest.trim().parse::<u64>()
                {
                    return secs.saturating_mul(1000);
                }
            }
        }
        0
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        0
    }
}

pub(super) fn parse_peer_lock_payload(text: &str) -> Option<(u32, Option<String>)> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        let pid = trimmed.parse::<u32>().ok().filter(|&p| p > 0)?;
        return Some((pid, None));
    }
    let parsed: Value = serde_json::from_str(trimmed).ok()?;
    let obj = parsed.as_object()?;
    let pid_u64 = obj.get("pid")?.as_u64()?;
    let pid = u32::try_from(pid_u64).ok().filter(|&p| p > 0)?;
    let owner = obj
        .get("owner")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some((pid, owner))
}

/// Checks `<root>/locks/*.lock` for an active peer holding the installed helper bundle (`DF-106`).
///
/// Stale locks written before the current OS boot or whose PID is no longer alive are removed;
/// unreadable, symlinked, or malformed recent lock files fail safe (treated as active) so a live
/// peer session is never disrupted.
pub fn inspect_helper_peer_lock_with<F, B>(
    root: &Path,
    is_process_alive: F,
    boot_time_ms: B,
) -> Option<HelperPeerLockHolder>
where
    F: Fn(u32) -> bool,
    B: Fn() -> u64,
{
    let locks_dir = root.join(HELPER_PEER_LOCKS_DIR);
    let dir_meta = match std::fs::symlink_metadata(&locks_dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => {
            return Some(HelperPeerLockHolder {
                lock_path: locks_dir,
                pid: None,
                owner: None,
            });
        }
    };
    if !dir_meta.file_type().is_dir() {
        return Some(HelperPeerLockHolder {
            lock_path: locks_dir,
            pid: None,
            owner: None,
        });
    }
    let read_dir = match std::fs::read_dir(&locks_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => {
            return Some(HelperPeerLockHolder {
                lock_path: locks_dir,
                pid: None,
                owner: None,
            });
        }
    };
    let mut entries: Vec<String> = Vec::new();
    for item in read_dir {
        match item {
            Ok(entry) => {
                if let Some(name) = entry.file_name().to_str() {
                    entries.push(name.to_owned());
                }
            }
            Err(_) => {
                return Some(HelperPeerLockHolder {
                    lock_path: locks_dir,
                    pid: None,
                    owner: None,
                });
            }
        }
    }
    entries.sort();

    let boot_ms = boot_time_ms();
    let boot_cutoff_ms = boot_ms.saturating_sub(PEER_LOCK_BOOT_TIME_SKEW_MS);
    let mut active: Option<HelperPeerLockHolder> = None;

    for entry in entries {
        if entry.starts_with('.') || !entry.ends_with(".lock") {
            continue;
        }
        let lock_path = locks_dir.join(&entry);
        let meta = match std::fs::symlink_metadata(&lock_path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                active.get_or_insert(HelperPeerLockHolder {
                    lock_path,
                    pid: None,
                    owner: None,
                });
                continue;
            }
        };
        if !meta.file_type().is_file() {
            active.get_or_insert(HelperPeerLockHolder {
                lock_path,
                pid: None,
                owner: None,
            });
            continue;
        }
        if boot_cutoff_ms > 0
            && let Ok(modified) = meta.modified()
            && let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH)
        {
            let mtime_ms = dur.as_millis().min(u128::from(u64::MAX)) as u64;
            if mtime_ms < boot_cutoff_ms {
                let _ = std::fs::remove_file(&lock_path);
                continue;
            }
        }
        let content = match std::fs::read_to_string(&lock_path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                active.get_or_insert(HelperPeerLockHolder {
                    lock_path,
                    pid: None,
                    owner: None,
                });
                continue;
            }
        };
        let Some((pid, owner)) = parse_peer_lock_payload(&content) else {
            active.get_or_insert(HelperPeerLockHolder {
                lock_path,
                pid: None,
                owner: None,
            });
            continue;
        };
        if is_process_alive(pid) {
            active.get_or_insert(HelperPeerLockHolder {
                lock_path,
                pid: Some(pid),
                owner,
            });
        } else {
            let _ = std::fs::remove_file(&lock_path);
        }
    }

    active
}

/// Checks `<root>/locks/*.lock` using the live OS process-liveness and boot-time probes.
pub fn inspect_helper_peer_lock(root: &Path) -> Option<HelperPeerLockHolder> {
    inspect_helper_peer_lock_with(root, default_process_alive, default_boot_time_ms)
}

/// Acquires a cross-process peer lock under `<root>/locks/<pid>-<uuid>.lock` via atomic temp-file
/// rename so concurrent GOAT 2 instances defer helper swaps/rollbacks while this session is live.
pub fn acquire_helper_peer_lock(
    root: &Path,
    pid: Option<u32>,
    owner: Option<&str>,
) -> std::io::Result<HelperPeerLockGuard> {
    use std::io::Write;
    let pid = pid.unwrap_or_else(std::process::id);
    ensure_private_dir(root)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e))?;
    let locks_dir = root.join(HELPER_PEER_LOCKS_DIR);
    ensure_private_dir(&locks_dir)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e))?;

    let id = uuid::Uuid::new_v4().simple();
    let temp_path = locks_dir.join(format!(".tmp-{id}"));
    let lock_path = locks_dir.join(format!("{pid}-{id}.lock"));
    let payload = match owner.map(str::trim).filter(|s| !s.is_empty()) {
        Some(owner) => json!({ "pid": pid, "owner": owner }).to_string(),
        None => json!({ "pid": pid }).to_string(),
    };

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&temp_path)?;
        f.write_all(payload.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&temp_path, &lock_path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    res?;
    Ok(HelperPeerLockGuard {
        path: lock_path,
        released: false,
    })
}

pub(super) fn deferred_by_peer_note(app_name: &str, holder: &HelperPeerLockHolder) -> String {
    let mut details = Vec::new();
    if let Some(owner) = holder.owner.as_deref() {
        details.push(owner.to_owned());
    }
    if let Some(pid) = holder.pid {
        details.push(format!("pid {pid}"));
    }
    let who = if details.is_empty() {
        String::new()
    } else {
        format!(" ({})", details.join(", "))
    };
    format!("Deferred updating {app_name} because an active peer{who} holds its lock.")
}

pub(super) fn combine_optional_notes(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(x), Some(y)) => Some(format!("{x}; {y}")),
        (x, y) => x.or(y),
    }
}
