//! The macOS computer use helper lifecycle:
//! 1. Service mode protocol 1: hello handshake (`protocol == 1`, `bundleId`, `pid`) and
//!    `permissions` grant probes. Every helper GOAT 2 runs advertises GOAT 2's hello features
//!    ([GOAT2_HELPER_FEATURES]); an older generation is refused.
//! 2. Atomic update-and-rollback installer for GOAT 2's managed copy at
//!    `<dataDir>/computer-use-helper/GOAT Computer Use.app`, with active-restore on swap error
//!    and private-dir ownership checks, or the bundled helper in `Contents/Helpers/` in place.
//! 3. Zero legacy fallback: packaged macOS builds use only GOAT 2's own helper bundle and fail
//!    closed with an actionable diagnostic when it is missing or unusable.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{ComputerUseHelperSource, ComputerUseHelperSourceKnown};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::driver::{HelperApp, HelperHello};
use super::permissions::{
    BundleTrustMode, CodeSignatureInfo, GOAT_DEVELOPER_ID_TEAM, GatekeeperAssessment,
    GatekeeperPolicy, evaluate_goat_signature, is_valid_cdhash, mode_for_enclosing_app,
    required_goat_requirement,
};
#[cfg(any(target_os = "macos", test))]
use super::pin;

/// Protocol version spoken with `GOAT Computer Use.app` over stdio.
pub const HELPER_PROTOCOL_VERSION: u64 = 1;

/// Hello features every helper GOAT 2 runs must advertise (owner 2026-12-05: GOAT 2's own helper
/// first, an older helper generation is refused, never used as a fallback):
/// - `sessions`: agent sessions (GOAT 1's helper advertises it too: v1
///   `computer-use-helper/main.swift:888-889` @ `916b5ccc1b2`).
/// - `overlayAck`: fd-3 overlay acks carry `ok` (`OverlayHideSync.ackLine`); this is what tells
///   GOAT 2's helper from GOAT 1's, which acks with a bare `{"ack":n}` (v1 `Overlay.swift:401`).
///   That reads as an unconfirmed hide, so every screenshot failed with `cursor_hide_unconfirmed`.
///
/// A helper that advertises `frames` must also advertise `framesPrivacy`
/// ([missing_goat2_helper_features]).
pub const GOAT2_HELPER_FEATURES: &[&str] = &["sessions", "overlayAck"];

/// The string entries of a hello's `features` array (absent or malformed: none).
pub fn hello_features(hello: &Value) -> Vec<String> {
    hello
        .get("features")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The GOAT 2 helper features a hello lacks: [GOAT2_HELPER_FEATURES], plus `framesPrivacy` when it
/// advertises `frames` (frames without live title privacy came from an older generation).
pub fn missing_goat2_helper_features(features: &[String]) -> Vec<&'static str> {
    let has = |name: &str| features.iter().any(|f| f == name);
    let mut missing: Vec<&'static str> = GOAT2_HELPER_FEATURES
        .iter()
        .copied()
        .filter(|name| !has(name))
        .collect();
    if has("frames") && !has("framesPrivacy") {
        missing.push("framesPrivacy");
    }
    missing
}

/// Refuses a helper whose hello lacks GOAT 2's features, naming what is missing.
pub fn require_goat2_helper_features(hello: &HelperHello) -> Result<(), String> {
    let missing = missing_goat2_helper_features(&hello.features);
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the computer use helper {} is older than GOAT 2 needs (missing: {}); GOAT 2 uses its own GOAT Computer Use",
        hello.bundle_id,
        missing.join(", ")
    ))
}

/// Historical v1/early-v2 bundle directory name retired by `DF-703`; retained solely for
/// safe upgrade cleanup of stale copies under `<dataDir>/computer-use-helper/`.
pub const LEGACY_MANAGED_HELPER_APP_NAME: &str = "GOAT Computer Use.app";

/// Opt-in environment variable to force legacy managed-copy installation for packaged hosts.
/// By default (`DF-703`), valid Developer ID bundled helpers inside `Contents/Helpers/` run in
/// place (`HelperSource::Bundled`) without duplicating into `<dataDir>/computer-use-helper/`.
pub const FORCE_MANAGED_HELPER_COPY_ENV: &str = "GOAT2_CUA_MANAGED_HELPER_COPY";

/// Derives the managed helper `.app` directory name dynamically from `CFBundleDisplayName + ".app"`
/// (`DF-703`), falling back to the source bundle's filename and finally the channel display name.
pub fn helper_app_dir_name(display_name: Option<&str>, source: &Path, bundle_id: &str) -> String {
    if let Some(name) = display_name.and_then(super::permissions::sanitize_helper_app_dir_name) {
        return name;
    }
    if let Some(file_name) = source
        .file_name()
        .and_then(OsStr::to_str)
        .filter(|name| name.ends_with(".app"))
        .and_then(super::permissions::sanitize_helper_app_dir_name)
    {
        return file_name;
    }
    format!("{}.app", super::driver::helper_display_name(bundle_id))
}

/// Safe upgrade cleanup hook (`DF-703`): removes stale legacy `<root>/GOAT Computer Use.app`
/// and obsolete `generations/` entries containing legacy copies when no helper process or peer
/// lock holds `<root>`. Refuses symlinked roots/directories, never removes sibling files or
/// current-format bundles inside a generation directory, and never creates `<root>`.
pub fn cleanup_legacy_managed_helper(root: &Path, busy: bool, ops: &dyn InstallerOps) -> bool {
    if !is_real_directory(root) || busy || ops.is_busy() {
        return false;
    }
    if inspect_helper_peer_lock_with(root, |pid| ops.is_process_alive(pid), || ops.boot_time_ms())
        .is_some()
    {
        return false;
    }
    let mut cleaned = false;
    let legacy_active = root.join(LEGACY_MANAGED_HELPER_APP_NAME);
    if let Ok(meta) = std::fs::symlink_metadata(&legacy_active) {
        let removed = if !meta.file_type().is_symlink() && meta.file_type().is_dir() {
            std::fs::remove_dir_all(&legacy_active).is_ok()
        } else {
            std::fs::remove_file(&legacy_active).is_ok()
        };
        if removed {
            cleaned = true;
        }
    }
    let generations = root.join("generations");
    if is_real_directory(&generations)
        && let Ok(entries) = std::fs::read_dir(&generations)
    {
        let mut remaining = 0usize;
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                remaining += 1;
                continue;
            };
            if !ft.is_dir() || ft.is_symlink() {
                remaining += 1;
                continue;
            }
            let path = entry.path();
            let legacy_gen = path.join(LEGACY_MANAGED_HELPER_APP_NAME);
            let mut removed_legacy = false;
            if let Ok(meta) = std::fs::symlink_metadata(&legacy_gen) {
                let removed = if !meta.file_type().is_symlink() && meta.file_type().is_dir() {
                    std::fs::remove_dir_all(&legacy_gen).is_ok()
                } else {
                    std::fs::remove_file(&legacy_gen).is_ok()
                };
                if removed {
                    cleaned = true;
                    removed_legacy = true;
                }
            }
            // Only remove the generation directory itself when it is now completely empty so
            // sibling files or current-format bundles are always preserved.
            if !removed_legacy || std::fs::remove_dir(&path).is_err() {
                remaining += 1;
            }
        }
        if remaining == 0 && std::fs::remove_dir(&generations).is_ok() {
            cleaned = true;
        }
    }
    cleaned
}

fn force_managed_helper_copy_from_env() -> bool {
    std::env::var(FORCE_MANAGED_HELPER_COPY_ENV)
        .ok()
        .is_some_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
}

/// Subdirectory under the host's data dir holding GOAT 2's managed helper and rollback generations.
pub const MANAGED_HELPER_DIR: &str = "computer-use-helper";

/// Subdirectory under `<root>` holding per-peer `.lock` files for live helper sessions (`DF-106`).
pub const HELPER_PEER_LOCKS_DIR: &str = "locks";

/// Clock skew margin when comparing lock-file mtimes against the most recent OS boot (`DF-106`).
const PEER_LOCK_BOOT_TIME_SKEW_MS: u64 = 5_000;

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
    path: PathBuf,
    released: bool,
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

fn parse_peer_lock_payload(text: &str) -> Option<(u32, Option<String>)> {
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

fn deferred_by_peer_note(app_name: &str, holder: &HelperPeerLockHolder) -> String {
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

fn combine_optional_notes(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(x), Some(y)) => Some(format!("{x}; {y}")),
        (x, y) => x.or(y),
    }
}

pub const HELPER_VERSION_FLOOR_FILE: &str = "version-floor.json";
pub const ALLOW_HELPER_DOWNGRADE_ENV: &str = "GOAT2_CUA_ALLOW_HELPER_DOWNGRADE";

fn version_parts(v: &str) -> Option<([u64; 3], Vec<&str>)> {
    let (core, pre) = v.split_once('-').map_or((v, None), |(a, b)| (a, Some(b)));
    let mut nums = core.split('.');
    let parse = |n: &str| -> Option<u64> {
        if n.is_empty()
            || !n.bytes().all(|b| b.is_ascii_digit())
            || (n.len() > 1 && n.starts_with('0'))
        {
            None
        } else {
            n.parse().ok()
        }
    };
    let core = [
        parse(nums.next()?)?,
        parse(nums.next()?)?,
        parse(nums.next()?)?,
    ];
    if nums.next().is_some() {
        return None;
    }
    let pre = match pre {
        None => Vec::new(),
        Some(p) => {
            let ids: Vec<_> = p.split('.').collect();
            if ids.iter().any(|id| {
                id.is_empty()
                    || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    || (id.bytes().all(|b| b.is_ascii_digit())
                        && id.len() > 1
                        && id.starts_with('0'))
            }) {
                return None;
            }
            ids
        }
    };
    Some((core, pre))
}
pub fn compare_helper_versions(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    let (ac, ap) = version_parts(a)?;
    let (bc, bp) = version_parts(b)?;
    let core = ac.cmp(&bc);
    if core != Ordering::Equal {
        return Some(core);
    }
    if ap.is_empty() || bp.is_empty() {
        return Some(ap.is_empty().cmp(&bp.is_empty()));
    }
    for (x, y) in ap.iter().zip(&bp) {
        let xn = x.bytes().all(|b| b.is_ascii_digit());
        let yn = y.bytes().all(|b| b.is_ascii_digit());
        let order = match (xn, yn) {
            (true, true) => x.len().cmp(&y.len()).then_with(|| x.cmp(y)),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            _ => x.cmp(y),
        };
        if order != Ordering::Equal {
            return Some(order);
        }
    }
    Some(ap.len().cmp(&bp.len()))
}
pub fn read_version_floor(root: &Path) -> Option<String> {
    use std::io::Read;
    let path = root.join(HELPER_VERSION_FLOOR_FILE);
    if !std::fs::symlink_metadata(&path).ok()?.file_type().is_file() {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path).ok()?;
    let mut data = String::new();
    file.by_ref().take(4096).read_to_string(&mut data).ok()?;
    let value: serde_json::Value = serde_json::from_str(&data).ok()?;
    let version = value.get("minVersion")?.as_str()?;
    version_parts(version)?;
    Some(version.to_owned())
}
pub fn write_version_floor(root: &Path, version: &str) -> Result<(), String> {
    use std::io::Write;
    if version_parts(version).is_none() {
        return Err("invalid helper version".into());
    }
    if !is_real_directory(root) {
        return Err("helper root is not a real directory".into());
    }
    // Serialize readers/writers that advance the floor, so concurrent installers cannot lower it.
    let mut lock_options = std::fs::OpenOptions::new();
    lock_options.write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        lock_options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = lock_options
        .open(root.join(".version-floor.lock"))
        .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    let destination = root.join(HELPER_VERSION_FLOOR_FILE);
    if let Ok(meta) = std::fs::symlink_metadata(&destination) {
        if !meta.file_type().is_file() {
            return Err("version floor is not a regular file".into());
        }
        let existing = read_version_floor(root).ok_or("invalid existing version floor")?;
        if compare_helper_versions(version, &existing) != Some(std::cmp::Ordering::Greater) {
            return Ok(());
        }
    }
    let temp = root.join(format!(
        ".version-floor-{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let result = (|| -> Result<(), String> {
        let mut f = options.open(&temp).map_err(|e| e.to_string())?;
        write!(f, "{}", json!({"minVersion": version})).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        std::fs::rename(&temp, &destination).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    drop(lock);
    result
}

/// Where the active macOS computer use helper `.app` came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperSource {
    /// GOAT 2's managed copy installed at `<dataDir>/computer-use-helper/GOAT Computer Use.app`.
    Installed,
    /// Bundled helper inside GOAT 2's app bundle (`Contents/Helpers/`), or `GOAT2_CUA_HELPER`.
    Bundled,
}

impl HelperSource {
    pub fn to_contract(self) -> ComputerUseHelperSource {
        match self {
            Self::Installed => {
                ComputerUseHelperSource::from(ComputerUseHelperSourceKnown::Installed)
            }
            Self::Bundled => ComputerUseHelperSource::from(ComputerUseHelperSourceKnown::Bundled),
        }
    }
}

/// The helper's own macOS privacy grants and grant-read diagnostics.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HelperGrants {
    pub accessibility: bool,
    pub screen_recording: bool,
    pub input_monitoring: Option<bool>,
    pub settled: Option<bool>,
    pub waited_ms: Option<u64>,
    pub accessibility_reads: Option<u32>,
    pub screen_recording_reads: Option<u32>,
    pub stderr_diagnostics: Option<String>,
}

impl HelperGrants {
    pub fn complete(&self) -> bool {
        self.accessibility && self.screen_recording
    }
}

/// Outcome of probing a helper's protocol 1 greeting or permissions query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperProbeError {
    Spawn(String),
    Timeout { stderr: Option<String> },
    Closed { stderr: Option<String> },
    Refused { reason: String, message: String },
    InvalidHello(String),
    InvalidReply(String),
}

impl HelperProbeError {
    fn with_stderr(self, stderr: Option<String>) -> Self {
        let Some(diag) = stderr.filter(|s| !s.is_empty()) else {
            return self;
        };
        match self {
            Self::Timeout { .. } => Self::Timeout { stderr: Some(diag) },
            Self::Closed { .. } => Self::Closed { stderr: Some(diag) },
            Self::InvalidHello(why) => Self::InvalidHello(format!("{why} (stderr: {diag})")),
            Self::InvalidReply(why) => Self::InvalidReply(format!("{why} (stderr: {diag})")),
            other => other,
        }
    }
}

impl std::fmt::Display for HelperProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(e) => write!(f, "helper failed to start: {e}"),
            Self::Timeout { stderr: Some(s) } => {
                write!(f, "helper did not answer in time (stderr: {s})")
            }
            Self::Timeout { stderr: None } => write!(f, "helper did not answer in time"),
            Self::Closed { stderr: Some(s) } => {
                write!(f, "helper exited before answering (stderr: {s})")
            }
            Self::Closed { stderr: None } => write!(f, "helper exited before answering"),
            Self::Refused { reason, message } => {
                write!(f, "helper refused parent ({reason}): {message}")
            }
            Self::InvalidHello(why) => write!(f, "invalid helper greeting: {why}"),
            Self::InvalidReply(why) => write!(f, "invalid helper permissions reply: {why}"),
        }
    }
}

/// Maximum bounded helper stderr diagnostics captured per probe.
const MAX_STDERR_BYTES: usize = 4096;
const MAX_STDERR_LINES: usize = 32;

/// Drains a helper child's stderr into a bounded single-line sanitized diagnostic string so the
/// pipe never fills and stderr grant-read diagnostics are never silently discarded.
pub fn spawn_stderr_drain(
    stderr: Option<tokio::process::ChildStderr>,
) -> tokio::task::JoinHandle<Option<String>> {
    tokio::spawn(async move {
        let stderr = stderr?;
        let mut reader = BufReader::new(stderr);
        let mut out = String::new();
        let mut lines = 0usize;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    lines += 1;
                    if lines > MAX_STDERR_LINES || out.len() >= MAX_STDERR_BYTES {
                        continue;
                    }
                    let line = String::from_utf8_lossy(&buf);
                    let cleaned: String = line
                        .chars()
                        .map(|c| {
                            if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
                                ' '
                            } else {
                                c
                            }
                        })
                        .collect();
                    let trimmed = cleaned.trim();
                    if !trimmed.is_empty() {
                        tracing::debug!(
                            target: "goat2_host::cua::helper",
                            "helper stderr: {trimmed}"
                        );
                        if !out.is_empty() {
                            out.push_str(" | ");
                        }
                        let remaining = MAX_STDERR_BYTES.saturating_sub(out.len());
                        out.extend(trimmed.chars().take(remaining));
                    }
                }
            }
        }
        (!out.is_empty()).then_some(out)
    })
}

pub async fn finish_stderr_drain(task: tokio::task::JoinHandle<Option<String>>) -> Option<String> {
    match tokio::time::timeout(Duration::from_millis(200), task).await {
        Ok(Ok(diag)) => diag,
        _ => None,
    }
}

/// One answer line is at most this long.
const MAX_LINE: usize = 1 << 20;

/// Timeout for helper greeting / grant probes during discovery and installation.
const PROBE_DEADLINE: Duration = Duration::from_secs(10);

/// Timeout for copying a helper bundle with `ditto`.
#[cfg(target_os = "macos")]
const COPY_TIMEOUT: Duration = Duration::from_secs(60);

/// Timeout for reading `cua-driver --version`.
#[cfg(target_os = "macos")]
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

pub fn helper_command(executable: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(executable);
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
    command
        .env_clear()
        .envs(std::env::vars().filter(|(k, _)| {
            [
                "PATH",
                "HOME",
                "USER",
                "LOGNAME",
                "SHELL",
                "TMPDIR",
                "LANG",
                "GOAT2_CUA_PRIVATE_MODE",
            ]
            .contains(&k.as_str())
        }))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Its own process group, terminated with this read. Unix only.
    #[cfg(unix)]
    command.process_group(0);
    command
}

/// Parses a protocol 1 greeting line or a helper refusal line.
fn parse_greeting_line(
    line: &str,
    expected_bundle_id: &str,
) -> Result<HelperHello, HelperProbeError> {
    if line.len() > MAX_LINE {
        return Err(HelperProbeError::InvalidHello(
            "hello line exceeds limit".into(),
        ));
    }
    let value: Value = serde_json::from_str(line)
        .map_err(|_| HelperProbeError::InvalidHello("non-JSON greeting".into()))?;
    match value.get("type").and_then(Value::as_str) {
        Some("refused") => {
            let reason = value
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("refused")
                .to_owned();
            let message = value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the helper refused this host")
                .to_owned();
            Err(HelperProbeError::Refused { reason, message })
        }
        Some("hello") => {
            let protocol = value.get("protocol").and_then(Value::as_u64);
            if protocol != Some(HELPER_PROTOCOL_VERSION) {
                return Err(HelperProbeError::InvalidHello(format!(
                    "expected protocol {HELPER_PROTOCOL_VERSION}, got {protocol:?}"
                )));
            }
            let pid = value
                .get("pid")
                .and_then(Value::as_u64)
                .and_then(|p| u32::try_from(p).ok())
                .ok_or_else(|| HelperProbeError::InvalidHello("missing or invalid pid".into()))?;
            let bundle_id = value
                .get("bundleId")
                .and_then(Value::as_str)
                .ok_or_else(|| HelperProbeError::InvalidHello("missing bundleId".into()))?;
            if bundle_id != expected_bundle_id {
                return Err(HelperProbeError::InvalidHello(format!(
                    "expected bundleId {expected_bundle_id}, got {bundle_id}"
                )));
            }
            Ok(HelperHello {
                pid,
                bundle_id: bundle_id.to_owned(),
                features: hello_features(&value),
            })
        }
        other => Err(HelperProbeError::InvalidHello(format!(
            "unexpected greeting type {other:?}"
        ))),
    }
}

/// Start a helper executable in service mode (no `--mcp`), verify its protocol 1 greeting
/// (`type == "hello"`, `protocol == 1`, `bundleId == expected_bundle_id`), and close it cleanly.
pub async fn probe_hello(
    executable: &Path,
    expected_bundle_id: &str,
    deadline: tokio::time::Instant,
) -> Result<HelperHello, HelperProbeError> {
    let mut command = helper_command(executable);
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
        .map_err(|e| HelperProbeError::Spawn(e.to_string()))?;
    let _group = child.id().map(super::driver::ProcessGroup);
    let stdin = child.stdin.take();
    let stderr_task = spawn_stderr_drain(child.stderr.take());
    let Some(stdout) = child.stdout.take() else {
        drop(stdin);
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        let stderr = finish_stderr_drain(stderr_task).await;
        return Err(HelperProbeError::Closed { stderr });
    };
    let mut lines = BufReader::new(stdout).lines();
    let result = match tokio::time::timeout_at(deadline, lines.next_line()).await {
        Err(_) => Err(HelperProbeError::Timeout { stderr: None }),
        Ok(Err(_)) | Ok(Ok(None)) => Err(HelperProbeError::Closed { stderr: None }),
        Ok(Ok(Some(line))) => parse_greeting_line(&line, expected_bundle_id),
    };
    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    let stderr = finish_stderr_drain(stderr_task).await;
    match result {
        Ok(hello) => Ok(hello),
        Err(err) => {
            let enriched = err.with_stderr(stderr);
            tracing::warn!(
                target: "goat2_host::cua::helper",
                "helper hello probe failed for {expected_bundle_id}: {enriched}"
            );
            Err(enriched)
        }
    }
}

/// Ask a fresh helper for its grants in a single pass (`settle: false`); with `prompt`, macOS
/// shows its prompts for the missing ones first. Returns a typed [HelperProbeError] when the
/// helper does not start, times out, closes early, refuses the host, or answers an unreadable
/// payload, keeping helper failures strictly distinct from missing grants.
pub async fn probe_grants(
    app: &HelperApp,
    prompt: bool,
    deadline: tokio::time::Instant,
) -> Result<HelperGrants, HelperProbeError> {
    probe_grants_with_settle(app, prompt, false, deadline).await
}

/// Like [probe_grants], allowing callers to explicitly choose whether the helper runs its
/// multi-read grant-settling loop (`settle: true`) or answers single-pass (`settle: false`).
pub async fn probe_grants_with_settle(
    app: &HelperApp,
    prompt: bool,
    settle: bool,
    deadline: tokio::time::Instant,
) -> Result<HelperGrants, HelperProbeError> {
    let mut command = helper_command(&app.executable);
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
    let mut child =
        goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()).map_err(|e| {
            tracing::warn!(target: "goat2_host::cua::helper", "helper start: {e}");
            HelperProbeError::Spawn(e.to_string())
        })?;
    let _group = child.id().map(super::driver::ProcessGroup);
    let stderr_task = spawn_stderr_drain(child.stderr.take());
    let Some(mut stdin) = child.stdin.take() else {
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        let stderr = finish_stderr_drain(stderr_task).await;
        return Err(HelperProbeError::Closed { stderr });
    };
    let Some(stdout) = child.stdout.take() else {
        drop(stdin);
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        let stderr = finish_stderr_drain(stderr_task).await;
        return Err(HelperProbeError::Closed { stderr });
    };
    let mut lines = BufReader::new(stdout).lines();
    let answer = match tokio::time::timeout_at(deadline, async {
        let first = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) | Err(_) => return Err(HelperProbeError::Closed { stderr: None }),
        };
        // An older helper generation never gets the permissions request (with `prompt` it would
        // put up macOS prompts for a helper GOAT 2 refuses to run).
        parse_greeting_line(&first, &app.bundle_id)
            .and_then(|hello| {
                require_goat2_helper_features(&hello).map_err(HelperProbeError::InvalidHello)
            })
            .inspect_err(|err| {
                tracing::warn!(
                    target: "goat2_host::cua::helper",
                    "helper greeting failed for {}: {err}",
                    app.bundle_id
                );
            })?;
        let request = json!({
            "id": "grants",
            "method": "permissions",
            "params": {"prompt": prompt, "settle": settle}
        });
        stdin
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(|_| HelperProbeError::Closed { stderr: None })?;
        stdin
            .flush()
            .await
            .map_err(|_| HelperProbeError::Closed { stderr: None })?;
        loop {
            let line = match lines.next_line().await {
                Ok(Some(line)) => line,
                Ok(None) | Err(_) => return Err(HelperProbeError::Closed { stderr: None }),
            };
            if line.len() > MAX_LINE {
                return Err(HelperProbeError::InvalidReply(
                    "reply line exceeds limit".into(),
                ));
            }
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value.get("id").and_then(Value::as_str) != Some("grants") {
                continue;
            }
            let Some(result) = value.get("result") else {
                return Err(HelperProbeError::InvalidReply(
                    "missing result object".into(),
                ));
            };
            let Some(accessibility) = result.get("accessibility").and_then(Value::as_bool) else {
                return Err(HelperProbeError::InvalidReply(
                    "missing accessibility flag".into(),
                ));
            };
            let Some(screen_recording) = result.get("screenRecording").and_then(Value::as_bool)
            else {
                return Err(HelperProbeError::InvalidReply(
                    "missing screenRecording flag".into(),
                ));
            };
            let input_monitoring = result
                .get("inputMonitoring")
                .or_else(|| result.get("input_monitoring"))
                .and_then(Value::as_bool);
            let settled = result.get("settled").and_then(Value::as_bool);
            let waited_ms = result
                .get("waitedMs")
                .or_else(|| result.get("waited_ms"))
                .and_then(Value::as_u64);
            let accessibility_reads = result
                .get("accessibilityReads")
                .or_else(|| result.get("accessibility_reads"))
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok());
            let screen_recording_reads = result
                .get("screenRecordingReads")
                .or_else(|| result.get("screen_recording_reads"))
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok());
            return Ok(HelperGrants {
                accessibility,
                screen_recording,
                input_monitoring,
                settled,
                waited_ms,
                accessibility_reads,
                screen_recording_reads,
                stderr_diagnostics: None,
            });
        }
    })
    .await
    {
        Ok(res) => res,
        Err(_) => Err(HelperProbeError::Timeout { stderr: None }),
    };
    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    let stderr = finish_stderr_drain(stderr_task).await;
    match answer {
        Ok(mut grants) => {
            grants.stderr_diagnostics = stderr;
            tracing::debug!(
                target: "goat2_host::cua::helper",
                bundle_id = %app.bundle_id,
                prompt,
                settle,
                accessibility = grants.accessibility,
                screen_recording = grants.screen_recording,
                input_monitoring = ?grants.input_monitoring,
                settled = ?grants.settled,
                waited_ms = ?grants.waited_ms,
                accessibility_reads = ?grants.accessibility_reads,
                screen_recording_reads = ?grants.screen_recording_reads,
                stderr_diagnostics = ?grants.stderr_diagnostics,
                "helper grant probe completed"
            );
            Ok(grants)
        }
        Err(err) => {
            let enriched = err.with_stderr(stderr);
            tracing::warn!(
                target: "goat2_host::cua::helper",
                "helper grants probe failed for {}: {enriched}",
                app.bundle_id
            );
            Err(enriched)
        }
    }
}

/// Ask a fresh helper for its grants; with `prompt`, macOS shows its prompts for the missing
/// ones first. None when the helper does not start, refuses, or answers nothing usable by
/// `deadline`.
pub async fn grants(
    app: &HelperApp,
    prompt: bool,
    deadline: tokio::time::Instant,
) -> Option<HelperGrants> {
    probe_grants(app, prompt, deadline).await.ok()
}

/// Path to the bundled `cua-driver` binary inside a macOS helper `.app`.
pub fn helper_driver_path(bundle: &Path) -> PathBuf {
    bundle
        .join("Contents")
        .join("Resources")
        .join("cua-driver")
        .join("cua-driver")
}

/// Checks that `path` is a regular file (not a symlink) inside a bundle.
fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

/// Checks that `path` is a real directory (not a symlink).
fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

/// Verifies the `cua-driver` binary inside a ALREADY SIGNATURE-VERIFIED helper bundle reports
/// the exact version pinned in `cua/pin.rs`. Never call before code signature verification!
#[cfg(target_os = "macos")]
fn verify_bundled_driver_version_sync(bundle: &Path) -> Result<(), String> {
    let driver = helper_driver_path(bundle);
    if !is_regular_non_symlink_file(&driver) {
        return Err("helper bundle lacks a regular cua-driver executable".into());
    }
    let out = super::permissions::run_bounded(
        std::process::Command::new(&driver)
            .env_clear()
            .arg("--version"),
        VERSION_TIMEOUT,
    )
    .ok_or_else(|| "cua-driver --version timed out or could not start".to_owned())?;
    if !out.status.success() {
        return Err("cua-driver --version exited non-zero".into());
    }
    let got = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let want = format!("cua-driver {}", pin::DRIVER_VERSION);
    if got != want {
        return Err(format!(
            "cua-driver version mismatch (found '{got}', expected '{want}')"
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn verify_bundled_driver_version_sync(_bundle: &Path) -> Result<(), String> {
    Err("helper verification is macOS only".into())
}

/// Resolves `Contents/MacOS/<CFBundleExecutable>` inside `bundle`, refusing symlinks or traversal.
async fn resolve_bundle_executable(bundle: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let bundle = bundle.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let name = super::permissions::bundle_executable(&bundle)?;
            if name.is_empty() || name.contains('/') || name == "." || name == ".." {
                return None;
            }
            let exe = bundle.join("Contents").join("MacOS").join(&name);
            is_regular_non_symlink_file(&exe).then_some(exe)
        })
        .await
        .ok()
        .flatten()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = bundle;
        None
    }
}

/// Operations for GOAT 2's atomic update-and-rollback helper installer. Abstracted for full
/// deterministic unit testing.
#[async_trait]
pub trait InstallerOps: Send + Sync {
    async fn assess_gatekeeper(
        &self,
        _bundle: &Path,
        _info: &CodeSignatureInfo,
        _mode: BundleTrustMode,
    ) -> GatekeeperAssessment {
        GatekeeperAssessment::Unavailable {
            reason: "not checked".into(),
        }
    }
    fn gatekeeper_policy(&self) -> GatekeeperPolicy {
        GatekeeperPolicy::from_env()
    }
    async fn bundle_version(&self, _bundle: &Path) -> Option<String> {
        None
    }
    async fn bundle_display_name(&self, _bundle: &Path) -> Option<String> {
        None
    }
    fn allow_downgrade(&self) -> bool {
        std::env::var(ALLOW_HELPER_DOWNGRADE_ENV)
            .ok()
            .is_some_and(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
    }

    async fn signature(&self, bundle: &Path) -> Option<CodeSignatureInfo>;
    async fn satisfies(&self, bundle: &Path, requirement: &str) -> bool;
    async fn copy_bundle(&self, from: &Path, to: &Path) -> Result<(), String>;
    async fn driver_version_ok(&self, bundle: &Path) -> bool;
    async fn same_driver(&self, a: &Path, b: &Path) -> bool;
    async fn probe(&self, bundle: &Path, bundle_id: &str) -> Result<(), String>;
    async fn grants(&self, bundle: &Path, bundle_id: &str) -> Option<HelperGrants>;
    async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf>;
    /// Live busy check sampled both at entry and immediately before swapping `active`.
    fn is_busy(&self) -> bool;
    /// Whether a peer lock's recorded PID is still alive (`DF-106`).
    fn is_process_alive(&self, pid: u32) -> bool {
        default_process_alive(pid)
    }
    /// Epoch ms of the most recent OS boot; lock files older than this are pruned as stale (`DF-106`).
    fn boot_time_ms(&self) -> u64 {
        default_boot_time_ms()
    }
}

/// Real macOS installer operations (`codesign`, `ditto --noextattr --noqtn`, SHA-256, protocol 1).
pub struct MacInstallerOps;

#[async_trait]
impl InstallerOps for MacInstallerOps {
    async fn assess_gatekeeper(
        &self,
        bundle: &Path,
        info: &CodeSignatureInfo,
        mode: BundleTrustMode,
    ) -> GatekeeperAssessment {
        let bundle = bundle.to_path_buf();
        let info = info.clone();
        let policy = self.gatekeeper_policy();
        tokio::task::spawn_blocking(move || {
            super::permissions::assess_gatekeeper_with_policy(&bundle, &info, mode, policy)
        })
        .await
        .unwrap_or_else(|e| GatekeeperAssessment::Unavailable {
            reason: format!("assessment failed: {e}"),
        })
    }
    async fn bundle_version(&self, bundle: &Path) -> Option<String> {
        let bundle = bundle.to_path_buf();
        tokio::task::spawn_blocking(move || super::permissions::read_bundle_short_version(&bundle))
            .await
            .ok()
            .flatten()
    }
    async fn bundle_display_name(&self, bundle: &Path) -> Option<String> {
        let bundle = bundle.to_path_buf();
        tokio::task::spawn_blocking(move || super::permissions::read_bundle_display_name(&bundle))
            .await
            .ok()
            .flatten()
    }

    async fn signature(&self, bundle: &Path) -> Option<CodeSignatureInfo> {
        #[cfg(target_os = "macos")]
        {
            let bundle = bundle.to_path_buf();
            tokio::task::spawn_blocking(move || super::permissions::read_code_signature(&bundle))
                .await
                .ok()
                .flatten()
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = bundle;
            None
        }
    }

    async fn satisfies(&self, bundle: &Path, requirement: &str) -> bool {
        #[cfg(target_os = "macos")]
        {
            let bundle = bundle.to_path_buf();
            let req = requirement.to_owned();
            tokio::task::spawn_blocking(move || {
                super::permissions::verify_bundle_signature_strict_deep(&bundle, Some(&req))
            })
            .await
            .unwrap_or(false)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (bundle, requirement);
            false
        }
    }

    async fn copy_bundle(&self, from: &Path, to: &Path) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            let from = from.to_path_buf();
            let to = to.to_path_buf();
            tokio::task::spawn_blocking(move || {
                let out = super::permissions::run_bounded(
                    std::process::Command::new("/usr/bin/ditto")
                        .args(["--noextattr", "--noqtn"])
                        .arg(&from)
                        .arg(&to),
                    COPY_TIMEOUT,
                )
                .ok_or_else(|| "ditto timed out or could not start".to_owned())?;
                if out.status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "ditto failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ))
                }
            })
            .await
            .map_err(|e| format!("copy failed: {e}"))?
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (from, to);
            Err("bundle copy is macOS only".into())
        }
    }

    async fn driver_version_ok(&self, bundle: &Path) -> bool {
        let bundle = bundle.to_path_buf();
        tokio::task::spawn_blocking(move || verify_bundled_driver_version_sync(&bundle).is_ok())
            .await
            .unwrap_or(false)
    }

    async fn same_driver(&self, a: &Path, b: &Path) -> bool {
        let a = helper_driver_path(a);
        let b = helper_driver_path(b);
        tokio::task::spawn_blocking(move || {
            let hash_file = |path: &Path| -> Option<[u8; 32]> {
                if !is_regular_non_symlink_file(path) {
                    return None;
                }
                let bytes = std::fs::read(path).ok()?;
                Some(Sha256::digest(&bytes).into())
            };
            match (hash_file(&a), hash_file(&b)) {
                (Some(ha), Some(hb)) => ha == hb,
                _ => false,
            }
        })
        .await
        .unwrap_or(false)
    }

    async fn probe(&self, bundle: &Path, bundle_id: &str) -> Result<(), String> {
        let exe = self
            .resolve_executable(bundle)
            .await
            .ok_or_else(|| "helper executable missing".to_owned())?;
        let deadline = tokio::time::Instant::now() + PROBE_DEADLINE;
        let hello = probe_hello(&exe, bundle_id, deadline)
            .await
            .map_err(|e| e.to_string())?;
        require_goat2_helper_features(&hello)
    }

    async fn grants(&self, bundle: &Path, bundle_id: &str) -> Option<HelperGrants> {
        let exe = self.resolve_executable(bundle).await?;
        let app = HelperApp {
            app: bundle.to_path_buf(),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::Installed,
        };
        let deadline = tokio::time::Instant::now() + PROBE_DEADLINE;
        grants(&app, false, deadline).await
    }

    async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf> {
        resolve_bundle_executable(bundle).await
    }

    fn is_busy(&self) -> bool {
        super::driver::is_helper_busy()
    }
}

/// Input to [install_managed_helper].
#[derive(Debug, Clone)]
pub struct HelperInstallInput {
    /// Enclosing GOAT 2 `.app` bundle; its Developer ID team anchors the requirement.
    pub app: PathBuf,
    /// Bundled helper `.app` inside `Contents/Helpers/`.
    pub source: PathBuf,
    /// Expected bundle id of the bundled helper.
    pub bundle_id: String,
    /// Fixed user-data root (`<dataDir>/computer-use-helper`).
    pub root: PathBuf,
    /// True when a helper is currently running; a swap waits until it stops.
    pub busy: bool,
}

/// Result of [install_managed_helper].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperInstallResult {
    Found {
        path: PathBuf,
        source: HelperSource,
        note: Option<String>,
    },
    Unusable {
        message: String,
    },
}

fn lost_grant(before: HelperGrants, after: Option<HelperGrants>) -> bool {
    let Some(after) = after else {
        return before.accessibility || before.screen_recording;
    };
    (before.accessibility && !after.accessibility)
        || (before.screen_recording && !after.screen_recording)
}

/// Ensures `dir` exists as a real (non-symlink) directory owned by the current user with 0700 perms.
fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        builder.mode(0o700);
        builder
            .create(dir)
            .map_err(|e| format!("create {}: {e}", dir.display()))?;
        let meta =
            std::fs::symlink_metadata(dir).map_err(|e| format!("stat {}: {e}", dir.display()))?;
        // SAFETY: geteuid has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        if !meta.file_type().is_dir() || meta.uid() != me {
            return Err(format!(
                "{} is not a directory owned by this user",
                dir.display()
            ));
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("chmod {}: {e}", dir.display()))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        builder
            .create(dir)
            .map_err(|e| format!("create {}: {e}", dir.display()))
    }
}

/// Reads a generation symlink (`previous` / `rejected`) written by this installer; anything else
/// (missing, non-symlink, traversal, or missing target directory) reads as None.
fn read_generation_link(root: &Path, name: &str) -> Option<String> {
    let target = std::fs::read_link(root.join(name)).ok()?;
    let target_str = target.to_str()?;
    let generation = target_str.strip_prefix("generations/")?;
    if !is_valid_cdhash(generation) {
        return None;
    }
    let gen_dir = root.join("generations").join(generation);
    is_real_directory(&gen_dir).then(|| generation.to_owned())
}

/// Atomically updates (or removes) a generation symlink (`previous` / `rejected`).
fn write_generation_link(root: &Path, name: &str, generation: Option<&str>) -> Result<(), String> {
    let link = root.join(name);
    let Some(generation) = generation else {
        if std::fs::symlink_metadata(&link).is_ok() {
            std::fs::remove_file(&link).map_err(|e| format!("remove {name}: {e}"))?;
        }
        return Ok(());
    };
    if !is_valid_cdhash(generation) {
        return Err(format!("invalid generation name: {generation}"));
    }
    #[cfg(unix)]
    {
        let fresh = root.join(format!(".{name}-{}", uuid::Uuid::new_v4().simple()));
        std::os::unix::fs::symlink(Path::new("generations").join(generation), &fresh)
            .map_err(|e| format!("symlink {name}: {e}"))?;
        if let Err(err) = std::fs::rename(&fresh, &link) {
            let _ = std::fs::remove_file(&fresh);
            return Err(format!("rename {name}: {err}"));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (link, generation);
        Ok(())
    }
}

/// Moves a bundle directory by renaming it, replacing any existing entry at `to`.
fn move_bundle(from: &Path, to: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(to).is_ok() {
        let meta = std::fs::symlink_metadata(to).map_err(|e| format!("stat dest: {e}"))?;
        if meta.file_type().is_dir() {
            std::fs::remove_dir_all(to).map_err(|e| format!("remove old {}: {e}", to.display()))?;
        } else {
            std::fs::remove_file(to).map_err(|e| format!("remove old {}: {e}", to.display()))?;
        }
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    std::fs::rename(from, to)
        .map_err(|e| format!("rename {} -> {}: {e}", from.display(), to.display()))
}

/// Removes a staging directory unconditionally on drop.
struct StagingGuard(PathBuf);

impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Whether an installed generation speaks GOAT 2's helper features (the installer's probe gates
/// them: [MacInstallerOps::probe]).
async fn active_is_current(
    ops: &dyn InstallerOps,
    active: &Path,
    bundle_id: &str,
) -> Result<(), String> {
    ops.probe(active, bundle_id).await
}

/// Keeps the installed generation where the installer would (busy, rejected update, failed swap)
/// only while it is current; an older generation is never kept in place of GOAT 2's own helper
/// (owner 2026-12-05), so GOAT 2's bundled helper runs in place instead, without touching the
/// installed one.
async fn keep_active_if_current(
    ops: &dyn InstallerOps,
    input: &HelperInstallInput,
    app_name: &str,
    active: PathBuf,
    note: Option<String>,
) -> HelperInstallResult {
    match active_is_current(ops, &active, &input.bundle_id).await {
        Ok(()) => HelperInstallResult::Found {
            path: active,
            source: HelperSource::Installed,
            note,
        },
        // The probe's own reason says whether the installed copy is older than GOAT 2 needs or
        // did not answer (review r1 P2: never call a transient failure an old generation).
        Err(why) => HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using GOAT 2's bundled {app_name}; the installed one failed its check ({why})."
            )),
        },
    }
}

/// Verified bundled helper outcome shared by [resolve_packaged_helper_with_preverified] (bundled
/// in-place 1st priority, `DF-703`) and [install_managed_helper_with_preverified] (managed-copy
/// fallback).
struct VerifiedBundledSource {
    app_sig: CodeSignatureInfo,
    source_sig: CodeSignatureInfo,
    required_req: Option<String>,
    app_name: String,
    gatekeeper_note: Option<String>,
}

async fn verify_bundled_source(
    input: &HelperInstallInput,
    ops: &dyn InstallerOps,
    preverified: PreverifiedSignatures,
) -> Result<VerifiedBundledSource, String> {
    let display_name = ops.bundle_display_name(&input.source).await;
    let app_name = helper_app_dir_name(display_name.as_deref(), &input.source, &input.bundle_id);

    // 1. Verify host app's signature under GOAT's Team-ID policy:
    //    - Release/nightly apps ALWAYS require Developer ID team U9ATA49N28.
    //    - Dev apps signed with a Team ID MUST be U9ATA49N28 (arbitrary third-party teams refused).
    //    - Unsigned/unreadable host apps fail closed.
    let app_sig = match preverified.app_sig {
        Some(sig) => sig,
        None => ops
            .signature(&input.app)
            .await
            .ok_or_else(|| format!("Could not verify GOAT 2 code signature for {app_name}."))?,
    };
    if !super::permissions::GOAT_APP_BUNDLE_IDS.contains(&app_sig.bundle_id.as_str()) {
        return Err(format!(
            "GOAT 2 host bundle '{}' is not an allowed GOAT app bundle for {app_name}.",
            app_sig.bundle_id
        ));
    }
    if let Err(refusal) =
        evaluate_goat_signature(&app_sig, None, BundleTrustMode::AllowAdHocDevOnly)
    {
        return Err(format!(
            "GOAT 2 host bundle failed signature verification for {app_name}: {refusal}."
        ));
    }

    // 2. Verify the bundled source helper against the policy derived from the enclosing app:
    let trust_mode = mode_for_enclosing_app(Some(&app_sig));
    let source_sig = match preverified.source_sig {
        Some(sig) => sig,
        None => ops.signature(&input.source).await.ok_or_else(|| {
            format!(
                "{app_name} in GOAT 2 has no readable code signature for {}.",
                input.bundle_id
            )
        })?,
    };
    if !super::permissions::helper_matches_app_channel(&app_sig.bundle_id, &source_sig.bundle_id) {
        return Err(format!(
            "{app_name} bundle '{}' does not match host app channel '{}'.",
            source_sig.bundle_id, app_sig.bundle_id
        ));
    }
    let required_req = required_goat_requirement(&source_sig, Some(&input.bundle_id), trust_mode)
        .map_err(|refusal| {
        format!(
            "{app_name} in GOAT 2 failed signature policy for {}: {refusal}.",
            input.bundle_id
        )
    })?;

    if let Some(ref req) = required_req {
        let already_verified =
            preverified.source_verified_requirement.as_ref() == Some(&Some(req.clone()));
        if !already_verified && !ops.satisfies(&input.source, req).await {
            return Err(format!(
                "{app_name} in GOAT 2 failed designated requirement check for team {GOAT_DEVELOPER_ID_TEAM}."
            ));
        }
    }

    let policy = ops.gatekeeper_policy();
    let assessment = ops
        .assess_gatekeeper(&input.source, &source_sig, trust_mode)
        .await
        .classify_for_policy(&source_sig, policy);
    let gatekeeper_note = assessment.diagnostic_note(&input.bundle_id);
    if assessment.is_blocking(&input.bundle_id, policy) {
        return Err(gatekeeper_note.unwrap_or_else(|| "Gatekeeper rejected the helper".into()));
    }
    if let Some(note) = &gatekeeper_note
        && super::permissions::should_log_gatekeeper_warning(&source_sig.cdhash)
    {
        if matches!(assessment, GatekeeperAssessment::Advisory { .. }) {
            tracing::info!(target: "goat2_host::cua::helper", "{note}");
        } else {
            tracing::warn!(target: "goat2_host::cua::helper", "{note}");
        }
    }

    Ok(VerifiedBundledSource {
        app_sig,
        source_sig,
        required_req,
        app_name,
        gatekeeper_note,
    })
}

/// Pre-verified signature metadata carried over from [super::driver::find_bundled_helper_with_sigs]
/// so [install_managed_helper] never invokes duplicate `codesign` subprocesses for the same app
/// and bundled helper (`DF-102`).
#[derive(Debug, Clone, Default)]
pub(crate) struct PreverifiedSignatures {
    pub app_sig: Option<CodeSignatureInfo>,
    pub source_sig: Option<CodeSignatureInfo>,
    /// When `Some(req)`, `verify_bundle_signature_strict_deep(source, req.as_deref())` already
    /// succeeded during bundled-helper discovery for this exact requirement.
    pub source_verified_requirement: Option<Option<String>>,
}

/// Installs/updates GOAT 2's managed `GOAT Computer Use.app` at `<root>/GOAT Computer Use.app`
/// using atomic staging and rollback.
///
/// - Ad-hoc host apps (no Developer ID team) run the bundled helper in place (`HelperSource::Bundled`).
/// - Developer ID host apps stage, verify (`cdhash`, deep `-R=` requirement, driver version, protocol 1
///   greeting), atomically swap to the fixed path, keep the previous generation in `generations/<cdhash>/`,
///   and roll back automatically if an upgrade loses Accessibility or Screen Recording grants!
pub async fn install_managed_helper(
    input: &HelperInstallInput,
    ops: &dyn InstallerOps,
) -> HelperInstallResult {
    install_managed_helper_with_preverified(input, ops, PreverifiedSignatures::default()).await
}

pub(crate) async fn install_managed_helper_with_preverified(
    input: &HelperInstallInput,
    ops: &dyn InstallerOps,
    preverified: PreverifiedSignatures,
) -> HelperInstallResult {
    let verified = match verify_bundled_source(input, ops, preverified).await {
        Ok(v) => v,
        Err(message) => return HelperInstallResult::Unusable { message },
    };
    let VerifiedBundledSource {
        app_sig,
        source_sig,
        required_req,
        app_name,
        gatekeeper_note,
    } = verified;

    // Ad-hoc `.dev` host apps run their verified bundled `.dev` helper in place.
    if app_sig.team_id.is_none() {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: gatekeeper_note,
        };
    }

    let team = GOAT_DEVELOPER_ID_TEAM;
    let Some(requirement) = required_req else {
        return HelperInstallResult::Unusable {
            message: format!(
                "Invalid signing team or bundle id for {} ({}).",
                app_name, input.bundle_id
            ),
        };
    };

    // 3. Verify the bundled source helper satisfies the pinned `-R=` requirement and pinned driver.
    let wanted = Some(source_sig.cdhash);
    let source_ok = match wanted.as_deref() {
        Some(cdhash) if is_valid_cdhash(cdhash) => ops.driver_version_ok(&input.source).await,
        _ => false,
    };
    let Some(wanted) = wanted.filter(|_| source_ok) else {
        return HelperInstallResult::Unusable {
            message: format!(
                "{app_name} in GOAT 2 is not signed by team {team} as {} with the pinned driver.",
                input.bundle_id
            ),
        };
    };

    let active = input.root.join(&app_name);
    let generations = input.root.join("generations");
    let bundle_of = |generation: &str| generations.join(generation).join(&app_name);

    let check_valid_active = || async {
        if !is_real_directory(&active) {
            return None;
        }
        let cdhash = ops.signature(&active).await?.cdhash;
        if !is_valid_cdhash(&cdhash) {
            return None;
        }
        if !ops.satisfies(&active, &requirement).await {
            return None;
        }
        if !ops.driver_version_ok(&active).await {
            return None;
        }
        Some(cdhash)
    };

    let busy_now = || input.busy || ops.is_busy();
    let check_peer_lock = || {
        inspect_helper_peer_lock_with(
            &input.root,
            |pid| ops.is_process_alive(pid),
            || ops.boot_time_ms(),
        )
    };
    let running = check_valid_active().await;
    let existing_floor = read_version_floor(&input.root);
    let active_version = if running.is_some() {
        ops.bundle_version(&active)
            .await
            .filter(|v| version_parts(v).is_some())
    } else {
        None
    };
    let effective_floor = match (existing_floor.clone(), active_version) {
        (Some(a), Some(b)) => Some(
            if compare_helper_versions(&a, &b) == Some(std::cmp::Ordering::Less) {
                b
            } else {
                a
            },
        ),
        (a, b) => a.or(b),
    };
    let source_version = ops
        .bundle_version(&input.source)
        .await
        .filter(|v| version_parts(v).is_some());
    if !ops.allow_downgrade()
        && let (Some(source_version), Some(floor)) = (&source_version, &effective_floor)
        && compare_helper_versions(source_version, floor) == Some(std::cmp::Ordering::Less)
    {
        if running.is_some() {
            if let Err(why) = active_is_current(ops, &active, &input.bundle_id).await {
                return HelperInstallResult::Unusable {
                    message: format!(
                        "Refused helper downgrade from {floor} to {source_version}, and the installed {app_name} failed its check ({why})."
                    ),
                };
            }
            return HelperInstallResult::Found {
                path: active,
                source: HelperSource::Installed,
                note: Some(format!(
                    "Refused helper downgrade from {floor} to {source_version}; kept existing installed helper."
                )),
            };
        }
        return HelperInstallResult::Unusable {
            message: format!(
                "Refused helper downgrade from {floor} to {source_version} for {app_name}."
            ),
        };
    }

    // 3. Fast paths: already up to date, busy, peer-locked, or wanted build was previously rejected for grant loss.
    if let Some(ref current_gen) = running {
        if current_gen == &wanted {
            return HelperInstallResult::Found {
                path: active,
                source: HelperSource::Installed,
                note: gatekeeper_note.clone(),
            };
        }
        if busy_now() || read_generation_link(&input.root, "rejected").as_deref() == Some(&wanted) {
            return keep_active_if_current(ops, input, &app_name, active, gatekeeper_note.clone())
                .await;
        }
        if let Some(holder) = check_peer_lock() {
            return keep_active_if_current(
                ops,
                input,
                &app_name,
                active,
                combine_optional_notes(
                    gatekeeper_note.clone(),
                    Some(deferred_by_peer_note(&app_name, &holder)),
                ),
            )
            .await;
        }
    } else if busy_now() {
        // Busy while active copy is missing/invalid: fall back safely to the sealed bundled copy.
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(
                "Using bundled computer use helper while an active helper session is running."
                    .into(),
            ),
        };
    } else if let Some(holder) = check_peer_lock() {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(deferred_by_peer_note(&app_name, &holder)),
        };
    }

    // 4. Atomic stage -> verify -> probe -> swap -> grant-loss rollback.
    if let Err(err) =
        ensure_private_dir(&input.root).and_then(|()| ensure_private_dir(&generations))
    {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; could not prepare install directory ({err})."
            )),
        };
    }

    let staging_dir = generations.join(format!(".staging-{}", uuid::Uuid::new_v4().simple()));
    if let Err(err) = ensure_private_dir(&staging_dir) {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; could not create staging directory ({err})."
            )),
        };
    }
    let _staging_guard = StagingGuard(staging_dir.clone());

    let staged = staging_dir.join(&app_name);
    if let Err(err) = ops.copy_bundle(&input.source, &staged).await {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; staging copy failed ({err})."
            )),
        };
    }

    let staged_cdhash = ops.signature(&staged).await.map(|s| s.cdhash);
    if staged_cdhash.as_deref() != Some(wanted.as_str())
        || !ops.satisfies(&staged, &requirement).await
        || !ops.driver_version_ok(&staged).await
    {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(
                "Using bundled computer use helper; staged copy failed signature or driver check."
                    .into(),
            ),
        };
    }

    if let Err(err) = ops.probe(&staged, &input.bundle_id).await {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; staged helper probe failed ({err})."
            )),
        };
    }

    // Re-check busy and cross-process peer locks right before swapping `active`: a helper session
    // or another GOAT 2 process may have started during slow ditto/codesign/probe staging.
    if busy_now() {
        return if running.is_some() {
            keep_active_if_current(ops, input, &app_name, active, None).await
        } else {
            HelperInstallResult::Found {
                path: input.source.clone(),
                source: HelperSource::Bundled,
                note: Some(
                    "Using bundled computer use helper because a helper session started during installation."
                        .into(),
                ),
            }
        };
    }
    if let Some(holder) = check_peer_lock() {
        let note = Some(deferred_by_peer_note(&app_name, &holder));
        return if running.is_some() {
            keep_active_if_current(ops, input, &app_name, active, note).await
        } else {
            HelperInstallResult::Found {
                path: input.source.clone(),
                source: HelperSource::Bundled,
                note,
            }
        };
    }

    // Move previous active generation aside for rollback, then swap staged into fixed active path.
    let mut kept: Option<String> = None;
    let mut moved_active_to_gen = false;
    if let Some(ref prev) = running {
        if let Err(err) = move_bundle(&active, &bundle_of(prev)) {
            return keep_active_if_current(
                ops,
                input,
                &app_name,
                active,
                Some(format!(
                    "Kept existing installed helper; could not archive previous generation ({err})."
                )),
            )
            .await;
        }
        kept = Some(prev.clone());
        moved_active_to_gen = true;
    } else if let Some(prev) = read_generation_link(&input.root, "previous")
        && prev != wanted
        && ops.satisfies(&bundle_of(&prev), &requirement).await
    {
        kept = Some(prev);
    }

    if let Err(err) = write_generation_link(&input.root, "previous", kept.as_deref()) {
        if moved_active_to_gen && let Some(ref prev) = kept {
            let _ = move_bundle(&bundle_of(prev), &active);
        }
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; could not update previous link ({err})."
            )),
        };
    }

    if let Err(err) = move_bundle(&staged, &active) {
        // Restore previous active generation so we never leave the fixed path empty.
        if moved_active_to_gen && let Some(ref prev) = kept {
            let _ = move_bundle(&bundle_of(prev), &active);
            return keep_active_if_current(
                ops,
                input,
                &app_name,
                active,
                Some(format!(
                    "Kept existing installed helper; atomic swap failed ({err})."
                )),
            )
            .await;
        }
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; atomic swap failed ({err})."
            )),
        };
    }

    // Drop staging dir now and prune any obsolete generation directories other than `kept`.
    drop(_staging_guard);
    if let Ok(entries) = std::fs::read_dir(&generations) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let keep = kept
                .as_deref()
                .is_some_and(|k| OsStr::new(k) == name.as_os_str());
            if !keep {
                let path = entry.path();
                if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir()) {
                    let _ = std::fs::remove_dir_all(&path);
                } else {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }

    // 5. Grant-loss rollback: if the new generation lost a grant that `kept` still holds (and
    // `kept` carries the same driver and answers hello), roll back and mark `wanted` rejected.
    if let Some(ref prev) = kept {
        let after = ops.grants(&active, &input.bundle_id).await;
        let needs_prev_check = !after.as_ref().is_some_and(|g| g.complete());
        let before = if needs_prev_check {
            ops.grants(&bundle_of(prev), &input.bundle_id).await
        } else {
            None
        };
        if let Some(before) = before
            && lost_grant(before, after)
            && ops.same_driver(&input.source, &bundle_of(prev)).await
            && ops.probe(&bundle_of(prev), &input.bundle_id).await.is_ok()
        {
            // Re-check cross-process peer locks before rolling back `active`: a peer may have
            // started using `active` while the post-swap grant probes were running (`DF-106`).
            if let Some(holder) = check_peer_lock() {
                return HelperInstallResult::Found {
                    path: active,
                    source: HelperSource::Installed,
                    note: Some(deferred_by_peer_note(&app_name, &holder)),
                };
            }
            match move_bundle(&active, &bundle_of(&wanted)) {
                Ok(()) => match move_bundle(&bundle_of(prev), &active) {
                    Ok(()) => {
                        let _ = std::fs::remove_dir_all(generations.join(prev));
                        let _ = write_generation_link(&input.root, "previous", Some(&wanted));
                        let _ = write_generation_link(&input.root, "rejected", Some(&wanted));
                        return HelperInstallResult::Found {
                            path: active,
                            source: HelperSource::Installed,
                            note: Some(
                                "The updated GOAT Computer Use helper lost an Accessibility or Screen Recording grant the previous one holds, so GOAT rolled back to the previous helper."
                                    .into(),
                            ),
                        };
                    }
                    Err(err) => {
                        // Restore the newly staged helper back to `active` so `active` is never
                        // left missing after a partial rollback failure.
                        if move_bundle(&bundle_of(&wanted), &active).is_ok() {
                            return HelperInstallResult::Found {
                                path: active,
                                source: HelperSource::Installed,
                                note: Some(format!(
                                    "Could not restore previous GOAT Computer Use helper ({err}); kept the updated helper active."
                                )),
                            };
                        }
                        return HelperInstallResult::Found {
                            path: input.source.clone(),
                            source: HelperSource::Bundled,
                            note: Some(format!(
                                "Rollback failed ({err}) and the active helper could not be restored; fell back to the bundled helper."
                            )),
                        };
                    }
                },
                Err(err) => {
                    return HelperInstallResult::Found {
                        path: active,
                        source: HelperSource::Installed,
                        note: Some(format!(
                            "Could not move updated GOAT Computer Use helper aside for rollback ({err}); kept the updated helper active."
                        )),
                    };
                }
            }
        }
    }

    // Safe upgrade cleanup: remove stale legacy `GOAT Computer Use.app` if distinct from `app_name`.
    if app_name != LEGACY_MANAGED_HELPER_APP_NAME {
        let _ = cleanup_legacy_managed_helper(&input.root, busy_now(), ops);
    }

    let _ = write_generation_link(&input.root, "rejected", None);
    let mut final_note = gatekeeper_note;
    if let Some(version) = source_version
        && let Err(err) = write_version_floor(&input.root, &version)
    {
        let note = format!("Could not update helper version floor: {err}");
        final_note = Some(match final_note {
            Some(existing) => format!("{existing}; {note}"),
            None => note,
        });
    }
    HelperInstallResult::Found {
        path: active,
        source: HelperSource::Installed,
        note: final_note,
    }
}

/// Result of resolving which computer use helper the host should run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperResolution {
    pub helper: Option<HelperApp>,
    pub diagnostic_reason: Option<String>,
}

/// Default TTL for the in-memory helper/driver stat-fingerprint cache (`DF-102`).
pub const HELPER_RESOLUTION_CACHE_TTL: Duration = Duration::from_secs(120);

/// Shorter TTL for negative (missing/unusable) resolution entries so transient probe errors
/// recover promptly while still stopping per-poll subprocess storms.
const HELPER_NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(15);

/// Stat fingerprint of one path (app bundle, bundled helper, active managed helper, driver,
/// Info.plist, CodeResources, version floor, or rejected link). Any change in existence, device,
/// inode, size, mtime, or ctime immediately invalidates cached helper resolutions (`DF-102`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PathStatFingerprint {
    pub path: PathBuf,
    pub exists: bool,
    pub dev: u64,
    pub inode: u64,
    pub size: u64,
    pub mtime_secs: u64,
    pub mtime_nanos: u32,
    pub ctime_secs: i64,
    pub ctime_nanos: i64,
}

impl PathStatFingerprint {
    pub fn capture(path: &Path) -> Self {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return Self {
                path: path.to_path_buf(),
                exists: false,
                dev: 0,
                inode: 0,
                size: 0,
                mtime_secs: 0,
                mtime_nanos: 0,
                ctime_secs: 0,
                ctime_nanos: 0,
            };
        };
        let (mtime_secs, mtime_nanos) = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| (d.as_secs(), d.subsec_nanos()))
            .unwrap_or((0, 0));
        #[cfg(unix)]
        let (dev, inode, ctime_secs, ctime_nanos) = {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
        };
        #[cfg(not(unix))]
        let (dev, inode, ctime_secs, ctime_nanos) = (0, 0, 0, 0);
        Self {
            path: path.to_path_buf(),
            exists: true,
            dev,
            inode,
            size: meta.len(),
            mtime_secs,
            mtime_nanos,
            ctime_secs,
            ctime_nanos,
        }
    }
}

/// Environment policy inputs that affect helper resolution validity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HelperPolicyKey {
    pub gatekeeper: GatekeeperPolicy,
    pub allow_downgrade: bool,
}

impl HelperPolicyKey {
    pub fn from_env() -> Self {
        Self {
            gatekeeper: GatekeeperPolicy::from_env(),
            allow_downgrade: std::env::var(ALLOW_HELPER_DOWNGRADE_ENV)
                .ok()
                .is_some_and(|v| {
                    matches!(
                        v.trim().to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    )
                }),
        }
    }
}

/// Lookup key for [HelperResolutionCache].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HelperCacheLookupKey {
    pub data_dir: PathBuf,
    pub host_exe: Option<PathBuf>,
    pub helper_env: Option<std::ffi::OsString>,
    pub driver_env: Option<std::ffi::OsString>,
    pub policy: HelperPolicyKey,
}

/// Cached helper + direct driver resolution outcome returned by [HelperResolutionCache].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedLaunchResolution {
    pub helper: HelperResolution,
    pub direct_driver: Option<PathBuf>,
}

#[derive(Debug, Clone)]
struct CachedHelperEntry {
    value: CachedLaunchResolution,
    fingerprints: Vec<PathStatFingerprint>,
    recorded_at: std::time::Instant,
    computed_while_busy: bool,
}

/// In-memory stat-fingerprint cache for `resolve_for_host` / `resolve_helper` (`DF-102`).
///
/// Keyed by `(data_dir, host_exe, helper_env, driver_env, policy)` and validated on every read
/// against live `symlink_metadata` (inode + mtime + ctime + size) for the app bundle, bundled
/// helper, active managed helper, and driver paths so any on-disk change invalidates immediately.
#[derive(Debug)]
pub struct HelperResolutionCache {
    ttl: Duration,
    entries: std::collections::HashMap<HelperCacheLookupKey, CachedHelperEntry>,
}

impl HelperResolutionCache {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: std::collections::HashMap::new(),
        }
    }

    pub fn get(
        &self,
        key: &HelperCacheLookupKey,
        busy: bool,
        now: std::time::Instant,
    ) -> Option<CachedLaunchResolution> {
        let entry = self.entries.get(key)?;
        // A resolution computed while `busy == true` may have deferred an upgrade swap; once
        // `busy == false`, miss so the installer can finish the swap.
        if entry.computed_while_busy && !busy {
            return None;
        }
        let has_usable = entry.value.helper.helper.is_some() || entry.value.direct_driver.is_some();
        let max_age = if has_usable {
            self.ttl
        } else {
            self.ttl.min(HELPER_NEGATIVE_CACHE_TTL)
        };
        if now.saturating_duration_since(entry.recorded_at) >= max_age {
            return None;
        }
        let fresh = entry
            .fingerprints
            .iter()
            .all(|fp| PathStatFingerprint::capture(&fp.path) == *fp);
        fresh.then(|| entry.value.clone())
    }

    pub fn put(
        &mut self,
        key: HelperCacheLookupKey,
        value: CachedLaunchResolution,
        fingerprints: Vec<PathStatFingerprint>,
        busy: bool,
        now: std::time::Instant,
    ) {
        if self.entries.len() >= 64 {
            self.entries.clear();
        }
        self.entries.insert(
            key,
            CachedHelperEntry {
                value,
                fingerprints,
                recorded_at: now,
                computed_while_busy: busy,
            },
        );
    }
}

fn push_bundle_fingerprints(out: &mut Vec<PathStatFingerprint>, bundle: &Path) {
    out.push(PathStatFingerprint::capture(bundle));
    out.push(PathStatFingerprint::capture(
        &bundle.join("Contents").join("Info.plist"),
    ));
    out.push(PathStatFingerprint::capture(
        &bundle
            .join("Contents")
            .join("_CodeSignature")
            .join("CodeResources"),
    ));
    out.push(PathStatFingerprint::capture(&helper_driver_path(bundle)));
}

pub(crate) fn collect_resolution_fingerprints(
    data_dir: &Path,
    host_exe: Option<&Path>,
    app_bundle: Option<&Path>,
    source_bundle: Option<&Path>,
    resolved: &CachedLaunchResolution,
    helper_env: Option<&OsStr>,
) -> Vec<PathStatFingerprint> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut add = |p: PathBuf| {
        if !paths.contains(&p) {
            paths.push(p);
        }
    };
    if let Some(exe) = host_exe {
        add(exe.to_path_buf());
        if let Some(parent) = exe.parent() {
            add(parent.join(super::driver::BUNDLED_DRIVER));
        }
    }
    if let Some(app) = app_bundle {
        add(app.to_path_buf());
        add(app.join("Contents").join("Info.plist"));
        add(app
            .join("Contents")
            .join("_CodeSignature")
            .join("CodeResources"));
        add(app.join("Contents").join("Helpers"));
    }
    let managed_root = data_dir.join(MANAGED_HELPER_DIR);
    let legacy_active = managed_root.join(LEGACY_MANAGED_HELPER_APP_NAME);
    add(managed_root.clone());
    add(managed_root.join(HELPER_PEER_LOCKS_DIR));
    add(managed_root.join(HELPER_VERSION_FLOOR_FILE));
    add(managed_root.join("rejected"));
    if let Some(platform) = super::provision::TargetPlatform::current() {
        let cache_dir = super::provision::cache_dir_for(data_dir, platform);
        add(cache_dir.clone());
        add(cache_dir.join(super::provision::VERIFIED_MANIFEST_FILE));
        add(cache_dir.join(platform.driver_file_name()));
    }
    let mut fps = Vec::with_capacity(paths.len() + 12);
    for p in &paths {
        fps.push(PathStatFingerprint::capture(p));
    }
    if legacy_active.exists() {
        push_bundle_fingerprints(&mut fps, &legacy_active);
    }
    if let Some(source) = source_bundle {
        push_bundle_fingerprints(&mut fps, source);
        let bundle_id = resolved
            .helper
            .helper
            .as_ref()
            .map(|h| h.bundle_id.as_str())
            .unwrap_or("");
        let display_name = super::permissions::read_bundle_display_name(source);
        let active_name = helper_app_dir_name(display_name.as_deref(), source, bundle_id);
        let managed_active = managed_root.join(&active_name);
        if managed_active != legacy_active && managed_active.exists() {
            push_bundle_fingerprints(&mut fps, &managed_active);
        }
    }
    if let Some(helper) = resolved.helper.helper.as_ref() {
        push_bundle_fingerprints(&mut fps, &helper.app);
        fps.push(PathStatFingerprint::capture(&helper.executable));
    }
    if let Some(driver) = resolved.direct_driver.as_ref() {
        fps.push(PathStatFingerprint::capture(driver));
    }
    if let Some(env_path) = helper_env.filter(|v| !v.is_empty()) {
        push_bundle_fingerprints(&mut fps, Path::new(env_path));
    }
    // Deduplicate by path so repeated captures are minimal.
    let mut seen = std::collections::HashSet::new();
    fps.retain(|fp| seen.insert(fp.path.clone()));
    fps
}

static HELPER_RESOLUTION_CACHE: std::sync::LazyLock<std::sync::Mutex<HelperResolutionCache>> =
    std::sync::LazyLock::new(|| {
        std::sync::Mutex::new(HelperResolutionCache::new(HELPER_RESOLUTION_CACHE_TTL))
    });

/// Resolves a direct `cua-driver` executable through [super::provision::provision_driver] for
/// non-macOS-bundle hosts (`WL-103` / `WL-205`):
/// - Packaged hosts (`resources/bin/`, Linux AppImage `/tmp/.mount_*`, server core archive with
///   `runtime-manifest.json`) MUST pass `provision_driver` (verifying regular non-symlink driver,
///   required platform companions, and `--version`) and fail closed without ever consulting
///   `GOAT2_CUA_DRIVER`.
/// - Unpackaged hosts try `provision_driver` (bundled beside `host_exe` -> verified SHA-256 cache
///   `<data_dir>/cua-driver/<ver>/<platform>/` -> opt-in HTTPS auto-install) and fall back to
///   [super::driver::choose_executable] for local dev/test binaries or explicit `GOAT2_CUA_DRIVER`.
pub(crate) async fn resolve_direct_driver_with_ops(
    data_dir: &Path,
    host_exe: &Path,
    driver_env: Option<&OsStr>,
    platform: Option<super::provision::TargetPlatform>,
    auto_install: bool,
    ops: &dyn super::provision::ProvisionOps,
) -> (Option<PathBuf>, Option<String>) {
    let packaged = super::driver::is_packaged_executable(host_exe);
    let Some(platform) = platform else {
        if packaged {
            return (
                None,
                Some("Computer use driver is not supported on this host architecture.".into()),
            );
        }
        return (
            super::driver::choose_executable(Some(host_exe), driver_env.map(OsStr::to_os_string)),
            None,
        );
    };

    let req = super::provision::ProvisionRequest {
        data_dir,
        host_exe: Some(host_exe),
        platform,
        packaged,
        auto_install: (!packaged
            || !super::provision::platform_bundles_driver_in_package(platform))
            && auto_install,
    };
    match super::provision::provision_driver(&req, ops).await {
        Ok(provisioned) => (Some(provisioned.executable), None),
        Err(err) if packaged => (None, Some(err.to_string())),
        Err(err) => {
            let fallback = super::driver::choose_executable(
                Some(host_exe),
                driver_env.map(OsStr::to_os_string),
            );
            if fallback.is_some() {
                (fallback, None)
            } else {
                (None, Some(err.to_string()))
            }
        }
    }
}

/// Formats an honest diagnostic when a host executable running outside a `.app` bundle (for
/// example a standalone or service binary such as `~/.local/bin/goat2-host`) has neither a
/// configured helper nor a direct `cua-driver` binary.
pub(crate) fn format_non_bundled_driver_missing_diagnostic(
    host_exe: &Path,
    provision_reason: Option<&str>,
) -> String {
    let exe_name = host_exe
        .file_name()
        .and_then(OsStr::to_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("goat2-host");
    let base = format!(
        "{exe_name} is running outside a GOAT 2 app bundle, so no bundled Computer Use helper is available here."
    );
    match provision_reason.map(str::trim).filter(|s| !s.is_empty()) {
        Some(detail) => format!("{base} Direct driver lookup also failed: {detail}"),
        None => base,
    }
}

/// Resolves the active computer use helper (and direct driver when unpackaged) using the
/// process-global stat-fingerprint cache (`DF-102`).
pub(crate) async fn resolve_launch_cached(
    data_dir: &Path,
    host_exe: Option<&Path>,
    helper_env: Option<&OsStr>,
    driver_env: Option<&OsStr>,
    busy: bool,
) -> CachedLaunchResolution {
    static RESOLVE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = RESOLVE_LOCK.lock().await;

    let key = HelperCacheLookupKey {
        data_dir: data_dir.to_path_buf(),
        host_exe: host_exe.map(Path::to_path_buf),
        helper_env: helper_env.map(OsStr::to_os_string),
        driver_env: driver_env.map(OsStr::to_os_string),
        policy: HelperPolicyKey::from_env(),
    };
    let now = std::time::Instant::now();
    let peer_locked = inspect_helper_peer_lock(&data_dir.join(MANAGED_HELPER_DIR)).is_some();
    if let Some(hit) = HELPER_RESOLUTION_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key, busy || peer_locked, now)
    {
        return hit;
    }

    let Some(host_exe_path) = host_exe else {
        return CachedLaunchResolution {
            helper: HelperResolution {
                helper: None,
                diagnostic_reason: None,
            },
            direct_driver: None,
        };
    };

    let (resolved, app_bundle, source_bundle) =
        if let Some(app_bundle) = super::driver::enclosing_bundle(host_exe_path) {
            let app_for_scan = app_bundle.clone();
            let verified = tokio::task::spawn_blocking(move || {
                super::driver::find_bundled_helper_with_sigs(&app_for_scan)
            })
            .await
            .ok()
            .flatten();
            let source_bundle = verified.as_ref().map(|v| v.helper.app.clone());
            let (bundled, preverified) = match verified {
                Some(v) => (
                    Some(v.helper),
                    PreverifiedSignatures {
                        app_sig: v.app_sig,
                        source_sig: Some(v.source_sig),
                        source_verified_requirement: Some(v.verified_requirement),
                    },
                ),
                None => (None, PreverifiedSignatures::default()),
            };
            let helper = resolve_packaged_helper_with_preverified(
                PackagedHelperInput {
                    app_bundle: app_bundle.clone(),
                    bundled,
                    data_dir,
                    busy,
                },
                &MacInstallerOps,
                preverified,
            )
            .await;
            (
                CachedLaunchResolution {
                    helper,
                    direct_driver: None,
                },
                Some(app_bundle),
                source_bundle,
            )
        } else {
            let helper_env_owned = helper_env
                .filter(|v| !v.is_empty())
                .map(OsStr::to_os_string);
            let helper = match helper_env_owned {
                Some(p) => tokio::task::spawn_blocking(move || HelperApp::at(Path::new(&p)))
                    .await
                    .ok()
                    .flatten(),
                None => None,
            };
            let (direct_driver, diagnostic_reason) = if helper.is_some() {
                (None, None)
            } else {
                let (direct_driver, provision_reason) = resolve_direct_driver_with_ops(
                    data_dir,
                    host_exe_path,
                    driver_env,
                    super::provision::TargetPlatform::current(),
                    super::provision::auto_install_enabled_from_env(),
                    &super::provision::SystemProvisionOps,
                )
                .await;
                let diagnostic_reason = if direct_driver.is_none() {
                    Some(format_non_bundled_driver_missing_diagnostic(
                        host_exe_path,
                        provision_reason.as_deref(),
                    ))
                } else {
                    provision_reason
                };
                (direct_driver, diagnostic_reason)
            };
            (
                CachedLaunchResolution {
                    helper: HelperResolution {
                        helper,
                        diagnostic_reason,
                    },
                    direct_driver,
                },
                None,
                None,
            )
        };

    let fps = collect_resolution_fingerprints(
        data_dir,
        Some(host_exe_path),
        app_bundle.as_deref(),
        source_bundle.as_deref(),
        &resolved,
        helper_env,
    );
    let peer_locked_after = inspect_helper_peer_lock(&data_dir.join(MANAGED_HELPER_DIR)).is_some();
    HELPER_RESOLUTION_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .put(
            key,
            resolved.clone(),
            fps,
            busy || peer_locked_after,
            std::time::Instant::now(),
        );
    resolved
}

// ============================================================================
// Shared Helper Service Manager & `openSession` Multiplexing (`DF-106`)
// ============================================================================

/// Timeout for service-mode `hello`, `openSession`, `stopSession`, `closeSession` RPCs.
const SHARED_SERVICE_RPC_TIMEOUT: Duration = Duration::from_secs(5);

/// Bounded timeout for best-effort `closeSession` when sibling sessions remain active.
const SHARED_SERVICE_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Maximum bytes read for a single `SessionSocket` handshake line (`challenge` / `attached`).
#[cfg(unix)]
const SESSION_SOCKET_HANDSHAKE_LINE_MAX: usize = 4096;

/// Session attachment coordinates returned by `openSession` on a shared `GOAT Computer Use.app`
/// service process (`DF-106`, matching `AgentSessions.swift` + `SessionSocket.swift`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSessionDescriptor {
    pub session_id: String,
    pub socket_path: PathBuf,
    pub launch: String,
    pub token: String,
    pub service_pid: u32,
    pub generation: u64,
    pub executable: PathBuf,
    pub bundle_id: String,
    pub features: Vec<String>,
}

/// Metadata returned in `{"type":"attached",...}` after authenticating a session socket channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedSessionInfo {
    pub channel: String,
    pub service_pid: u32,
    pub driver_pid: Option<u32>,
    pub generation: u64,
    pub bundle_id: Option<String>,
}

/// Reads one `\n`-terminated UTF-8 line from `reader` bounded to `max_bytes` so a misbehaving
/// helper can never cause unbounded memory allocation (`MAX_LINE` guard).
async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, String> {
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::new();
    let mut limited = reader.take((max_bytes + 1) as u64);
    let n = limited
        .read_until(b'\n', &mut buf)
        .await
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes || (!buf.ends_with(b"\n") && buf.len() >= max_bytes) {
        return Err(format!("response line exceeded {max_bytes} bytes"));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| format!("response line was not valid UTF-8: {e}"))
}

/// Live stdio JSON-RPC connection to a single service-mode helper process.
struct HelperServiceClient {
    executable: PathBuf,
    bundle_id: String,
    generation: u64,
    hello: HelperHello,
    child: tokio::process::Child,
    stdin: Option<tokio::process::ChildStdin>,
    stdout: BufReader<tokio::process::ChildStdout>,
    stderr_task: Option<tokio::task::JoinHandle<Option<String>>>,
    next_id: u64,
    invalidated: std::sync::Arc<std::sync::atomic::AtomicBool>,
    service_alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    _peer_lock: Option<HelperPeerLockGuard>,
}

/// RAII guard armed across an in-flight stdio JSON-RPC request. If the request future is dropped
/// or cancelled mid-await (after writing to stdin and before reading the matching reply), the
/// guard marks the stdio connection invalidated so subsequent callers never reuse a desynced pipe
/// or block on `closeSession` against a stalled helper (C-Gate R3).
struct InFlightRpcGuard {
    invalidated: std::sync::Arc<std::sync::atomic::AtomicBool>,
    service_alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    armed: bool,
}

impl InFlightRpcGuard {
    fn arm(
        invalidated: std::sync::Arc<std::sync::atomic::AtomicBool>,
        service_alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        Self {
            invalidated,
            service_alive,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for InFlightRpcGuard {
    fn drop(&mut self) {
        if self.armed {
            self.invalidated
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.service_alive
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

impl Drop for HelperServiceClient {
    fn drop(&mut self) {
        self.service_alive
            .store(false, std::sync::atomic::Ordering::SeqCst);
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
    }
}

impl HelperServiceClient {
    async fn spawn(
        app: &HelperApp,
        generation: u64,
        service_alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Self, String> {
        let peer_lock = if app.source == HelperSource::Installed {
            app.app.parent().and_then(|root| {
                acquire_helper_peer_lock(root, None, Some("goat2-host-service")).ok()
            })
        } else {
            None
        };
        let mut command = helper_command(&app.executable);
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
            .map_err(|e| format!("failed to start shared helper service: {e}"))?;
        // Drain stderr continuously from spawn so the OS pipe buffer never fills and deadlocks
        // the shared helper service (C-Gate P1).
        let stderr_task = spawn_stderr_drain(child.stderr.take());
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = finish_stderr_drain(stderr_task).await;
            return Err("shared helper stdin unavailable".to_owned());
        };
        let Some(stdout) = child.stdout.take() else {
            drop(stdin);
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = finish_stderr_drain(stderr_task).await;
            return Err("shared helper stdout unavailable".to_owned());
        };
        let mut reader = BufReader::new(stdout);
        let deadline = tokio::time::Instant::now() + SHARED_SERVICE_RPC_TIMEOUT;
        let greeting_res =
            tokio::time::timeout_at(deadline, read_bounded_line(&mut reader, MAX_LINE)).await;
        let greeting_line = match greeting_res {
            Ok(Ok(Some(line))) => line,
            Ok(Ok(None)) => {
                drop(stdin);
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = finish_stderr_drain(stderr_task).await;
                return Err("shared helper service closed stdout before hello".to_owned());
            }
            Ok(Err(e)) => {
                drop(stdin);
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = finish_stderr_drain(stderr_task).await;
                return Err(format!("shared helper service hello read failed: {e}"));
            }
            Err(_) => {
                drop(stdin);
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = finish_stderr_drain(stderr_task).await;
                return Err("shared helper service hello timed out".to_owned());
            }
        };
        let hello = match parse_greeting_line(greeting_line.trim(), &app.bundle_id)
            .map_err(|e| e.to_string())
            .and_then(|h| {
                require_goat2_helper_features(&h)?;
                Ok(h)
            }) {
            Ok(h) => h,
            Err(err) => {
                drop(stdin);
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = finish_stderr_drain(stderr_task).await;
                return Err(err);
            }
        };
        service_alive.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(Self {
            executable: app.executable.clone(),
            bundle_id: app.bundle_id.clone(),
            generation,
            hello,
            child,
            stdin: Some(stdin),
            stdout: reader,
            stderr_task: Some(stderr_task),
            next_id: 0,
            invalidated: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            service_alive,
            _peer_lock: peer_lock,
        })
    }

    fn is_invalidated(&self) -> bool {
        self.invalidated.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn is_alive(&mut self) -> bool {
        if self.is_invalidated() {
            self.service_alive
                .store(false, std::sync::atomic::Ordering::SeqCst);
            return false;
        }
        let alive = matches!(self.child.try_wait(), Ok(None));
        if !alive {
            self.service_alive
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        alive
    }

    async fn request_with_timeout(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        if self.is_invalidated() {
            return Err(format!("shared helper client invalidated before {method}"));
        }
        self.next_id = self.next_id.saturating_add(1);
        let req_id = format!("svc-{}", self.next_id);
        let line = json!({
            "id": req_id,
            "method": method,
            "params": params,
        });
        let payload = format!("{line}\n");
        let deadline = tokio::time::Instant::now() + timeout;
        // Arm before writing to stdin so dropping/cancelling this future mid-await marks the
        // client invalidated and `service_alive = false` immediately.
        let mut in_flight =
            InFlightRpcGuard::arm(self.invalidated.clone(), self.service_alive.clone());
        let outcome = tokio::time::timeout_at(deadline, async {
            let stdin = self
                .stdin
                .as_mut()
                .ok_or_else(|| (true, format!("shared helper stdin closed before {method}")))?;
            stdin
                .write_all(payload.as_bytes())
                .await
                .map_err(|e| (true, format!("shared helper write {method}: {e}")))?;
            stdin
                .flush()
                .await
                .map_err(|e| (true, format!("shared helper flush {method}: {e}")))?;
            loop {
                let raw = match read_bounded_line(&mut self.stdout, MAX_LINE).await {
                    Ok(Some(line)) => line,
                    Ok(None) => {
                        return Err((
                            true,
                            format!("shared helper closed stdout while awaiting {method}"),
                        ));
                    }
                    Err(e) => {
                        return Err((true, format!("shared helper read {method}: {e}")));
                    }
                };
                let Ok(value) = serde_json::from_str::<Value>(raw.trim()) else {
                    continue;
                };
                if value.get("id").and_then(Value::as_str) != Some(req_id.as_str()) {
                    // Unsolicited notification (e.g. `sessionDriverExited`); keep reading.
                    continue;
                }
                if let Some(err) = value.get("error") {
                    let msg = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("helper service error");
                    // Structured JSON-RPC error keeps stream framing intact (do not invalidate).
                    return Err((false, format!("{method} failed: {msg}")));
                }
                return Ok(value.get("result").cloned().unwrap_or(Value::Null));
            }
        })
        .await;
        match outcome {
            Ok(Ok(val)) => {
                in_flight.disarm();
                Ok(val)
            }
            Ok(Err((fatal, msg))) => {
                if !fatal {
                    in_flight.disarm();
                }
                Err(msg)
            }
            Err(_) => {
                // Keep `in_flight` armed so dropping it invalidates the client and prevents a late
                // reply from desynchronizing subsequent RPCs.
                Err(format!("shared helper RPC {method} timed out"))
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.request_with_timeout(method, params, SHARED_SERVICE_RPC_TIMEOUT)
            .await
    }

    async fn open_session(
        &mut self,
        session_id: &str,
        token: &str,
        manifest_path: &Path,
        environment: &[(String, String)],
    ) -> Result<AgentSessionDescriptor, String> {
        let env_list: Vec<Value> = environment
            .iter()
            .map(|(name, value)| json!({ "name": name, "value": value }))
            .collect();
        let result = self
            .request(
                "openSession",
                json!({
                    "sessionId": session_id,
                    "token": token,
                    "capabilityManifestPath": manifest_path.to_string_lossy(),
                    "environment": env_list,
                }),
            )
            .await?;
        let socket_path = result
            .get("socketPath")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "openSession reply missing socketPath".to_owned())?;
        let launch = result
            .get("launch")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "openSession reply missing launch token".to_owned())?;
        let service_pid = result
            .get("servicePid")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok())
            .unwrap_or(self.hello.pid);
        Ok(AgentSessionDescriptor {
            session_id: session_id.to_owned(),
            socket_path: PathBuf::from(socket_path),
            launch: launch.to_owned(),
            token: token.to_owned(),
            service_pid,
            generation: self.generation,
            executable: self.executable.clone(),
            bundle_id: self.bundle_id.clone(),
            features: self.hello.features.clone(),
        })
    }

    async fn stop_session(&mut self, session_id: &str) -> Result<bool, String> {
        let result = self
            .request("stopSession", json!({ "sessionId": session_id }))
            .await?;
        Ok(result
            .get("stopped")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    async fn close_session_with_timeout(
        &mut self,
        session_id: &str,
        timeout: Duration,
    ) -> Result<(), String> {
        let _ = self
            .request_with_timeout("closeSession", json!({ "sessionId": session_id }), timeout)
            .await?;
        Ok(())
    }

    async fn shutdown(mut self) {
        self.service_alive
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let _ = self.stdin.take();
        if self.is_invalidated()
            || tokio::time::timeout(Duration::from_millis(500), self.child.wait())
                .await
                .is_err()
        {
            let _ = self.child.kill().await;
            let _ = self.child.wait().await;
        }
        if let Some(task) = self.stderr_task.take() {
            let _ = finish_stderr_drain(task).await;
        }
    }
}

struct SharedServiceEntry {
    client: std::sync::Arc<tokio::sync::Mutex<Option<HelperServiceClient>>>,
    executable: PathBuf,
    claims: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    service_alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    generation: u64,
}

impl SharedServiceEntry {
    /// Atomically decrements `claims` and shuts down the underlying `HelperServiceClient` ONLY
    /// when `claims` reaches `0` while holding `self.client.lock()` (eliminating the race where a
    /// failing or closing caller kills a live helper service reused by a concurrent sibling).
    async fn release_claim_and_maybe_shutdown(&self, close_session_id: Option<&str>) {
        let to_shutdown = {
            let mut guard = self.client.lock().await;
            // Decrement `claims` FIRST under `self.client.lock()` so no sibling can increment
            // `claims` concurrently and so the last claim skips `closeSession` completely, going
            // straight to immediate shutdown + peer-lock release (C-Gate R3).
            let prev = self
                .claims
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            if prev <= 1 && self.claims.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                self.service_alive
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                guard.take()
            } else {
                if let (Some(sid), Some(client)) = (close_session_id, guard.as_mut())
                    && !client.is_invalidated()
                {
                    let _ = client
                        .close_session_with_timeout(sid, SHARED_SERVICE_CLOSE_TIMEOUT)
                        .await;
                }
                None
            }
        };
        if let Some(client) = to_shutdown {
            client.shutdown().await;
        }
    }
}

/// RAII guard for a provisional claim taken before awaiting `openSession`. Guarantees that if
/// `open_agent_session` is cancelled or dropped mid-await, the claim is released under
/// `entry.client.lock()` and the helper service + peer lock are never leaked (C-Gate P1).
struct ProvisionalClaimGuard {
    entry: Option<std::sync::Arc<SharedServiceEntry>>,
    session_id: Option<String>,
}

impl ProvisionalClaimGuard {
    fn new(entry: std::sync::Arc<SharedServiceEntry>, session_id: String) -> Self {
        Self {
            entry: Some(entry),
            session_id: Some(session_id),
        }
    }

    fn disarm(&mut self) -> std::sync::Arc<SharedServiceEntry> {
        self.session_id = None;
        self.entry
            .take()
            .expect("provisional claim already disarmed")
    }

    async fn release(mut self, send_close_session: bool) {
        if let Some(entry) = self.entry.take() {
            let sid = if send_close_session {
                self.session_id.take()
            } else {
                self.session_id = None;
                None
            };
            entry.release_claim_and_maybe_shutdown(sid.as_deref()).await;
        }
    }
}

impl Drop for ProvisionalClaimGuard {
    fn drop(&mut self) {
        let Some(entry) = self.entry.take() else {
            return;
        };
        let session_id = self.session_id.take();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                entry
                    .release_claim_and_maybe_shutdown(session_id.as_deref())
                    .await;
            });
        } else {
            let prev = entry
                .claims
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            if prev <= 1 {
                entry
                    .service_alive
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                if let Ok(mut guard) = entry.client.try_lock() {
                    let _ = guard.take();
                }
            }
        }
    }
}

/// Lock-free liveness and emergency-stop control handle for an active shared-service session
/// (`DriverKillHandle` / `CuaDriver::is_child_running`, C-Gate P1).
#[derive(Clone)]
pub struct SharedSessionHandle {
    session_id: String,
    entry: std::sync::Arc<SharedServiceEntry>,
    session_stopped: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl SharedSessionHandle {
    /// True while this session has not been stopped/closed AND the backing shared helper service
    /// is still alive. Never calls `waitid` on a grandchild driver PID.
    pub fn is_alive(&self) -> bool {
        if self
            .session_stopped
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return false;
        }
        if !self
            .entry
            .service_alive
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return false;
        }
        if let Ok(mut guard) = self.entry.client.try_lock()
            && !guard.as_mut().is_some_and(HelperServiceClient::is_alive)
        {
            self.entry
                .service_alive
                .store(false, std::sync::atomic::Ordering::SeqCst);
            return false;
        }
        true
    }

    /// Immediately marks this session stopped and dispatches `stopSession` to the shared helper
    /// service so physical Esc / emergency stop terminates only this session's driver cleanly.
    pub fn stop_now(&self) {
        if self
            .session_stopped
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let entry = self.entry.clone();
        let session_id = self.session_id.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut guard = entry.client.lock().await;
                if let Some(client) = guard.as_mut()
                    && !client.is_invalidated()
                {
                    let _ = client.stop_session(&session_id).await;
                }
            });
        }
    }
}

/// Process-wide manager that shares one live `GOAT Computer Use.app` service per channel
/// (`bundle_id`, `executable`) and multiplexes concurrent agent sessions via `openSession` /
/// `stopSession` / `closeSession` (`DF-106`, mirroring GOAT 1 `ComputerUseHelperService.ts`).
#[derive(Default)]
pub struct HelperServiceManager {
    state: tokio::sync::Mutex<HelperServiceManagerState>,
}

#[derive(Default)]
struct HelperServiceManagerState {
    generation: u64,
    by_bundle: std::collections::HashMap<String, std::sync::Arc<SharedServiceEntry>>,
}

/// One active `openSession` claim on a shared helper service. Closing or dropping the last claim
/// shuts down the underlying helper service process cleanly.
pub struct SharedHelperSessionLease {
    descriptor: AgentSessionDescriptor,
    entry: std::sync::Arc<SharedServiceEntry>,
    session_stopped: std::sync::Arc<std::sync::atomic::AtomicBool>,
    closed: std::sync::atomic::AtomicBool,
}

impl SharedHelperSessionLease {
    pub fn descriptor(&self) -> &AgentSessionDescriptor {
        &self.descriptor
    }

    /// Returns a lock-free liveness and emergency-stop control handle for this session.
    pub fn control_handle(&self) -> SharedSessionHandle {
        SharedSessionHandle {
            session_id: self.descriptor.session_id.clone(),
            entry: self.entry.clone(),
            session_stopped: self.session_stopped.clone(),
        }
    }

    /// True while this session is active and its backing shared helper service is alive.
    pub fn is_alive(&self) -> bool {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        self.control_handle().is_alive()
    }

    /// Ends only this session's running driver without closing sibling sessions on the same
    /// helper service.
    pub async fn stop(&self) -> Result<bool, String> {
        self.session_stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(false);
        }
        let mut guard = self.entry.client.lock().await;
        match guard.as_mut() {
            Some(client) if !client.is_invalidated() => {
                client.stop_session(&self.descriptor.session_id).await
            }
            _ => Ok(false),
        }
    }

    /// Closes this session on the helper service and releases its service claim. If this was the
    /// last live claim on the service, the helper service process is shut down cleanly.
    pub async fn close(self) {
        self.close_inner().await;
    }

    async fn close_inner(&self) {
        self.session_stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if self.closed.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        self.entry
            .release_claim_and_maybe_shutdown(Some(&self.descriptor.session_id))
            .await;
    }
}

impl Drop for SharedHelperSessionLease {
    fn drop(&mut self) {
        self.session_stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if self.closed.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let entry = self.entry.clone();
        let session_id = self.descriptor.session_id.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                entry
                    .release_claim_and_maybe_shutdown(Some(&session_id))
                    .await;
            });
        } else {
            let prev = entry
                .claims
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            if prev <= 1 {
                entry
                    .service_alive
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                if let Ok(mut guard) = entry.client.try_lock() {
                    let _ = guard.take();
                }
            }
        }
    }
}

impl HelperServiceManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn global() -> &'static Self {
        static GLOBAL: std::sync::LazyLock<HelperServiceManager> =
            std::sync::LazyLock::new(HelperServiceManager::new);
        &GLOBAL
    }

    /// Opens an authenticated agent session on the shared helper service for `app.bundle_id`.
    /// Concurrent callers targeting the same `(bundle_id, executable)` share one live service
    /// process; a replaced executable starts a fresh generation without killing claims on the old
    /// service.
    pub async fn open_agent_session(
        &self,
        app: &HelperApp,
        manifest_path: &Path,
        environment: &[(String, String)],
    ) -> Result<SharedHelperSessionLease, String> {
        let entry = {
            let mut state = self.state.lock().await;
            let reuse = match state.by_bundle.get(&app.bundle_id) {
                Some(existing) if existing.executable == app.executable => {
                    let mut guard = existing.client.lock().await;
                    if guard.as_mut().is_some_and(HelperServiceClient::is_alive) {
                        existing
                            .claims
                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        Some(existing.clone())
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(existing) = reuse {
                existing
            } else {
                state.generation = state.generation.saturating_add(1);
                let gen_id = state.generation;
                let service_alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let client = HelperServiceClient::spawn(app, gen_id, service_alive.clone()).await?;
                let created = std::sync::Arc::new(SharedServiceEntry {
                    client: std::sync::Arc::new(tokio::sync::Mutex::new(Some(client))),
                    executable: app.executable.clone(),
                    claims: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(1)),
                    service_alive,
                    generation: gen_id,
                });
                state
                    .by_bundle
                    .insert(app.bundle_id.clone(), created.clone());
                created
            }
        };

        let session_id = format!("s-{}", uuid::Uuid::new_v4().simple());
        // 64 hex chars (>= 32 bytes required by `main.swift:654`).
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        // RAII guard ensures mid-await cancellation/drop releases the provisional claim and peer
        // lock under `entry.client.lock()` without ever killing a live sibling's service.
        let mut provisional = ProvisionalClaimGuard::new(entry.clone(), session_id.clone());
        let opened = {
            let mut guard = entry.client.lock().await;
            match guard.as_mut() {
                Some(client) => {
                    if client.is_alive() {
                        client
                            .open_session(&session_id, &token, manifest_path, environment)
                            .await
                    } else {
                        Err("shared helper service closed before openSession".to_owned())
                    }
                }
                None => Err("shared helper service closed before openSession".to_owned()),
            }
        };
        match opened {
            Ok(descriptor) => {
                let entry = provisional.disarm();
                Ok(SharedHelperSessionLease {
                    descriptor,
                    entry,
                    session_stopped: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    closed: std::sync::atomic::AtomicBool::new(false),
                })
            }
            Err(err) => {
                provisional.release(false).await;
                Err(err)
            }
        }
    }

    /// Number of active session claims currently held for `bundle_id` (diagnostic / tests).
    pub async fn active_claims(&self, bundle_id: &str) -> usize {
        let state = self.state.lock().await;
        state
            .by_bundle
            .get(bundle_id)
            .map(|e| e.claims.load(std::sync::atomic::Ordering::SeqCst))
            .unwrap_or(0)
    }

    /// Generation number of the current shared helper service for `bundle_id` (diagnostic / tests).
    pub async fn current_generation(&self, bundle_id: &str) -> Option<u64> {
        let state = self.state.lock().await;
        state.by_bundle.get(bundle_id).map(|e| e.generation)
    }
}

/// Reads a single newline-terminated JSON line from `stream` one byte at a time so any subsequent
/// MCP or overlay frames arriving on the same socket are never over-buffered (`SessionSocket.swift`).
#[cfg(unix)]
async fn read_handshake_json_line(
    stream: &mut tokio::net::UnixStream,
    deadline: tokio::time::Instant,
) -> Result<Value, String> {
    use tokio::io::AsyncReadExt;
    let mut line = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    tokio::time::timeout_at(deadline, async {
        loop {
            let n = stream
                .read(&mut byte)
                .await
                .map_err(|e| format!("session socket read: {e}"))?;
            if n == 0 {
                return Err("session socket closed during handshake".to_owned());
            }
            if byte[0] == b'\n' {
                break;
            }
            line.push(byte[0]);
            if line.len() > SESSION_SOCKET_HANDSHAKE_LINE_MAX {
                return Err("session socket handshake line exceeded limit".to_owned());
            }
        }
        serde_json::from_slice::<Value>(&line)
            .map_err(|e| format!("invalid session socket handshake JSON: {e}"))
    })
    .await
    .map_err(|_| "session socket handshake timed out".to_owned())?
}

/// Connects to an opened helper service session socket and completes the challenge-response
/// authentication for `channel` (`"mcp"` or `"overlay"`, matching `SessionSocket.swift` +
/// `main.swift:689-733`).
#[cfg(unix)]
pub async fn attach_session_channel(
    descriptor: &AgentSessionDescriptor,
    channel: &str,
    timeout: Duration,
) -> Result<(tokio::net::UnixStream, AttachedSessionInfo), String> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut stream = tokio::time::timeout_at(
        deadline,
        tokio::net::UnixStream::connect(&descriptor.socket_path),
    )
    .await
    .map_err(|_| "timed out connecting to helper session socket".to_owned())?
    .map_err(|e| format!("failed to connect to helper session socket: {e}"))?;

    let challenge = read_handshake_json_line(&mut stream, deadline).await?;
    if challenge.get("type").and_then(Value::as_str) != Some("challenge")
        || challenge.get("protocol").and_then(Value::as_u64) != Some(HELPER_PROTOCOL_VERSION)
    {
        return Err(format!("unexpected session socket challenge: {challenge}"));
    }

    let auth = json!({
        "session": descriptor.session_id,
        "launch": descriptor.launch,
        "token": descriptor.token,
        "channel": channel,
    });
    let auth_line = format!("{auth}\n");
    tokio::time::timeout_at(deadline, async {
        stream
            .write_all(auth_line.as_bytes())
            .await
            .map_err(|e| format!("failed to write session auth: {e}"))?;
        stream
            .flush()
            .await
            .map_err(|e| format!("failed to flush session auth: {e}"))
    })
    .await
    .map_err(|_| "timed out writing session auth".to_owned())??;

    let reply = read_handshake_json_line(&mut stream, deadline).await?;
    match reply.get("type").and_then(Value::as_str) {
        Some("attached") => {
            let attached_channel = reply
                .get("channel")
                .and_then(Value::as_str)
                .unwrap_or(channel)
                .to_owned();
            if attached_channel != channel {
                return Err(format!(
                    "session socket attached wrong channel '{attached_channel}' (expected '{channel}')"
                ));
            }
            let service_pid = reply
                .get("servicePid")
                .and_then(Value::as_u64)
                .and_then(|p| u32::try_from(p).ok())
                .unwrap_or(descriptor.service_pid);
            let driver_pid = reply
                .get("driverPid")
                .and_then(Value::as_u64)
                .and_then(|p| u32::try_from(p).ok())
                .filter(|&p| p > 0);
            let generation = reply
                .get("generation")
                .and_then(Value::as_u64)
                .unwrap_or(descriptor.generation);
            let bundle_id = reply
                .get("bundleId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Ok((
                stream,
                AttachedSessionInfo {
                    channel: attached_channel,
                    service_pid,
                    driver_pid,
                    generation,
                    bundle_id,
                },
            ))
        }
        Some("refused") => {
            let reason = reply
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let msg = reply.get("message").and_then(Value::as_str);
            match msg {
                Some(m) => Err(format!("session socket refused ({reason}): {m}")),
                None => Err(format!("session socket refused ({reason})")),
            }
        }
        _ => Err(format!("unexpected session socket reply: {reply}")),
    }
}

/// Resolves the active computer use helper for a host with zero legacy fallback:
/// 1. Packaged host:
///    - GOAT 2's bundled helper (`<app>/Contents/Helpers/*.app`) installed atomically at
///      `<dataDir>/computer-use-helper/GOAT Computer Use.app` (for Developer ID builds), or run in
///      place (`Bundled`) for ad-hoc dev builds / busy-or-error fallback.
///    - If GOAT 2's own helper is missing or unusable, fails closed with an actionable diagnostic
///      and never scans or adopts legacy helper directories.
/// 2. Unpackaged host: `GOAT2_CUA_HELPER` if set and valid.
///
/// Serialized per process and backed by the stat-fingerprint cache so concurrent status checks and
/// engine starts never trigger subprocess storms or race installer directories.
pub async fn resolve_helper(
    data_dir: &Path,
    host_exe: Option<&Path>,
    _home_dir: Option<&Path>,
    helper_env: Option<&OsStr>,
    busy: bool,
) -> HelperResolution {
    resolve_launch_cached(data_dir, host_exe, helper_env, None, busy)
        .await
        .helper
}

/// What [resolve_packaged_helper] needs about a packaged host.
pub struct PackagedHelperInput<'a> {
    /// The enclosing GOAT 2 `.app`.
    pub app_bundle: PathBuf,
    /// GOAT 2's own helper in `Contents/Helpers/`, if the bundle has one.
    pub bundled: Option<HelperApp>,
    pub data_dir: &'a Path,
    pub busy: bool,
}

/// Packaged-host resolution order: GOAT 2's own helper (managed install or bundled in place).
/// When GOAT 2's bundled helper is missing or fails verification, fails closed with an actionable
/// diagnostic and never falls back to legacy helper paths.
pub async fn resolve_packaged_helper(
    input: PackagedHelperInput<'_>,
    installer_ops: &dyn InstallerOps,
) -> HelperResolution {
    resolve_packaged_helper_with_preverified(input, installer_ops, PreverifiedSignatures::default())
        .await
}

pub(crate) async fn resolve_packaged_helper_with_preverified(
    input: PackagedHelperInput<'_>,
    installer_ops: &dyn InstallerOps,
    preverified: PreverifiedSignatures,
) -> HelperResolution {
    let mut notes = Vec::new();

    if let Some(bundled) = input.bundled {
        let managed_root = input.data_dir.join(MANAGED_HELPER_DIR);
        let install_input = HelperInstallInput {
            app: input.app_bundle,
            source: bundled.app.clone(),
            bundle_id: bundled.bundle_id.clone(),
            root: managed_root.clone(),
            busy: input.busy,
        };
        // `DF-703`: a valid bundled helper inside `Contents/Helpers/GOAT 2 Computer Use*.app`
        // runs directly in place (`HelperSource::Bundled`) without duplicating into
        // `<dataDir>/computer-use-helper/generations/`. Managed copy is reserved for headless /
        // explicit opt-in fallback.
        if !force_managed_helper_copy_from_env() {
            match verify_bundled_source(&install_input, installer_ops, preverified).await {
                Ok(verified) => {
                    if verified.app_sig.team_id.is_some()
                        && (!is_valid_cdhash(&verified.source_sig.cdhash)
                            || !installer_ops.driver_version_ok(&install_input.source).await)
                    {
                        notes.push(format!(
                            "{} in GOAT 2 is not signed by team {} as {} with the pinned driver.",
                            verified.app_name, GOAT_DEVELOPER_ID_TEAM, install_input.bundle_id
                        ));
                    } else {
                        let _ =
                            cleanup_legacy_managed_helper(&managed_root, input.busy, installer_ops);
                        if let Some(note) = verified.gatekeeper_note {
                            notes.push(note);
                        }
                        let diagnostic_reason = (!notes.is_empty()).then(|| notes.join("; "));
                        return HelperResolution {
                            helper: Some(HelperApp {
                                source: HelperSource::Bundled,
                                ..bundled
                            }),
                            diagnostic_reason,
                        };
                    }
                }
                Err(message) => notes.push(message),
            }
        } else {
            // Legacy opt-in managed-copy path (`GOAT2_FORCE_MANAGED_HELPER_COPY=1`): retained
            // strictly for explicit opt-in/headless fallback; default DF-703 packaged hosts run
            // `HelperSource::Bundled` in-place above and never fall through here.
            tracing::warn!(
                target: "goat2_host::cua::helper",
                env = FORCE_MANAGED_HELPER_COPY_ENV,
                "legacy managed helper copy opt-in enabled; prefer DF-703 in-place bundled helper"
            );
            match install_managed_helper_with_preverified(
                &install_input,
                installer_ops,
                preverified,
            )
            .await
            {
                HelperInstallResult::Found { path, source, note } => {
                    if let Some(note) = note {
                        notes.push(note);
                    }
                    let diagnostic_reason = (!notes.is_empty()).then(|| notes.join("; "));
                    if path == bundled.app {
                        return HelperResolution {
                            helper: Some(HelperApp { source, ..bundled }),
                            diagnostic_reason,
                        };
                    }
                    if let Some(executable) = installer_ops.resolve_executable(&path).await {
                        return HelperResolution {
                            helper: Some(HelperApp {
                                app: path,
                                executable,
                                bundle_id: bundled.bundle_id,
                                source,
                            }),
                            diagnostic_reason,
                        };
                    }
                    // Managed copy lost its executable: fail closed unless bundled source itself
                    // verifies cleanly, never falling back blindly.
                    notes.push("installed helper executable was missing".into());
                }
                HelperInstallResult::Unusable { message } => notes.push(message),
            }
        }
    } else {
        notes.push(
            "GOAT 2 is missing its bundled GOAT 2 Computer Use helper in Contents/Helpers; reinstall a complete GOAT 2 build."
                .into(),
        );
    }

    HelperResolution {
        helper: None,
        diagnostic_reason: (!notes.is_empty()).then(|| notes.join("; ")),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;

    use super::*;

    /// G36 live: a real helper answers its own grants without prompting.
    #[tokio::test]
    #[ignore = "real macOS: needs GOAT2_CUA_HELPER (a built GOAT 2 Computer Use .app)"]
    async fn a_helper_answers_its_own_grants() {
        let app = std::env::var_os(super::super::driver::HELPER_ENV).expect("GOAT2_CUA_HELPER");
        let app = HelperApp::at(Path::new(&app)).expect("a signed GOAT 2 helper");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let grants = grants(&app, false, deadline).await.expect("grants");
        eprintln!("grants: {grants:?}");
    }

    #[test]
    fn greeting_parser_requires_protocol_1_and_matching_bundle_id() {
        let ok = parse_greeting_line(
            r#"{"type":"hello","protocol":1,"pid":123,"bundleId":"si.goat.goat2.nightly.computer-use"}"#,
            "si.goat.goat2.nightly.computer-use",
        )
        .unwrap();
        assert_eq!(ok.pid, 123);
        assert_eq!(ok.bundle_id, "si.goat.goat2.nightly.computer-use");

        // Wrong protocol version rejected.
        assert!(matches!(
            parse_greeting_line(
                r#"{"type":"hello","protocol":2,"pid":123,"bundleId":"si.goat.goat2.nightly.computer-use"}"#,
                "si.goat.goat2.nightly.computer-use",
            ),
            Err(HelperProbeError::InvalidHello(_))
        ));
        // Missing protocol rejected.
        assert!(matches!(
            parse_greeting_line(
                r#"{"type":"hello","pid":123,"bundleId":"si.goat.goat2.nightly.computer-use"}"#,
                "si.goat.goat2.nightly.computer-use",
            ),
            Err(HelperProbeError::InvalidHello(_))
        ));
        // Bundle ID mismatch rejected.
        assert!(matches!(
            parse_greeting_line(
                r#"{"type":"hello","protocol":1,"pid":123,"bundleId":"com.evil.helper"}"#,
                "si.goat.goat2.nightly.computer-use",
            ),
            Err(HelperProbeError::InvalidHello(_))
        ));
        // Explicit refusal parsed cleanly.
        assert!(matches!(
            parse_greeting_line(
                r#"{"type":"refused","reason":"untrusted_parent","message":"not team U9ATA49N28"}"#,
                "si.goat.goat2.nightly.computer-use",
            ),
            Err(HelperProbeError::Refused { ref reason, .. }) if reason == "untrusted_parent"
        ));
    }

    // ---- Zero legacy fallback & atomic installer tests ----

    /// GOAT 2's helper hello features (`main.swift` runService with frame capture available).
    fn goat2_features() -> Vec<String> {
        [
            "watch",
            "frames",
            "framesPrivacy",
            "captureCheck",
            "sessions",
            "overlayAck",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    #[test]
    fn goat2_helper_features_name_what_an_older_generation_lacks() {
        assert!(missing_goat2_helper_features(&goat2_features()).is_empty());
        // GOAT 2's helper without frame capture: no frames, so framesPrivacy is not required.
        let no_frames = ["watch", "sessions", "overlayAck"]
            .map(str::to_owned)
            .to_vec();
        assert!(missing_goat2_helper_features(&no_frames).is_empty());
        // An older generation lacking overlayAck and framesPrivacy is rejected.
        let legacy = ["watch", "frames", "captureCheck", "sessions"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(
            missing_goat2_helper_features(&legacy),
            vec!["overlayAck", "framesPrivacy"]
        );
        assert_eq!(
            missing_goat2_helper_features(&[]),
            vec!["sessions", "overlayAck"]
        );
        assert_eq!(
            hello_features(&json!({"features": ["watch", 3, null, "sessions"]})),
            vec!["watch".to_owned(), "sessions".to_owned()]
        );
        assert!(hello_features(&json!({"features": "watch"})).is_empty());
    }

    #[test]
    fn greeting_parser_keeps_the_hello_features() {
        let hello = parse_greeting_line(
            r#"{"type":"hello","protocol":1,"pid":5,"bundleId":"si.goat.goat2.computer-use","features":["watch","sessions","overlayAck"]}"#,
            "si.goat.goat2.computer-use",
        )
        .unwrap();
        assert_eq!(hello.features, ["watch", "sessions", "overlayAck"]);
        assert!(require_goat2_helper_features(&hello).is_ok());
    }

    /// Zero legacy fallback: packaged hosts use only GOAT 2's own helper bundle.
    #[tokio::test]
    async fn goat2_own_helper_resolves_without_legacy_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen1".into(),
                team: None,
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let bundled = HelperApp {
            app: source.clone(),
            executable: source.join("Contents/MacOS/GOAT Computer Use"),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            source: HelperSource::Bundled,
        };
        let data = dir.path().join("data");
        let resolution = resolve_packaged_helper(
            PackagedHelperInput {
                app_bundle: app,
                bundled: Some(bundled),
                data_dir: &data,
                busy: false,
            },
            &FakeInstallerOps::new(None),
        )
        .await;
        let helper = resolution.helper.expect("GOAT 2 helper");
        assert_eq!(helper.source, HelperSource::Bundled);
        assert_eq!(helper.app, source);
        assert_eq!(resolution.diagnostic_reason, None);
    }

    /// Negative zero-fallback test: when a packaged build is missing its own bundled helper, it
    /// fails closed with an actionable diagnostic and NEVER scans or executes legacy helper paths
    /// under `~/.goat/desktop*/userdata/computer-use-helper/`.
    #[tokio::test]
    async fn packaged_host_missing_bundled_helper_fails_closed_and_never_touches_legacy_paths() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let marker = dir.path().join("legacy-executed.marker");

        // Plant plausible legacy helper bundles at both historical v1 paths with executable traps.
        for rel in [
            ".goat/desktop-nightly/userdata/computer-use-helper/GOAT Computer Use.app",
            ".goat/desktop/userdata/computer-use-helper/GOAT Computer Use.app",
        ] {
            let legacy_bundle = home.join(rel);
            let macos = legacy_bundle.join("Contents/MacOS");
            let driver_dir = legacy_bundle.join("Contents/Resources/cua-driver");
            std::fs::create_dir_all(&macos).unwrap();
            std::fs::create_dir_all(&driver_dir).unwrap();
            #[cfg(unix)]
            {
                let trap = format!("#!/bin/sh\necho touched >> {:?}\nexit 0\n", marker);
                super::super::test_script::write_fake_executable(
                    &macos.join("GOAT Computer Use"),
                    &trap,
                );
                super::super::test_script::write_fake_executable(
                    &driver_dir.join("cua-driver"),
                    &trap,
                );
            }
            #[cfg(not(unix))]
            {
                std::fs::write(macos.join("GOAT Computer Use"), b"legacy").unwrap();
                std::fs::write(driver_dir.join("cua-driver"), b"legacy").unwrap();
            }
        }

        let app = dir.path().join("GOAT 2.app");
        let host_exe = app.join("Contents/Resources/bin/goat2-host");
        std::fs::create_dir_all(host_exe.parent().unwrap()).unwrap();
        std::fs::write(&host_exe, b"host").unwrap();
        let data = dir.path().join("data");

        // Direct packaged-helper call fails closed with actionable diagnostic.
        let direct = resolve_packaged_helper(
            PackagedHelperInput {
                app_bundle: app.clone(),
                bundled: None,
                data_dir: &data,
                busy: false,
            },
            &FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM)),
        )
        .await;
        assert_eq!(direct.helper, None);
        let note = direct
            .diagnostic_reason
            .as_deref()
            .expect("missing bundled helper must report actionable diagnostic");
        assert!(
            note.contains("Contents/Helpers") && note.contains("reinstall"),
            "{note}"
        );

        // Full resolve_helper call passing the legacy home directory also fails closed and never
        // executes any legacy binary.
        let resolved = resolve_helper(&data, Some(&host_exe), Some(&home), None, false).await;
        assert_eq!(resolved.helper, None);
        assert!(
            resolved
                .diagnostic_reason
                .as_deref()
                .is_some_and(|n| n.contains("Contents/Helpers")),
            "{resolved:?}"
        );
        assert!(
            !marker.exists(),
            "legacy helper paths must never be executed"
        );
    }

    /// Negative zero-fallback test: when GOAT 2's bundled helper fails signature/policy checks,
    /// packaged resolution fails closed with the refusal diagnostic rather than falling back.
    #[tokio::test]
    async fn packaged_host_with_unusable_bundled_helper_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "badteam1".into(),
                team: Some("EVIL123456".into()),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let bundled = HelperApp {
            app: source.clone(),
            executable: source.join("Contents/MacOS/GOAT Computer Use"),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            source: HelperSource::Bundled,
        };
        let data = dir.path().join("data");
        let resolution = resolve_packaged_helper(
            PackagedHelperInput {
                app_bundle: app,
                bundled: Some(bundled),
                data_dir: &data,
                busy: false,
            },
            &FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM)),
        )
        .await;
        assert_eq!(resolution.helper, None);
        let note = resolution
            .diagnostic_reason
            .as_deref()
            .expect("policy failure diagnostic");
        assert!(note.contains("signature policy"), "{note}");
    }

    struct FakeBundleMeta {
        cdhash: String,
        team: Option<String>,
        bundle_id: String,
        driver: String,
        valid_seal: bool,
    }

    struct FakeInstallerOps {
        app_team: Option<String>,
        versions: Mutex<HashMap<String, String>>,
        downgrade_override: std::sync::atomic::AtomicBool,
        grants_by_cdhash: Mutex<HashMap<String, HelperGrants>>,
        fail_probe_cdhash: Mutex<Option<String>>,
        copy_tamper: Mutex<bool>,
        busy: std::sync::atomic::AtomicBool,
        become_busy_on_probe: std::sync::atomic::AtomicBool,
    }

    impl FakeInstallerOps {
        fn new(app_team: Option<&str>) -> Self {
            Self {
                app_team: app_team.map(str::to_owned),
                versions: Mutex::new(HashMap::new()),
                downgrade_override: std::sync::atomic::AtomicBool::new(false),
                grants_by_cdhash: Mutex::new(HashMap::new()),
                fail_probe_cdhash: Mutex::new(None),
                copy_tamper: Mutex::new(false),
                busy: std::sync::atomic::AtomicBool::new(false),
                become_busy_on_probe: std::sync::atomic::AtomicBool::new(false),
            }
        }

        fn write_fake_bundle(path: &Path, meta: &FakeBundleMeta) {
            std::fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
            std::fs::write(path.join("Contents/MacOS/GOAT Computer Use"), b"bin").unwrap();
            let text = format!(
                "{}|{}|{}|{}|{}\n",
                meta.cdhash,
                meta.team.as_deref().unwrap_or(""),
                meta.bundle_id,
                meta.driver,
                meta.valid_seal
            );
            std::fs::write(path.join("meta.txt"), text).unwrap();
        }

        fn read_meta(path: &Path) -> Option<FakeBundleMeta> {
            let text = std::fs::read_to_string(path.join("meta.txt")).ok()?;
            let parts: Vec<&str> = text.trim().split('|').collect();
            if parts.len() != 5 {
                return None;
            }
            Some(FakeBundleMeta {
                cdhash: parts[0].to_owned(),
                team: (!parts[1].is_empty()).then(|| parts[1].to_owned()),
                bundle_id: parts[2].to_owned(),
                driver: parts[3].to_owned(),
                valid_seal: parts[4] == "true",
            })
        }
    }

    #[async_trait]
    impl InstallerOps for FakeInstallerOps {
        async fn bundle_version(&self, bundle: &Path) -> Option<String> {
            self.versions
                .lock()
                .unwrap()
                .get(&Self::read_meta(bundle)?.cdhash)
                .cloned()
        }
        async fn bundle_display_name(&self, bundle: &Path) -> Option<String> {
            super::super::permissions::read_bundle_display_name(bundle)
        }
        fn allow_downgrade(&self) -> bool {
            self.downgrade_override.load(Ordering::SeqCst)
        }

        async fn signature(&self, bundle: &Path) -> Option<CodeSignatureInfo> {
            if let Some(name) = bundle.file_name().and_then(OsStr::to_str) {
                let app_bundle_id = match name {
                    "GOAT 2 (Dev).app" => Some("si.goat.goat2.dev"),
                    "GOAT 2 (Nightly).app" => Some("si.goat.goat2.nightly"),
                    "GOAT 2.app" => Some("si.goat.goat2"),
                    _ => None,
                };
                if let Some(bundle_id) = app_bundle_id {
                    return Some(CodeSignatureInfo {
                        bundle_id: bundle_id.into(),
                        cdhash: "app001".into(),
                        team_id: self.app_team.clone(),
                    });
                }
            }
            let meta = Self::read_meta(bundle)?;
            Some(CodeSignatureInfo {
                bundle_id: meta.bundle_id,
                cdhash: meta.cdhash,
                team_id: meta.team,
            })
        }

        async fn satisfies(&self, bundle: &Path, requirement: &str) -> bool {
            let Some(meta) = Self::read_meta(bundle) else {
                return false;
            };
            let Some(team) = meta.team else {
                return false;
            };
            meta.valid_seal
                && requirement.contains(&format!("\"{team}\""))
                && requirement.contains(&format!("\"{}\"", meta.bundle_id))
        }

        async fn copy_bundle(&self, from: &Path, to: &Path) -> Result<(), String> {
            let Some(mut meta) = Self::read_meta(from) else {
                return Err("source missing".into());
            };
            if *self.copy_tamper.lock().unwrap() {
                meta.valid_seal = false;
            }
            Self::write_fake_bundle(to, &meta);
            Ok(())
        }

        async fn driver_version_ok(&self, bundle: &Path) -> bool {
            Self::read_meta(bundle).is_some_and(|m| m.driver == pin::DRIVER_VERSION)
        }

        async fn same_driver(&self, a: &Path, b: &Path) -> bool {
            match (Self::read_meta(a), Self::read_meta(b)) {
                (Some(ma), Some(mb)) => ma.driver == mb.driver,
                _ => false,
            }
        }

        async fn probe(&self, bundle: &Path, bundle_id: &str) -> Result<(), String> {
            let meta = Self::read_meta(bundle).ok_or_else(|| "missing".to_owned())?;
            if self.become_busy_on_probe.load(Ordering::SeqCst) {
                self.busy.store(true, Ordering::SeqCst);
            }
            if self.fail_probe_cdhash.lock().unwrap().as_deref() == Some(meta.cdhash.as_str()) {
                return Err("probe refused".into());
            }
            if meta.bundle_id != bundle_id {
                return Err("bundle mismatch".into());
            }
            Ok(())
        }

        async fn grants(&self, bundle: &Path, _bundle_id: &str) -> Option<HelperGrants> {
            let meta = Self::read_meta(bundle)?;
            self.grants_by_cdhash
                .lock()
                .unwrap()
                .get(&meta.cdhash)
                .cloned()
        }

        async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf> {
            Some(bundle.join("Contents/MacOS/GOAT Computer Use"))
        }

        fn is_busy(&self) -> bool {
            self.busy.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn version_order_and_floor_are_monotonic_and_symlink_safe() {
        let versions = [
            "0.69.0-goat.1",
            "0.69.0-goat.2",
            "0.69.0-goat.10",
            "0.69.0",
            "0.70.0-goat.1",
        ];
        for pair in versions.windows(2) {
            assert_eq!(
                compare_helper_versions(pair[0], pair[1]),
                Some(std::cmp::Ordering::Less)
            );
        }
        assert_eq!(compare_helper_versions("1.0", "1.0.0"), None);
        let dir = tempfile::tempdir().unwrap();
        write_version_floor(dir.path(), "0.69.0").unwrap();
        write_version_floor(dir.path(), "0.68.0").unwrap();
        assert_eq!(read_version_floor(dir.path()).as_deref(), Some("0.69.0"));
        write_version_floor(dir.path(), "0.70.0").unwrap();
        assert_eq!(read_version_floor(dir.path()).as_deref(), Some("0.70.0"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            let floor = dir.path().join(HELPER_VERSION_FLOOR_FILE);
            assert_eq!(
                std::fs::metadata(&floor).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let target = dir.path().join("target");
            std::fs::write(&target, "untouched").unwrap();
            std::fs::remove_file(&floor).unwrap();
            symlink(&target, &floor).unwrap();
            assert_eq!(read_version_floor(dir.path()), None);
            assert!(write_version_floor(dir.path(), "1.0.0").is_err());
            assert_eq!(std::fs::read_to_string(target).unwrap(), "untouched");
        }
    }

    #[tokio::test]
    async fn floor_refuses_downgrade_with_or_without_active_and_override_preserves_floor() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/helper.app");
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        let make = |hash: &str| FakeBundleMeta {
            cdhash: hash.into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        };
        FakeInstallerOps::write_fake_bundle(&source, &make("gen1aaa"));
        ops.versions
            .lock()
            .unwrap()
            .insert("gen1aaa".into(), "1.0.0".into());
        write_version_floor(&root, "2.0.0").unwrap();
        let input = HelperInstallInput {
            app,
            source: source.clone(),
            root: root.clone(),
            bundle_id: bundle_id.into(),
            busy: false,
        };
        assert!(
            matches!(install_managed_helper(&input, &ops).await, HelperInstallResult::Unusable { message } if message.contains("Refused helper downgrade"))
        );
        let active = root.join(helper_app_dir_name(None, &source, bundle_id));
        FakeInstallerOps::write_fake_bundle(&active, &make("gen2aaa"));
        ops.versions
            .lock()
            .unwrap()
            .insert("gen2aaa".into(), "2.0.0".into());
        assert!(
            matches!(install_managed_helper(&input, &ops).await, HelperInstallResult::Found { path, note: Some(note), .. } if path == active && note.contains("kept existing"))
        );
        ops.downgrade_override.store(true, Ordering::SeqCst);
        assert!(
            matches!(install_managed_helper(&input, &ops).await, HelperInstallResult::Found { path, .. } if path == active)
        );
        assert_eq!(read_version_floor(&root).as_deref(), Some("2.0.0"));
    }

    #[tokio::test]
    async fn ad_hoc_host_uses_bundled_helper_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        let root = dir.path().join("userdata/computer-use-helper");
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen1".into(),
                team: None,
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let ops = FakeInstallerOps::new(None);
        let result = install_managed_helper(
            &HelperInstallInput {
                app,
                source: source.clone(),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                root: root.clone(),
                busy: false,
            },
            &ops,
        )
        .await;
        assert_eq!(
            result,
            HelperInstallResult::Found {
                path: source,
                source: HelperSource::Bundled,
                note: None,
            }
        );
        assert!(!root.exists(), "ad-hoc host creates no managed install dir");
    }

    /// Review r1 P2: where the installer keeps the installed generation (busy, rejected update),
    /// an older generation that lacks GOAT 2's features (its probe fails) gives way to GOAT 2's
    /// bundled helper in place; the installed copy is left untouched.
    // Generation links (`previous` / `rejected`) are symlinks, written only on Unix.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_older_installed_generation_is_never_kept_in_place_of_the_bundled_helper() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        let root = dir.path().join("userdata/computer-use-helper");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let app_name = helper_app_dir_name(None, &source, bundle_id);
        let active = root.join(&app_name);
        let meta = |cdhash: &str| FakeBundleMeta {
            cdhash: cdhash.into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        };
        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        for (hash, version) in [("old1aaa", "1.0.0"), ("new2bbb", "2.0.0")] {
            ops.versions
                .lock()
                .unwrap()
                .insert(hash.into(), version.into());
        }
        let input = |busy| HelperInstallInput {
            app: app.clone(),
            source: source.clone(),
            bundle_id: bundle_id.into(),
            root: root.clone(),
            busy,
        };
        FakeInstallerOps::write_fake_bundle(&source, &meta("old1aaa"));
        assert_eq!(
            install_managed_helper(&input(false), &ops).await,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );
        // The installed generation is now older than GOAT 2 needs; GOAT 2 ships new2bbb.
        *ops.fail_probe_cdhash.lock().unwrap() = Some("old1aaa".into());
        FakeInstallerOps::write_fake_bundle(&source, &meta("new2bbb"));
        let bundled = |result: HelperInstallResult| match result {
            HelperInstallResult::Found {
                path,
                source: HelperSource::Bundled,
                note: Some(note),
            } => {
                assert_eq!(path, source);
                assert!(note.contains("failed its check (probe refused)"), "{note}");
            }
            other => panic!("expected the bundled helper, got {other:?}"),
        };
        bundled(install_managed_helper(&input(true), &ops).await);
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "old1aaa"
        );
        // A grant-loss rollback leaves the rejected build in generations/ and links it.
        FakeInstallerOps::write_fake_bundle(
            &root.join("generations/new2bbb").join(&app_name),
            &meta("new2bbb"),
        );
        write_generation_link(&root, "rejected", Some("new2bbb")).unwrap();
        assert_eq!(
            read_generation_link(&root, "rejected").as_deref(),
            Some("new2bbb")
        );
        bundled(install_managed_helper(&input(false), &ops).await);
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "old1aaa"
        );
    }

    // Generation links (`previous` / `rejected`) are symlinks, written only on Unix.
    #[cfg(unix)]
    #[tokio::test]
    async fn developer_id_installer_stages_installs_upgrades_and_rolls_back_on_grant_loss() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        let root = dir.path().join("userdata/computer-use-helper");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let active = root.join(helper_app_dir_name(None, &source, bundle_id));

        // Gen 1: signed by U9ATA49N28, holds both grants.
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen1aaa".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        for (hash, version) in [
            ("gen1aaa", "1.0.0"),
            ("gen2bbb", "2.0.0"),
            ("gen3ccc", "3.0.0"),
        ] {
            ops.versions
                .lock()
                .unwrap()
                .insert(hash.into(), version.into());
        }
        ops.grants_by_cdhash.lock().unwrap().insert(
            "gen1aaa".into(),
            HelperGrants {
                accessibility: true,
                screen_recording: true,
                ..Default::default()
            },
        );

        let input = HelperInstallInput {
            app: app.clone(),
            source: source.clone(),
            bundle_id: bundle_id.into(),
            root: root.clone(),
            busy: false,
        };

        // 1. Fresh install into fixed user-data path.
        let r1 = install_managed_helper(&input, &ops).await;
        assert_eq!(
            r1,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "gen1aaa"
        );

        assert_eq!(read_version_floor(&root).as_deref(), Some("1.0.0"));

        // 2. Gen 2 arrives while busy -> keeps running gen1 without swapping!
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen2bbb".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let r_busy = install_managed_helper(
            &HelperInstallInput {
                busy: true,
                ..input.clone()
            },
            &ops,
        )
        .await;
        assert_eq!(
            r_busy,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "gen1aaa"
        );

        // 3. Gen 2 loses Screen Recording -> automatic rollback to gen1 + marked rejected!
        ops.grants_by_cdhash.lock().unwrap().insert(
            "gen2bbb".into(),
            HelperGrants {
                accessibility: true,
                screen_recording: false,
                ..Default::default()
            },
        );
        let r2 = install_managed_helper(&input, &ops).await;
        match r2 {
            HelperInstallResult::Found {
                path,
                source: src,
                note,
            } => {
                assert_eq!(path, active);
                assert_eq!(src, HelperSource::Installed);
                assert!(note.unwrap().contains("rolled back"));
            }
            other => panic!("expected rollback install, got {other:?}"),
        }
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "gen1aaa"
        );
        assert_eq!(
            read_generation_link(&root, "rejected").as_deref(),
            Some("gen2bbb")
        );

        assert_eq!(read_version_floor(&root).as_deref(), Some("1.0.0"));

        // 4. Subsequent run sees gen2bbb is rejected -> keeps gen1aaa with no re-copy.
        let r3 = install_managed_helper(&input, &ops).await;
        assert_eq!(
            r3,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "gen1aaa"
        );

        // 5. Gen 3 preserves both grants -> upgrades cleanly and clears rejected link!
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen3ccc".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        ops.grants_by_cdhash.lock().unwrap().insert(
            "gen3ccc".into(),
            HelperGrants {
                accessibility: true,
                screen_recording: true,
                ..Default::default()
            },
        );
        let r4 = install_managed_helper(&input, &ops).await;
        assert_eq!(
            r4,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "gen3ccc"
        );
        assert_eq!(read_version_floor(&root).as_deref(), Some("3.0.0"));
        assert_eq!(read_generation_link(&root, "rejected"), None);
        assert_eq!(
            read_generation_link(&root, "previous").as_deref(),
            Some("gen1aaa")
        );
    }

    #[tokio::test]
    async fn installer_cleans_staging_and_falls_back_on_tampered_copy_or_probe_failure() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        let root = dir.path().join("userdata/computer-use-helper");
        let bundle_id = "si.goat.goat2.dev.computer-use";

        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen1aaa".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        *ops.copy_tamper.lock().unwrap() = true;

        let input = HelperInstallInput {
            app,
            source: source.clone(),
            bundle_id: bundle_id.into(),
            root: root.clone(),
            busy: false,
        };
        let r = install_managed_helper(&input, &ops).await;
        match r {
            HelperInstallResult::Found {
                path,
                source: src,
                note,
            } => {
                assert_eq!(path, source);
                assert_eq!(src, HelperSource::Bundled);
                assert!(note.unwrap().contains("signature or driver check"));
            }
            other => panic!("expected bundled fallback, got {other:?}"),
        }
        // No leftover .staging-* directories!
        let leftover: Vec<_> = std::fs::read_dir(root.join("generations"))
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert!(leftover.is_empty(), "leftover staging dirs: {leftover:?}");
    }

    #[tokio::test]
    async fn installer_aborts_swap_if_helper_becomes_busy_during_staging() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        let root = dir.path().join("userdata/computer-use-helper");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let active = root.join(helper_app_dir_name(None, &source, bundle_id));

        // Install gen1 first.
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen1aaa".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        let input = HelperInstallInput {
            app,
            source: source.clone(),
            bundle_id: bundle_id.into(),
            root: root.clone(),
            busy: false,
        };
        assert_eq!(
            install_managed_helper(&input, &ops).await,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );

        // Gen2 arrives; helper starts mid-staging (during probe) -> swap must abort cleanly!
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen2bbb".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        ops.become_busy_on_probe.store(true, Ordering::SeqCst);
        let r = install_managed_helper(&input, &ops).await;
        assert_eq!(
            r,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );
        // Active is still gen1aaa and no leftover staging directories remain.
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "gen1aaa"
        );
        let leftover: Vec<_> = std::fs::read_dir(root.join("generations"))
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert!(leftover.is_empty(), "leftover staging dirs: {leftover:?}");
    }

    #[tokio::test]
    async fn installer_refuses_arbitrary_third_party_team_and_ad_hoc_in_strict_or_release_modes() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        let root = dir.path().join("userdata/computer-use-helper");

        // 1. Arbitrary third-party team on host app is refused even if helper matches that evil team.
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "evil1".into(),
                team: Some("EVIL123456".into()),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let evil_ops = FakeInstallerOps::new(Some("EVIL123456"));
        let res = install_managed_helper(
            &HelperInstallInput {
                app: app.clone(),
                source: source.clone(),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                root: root.clone(),
                busy: false,
            },
            &evil_ops,
        )
        .await;
        assert!(
            matches!(res, HelperInstallResult::Unusable { .. }),
            "{res:?}"
        );

        // 2. Ad-hoc dev host app with a bundled source helper carrying an arbitrary third-party team is refused.
        let adhoc_ops = FakeInstallerOps::new(None);
        let res = install_managed_helper(
            &HelperInstallInput {
                app: app.clone(),
                source: source.clone(),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                root: root.clone(),
                busy: false,
            },
            &adhoc_ops,
        )
        .await;
        assert!(
            matches!(res, HelperInstallResult::Unusable { .. }),
            "{res:?}"
        );

        // 3. Non-dev (release/nightly) ad-hoc helper is ALWAYS refused, even under an ad-hoc host.
        for non_dev_helper in [
            "si.goat.goat2.computer-use",
            "si.goat.goat2.nightly.computer-use",
        ] {
            FakeInstallerOps::write_fake_bundle(
                &source,
                &FakeBundleMeta {
                    cdhash: "adhocrel".into(),
                    team: None,
                    bundle_id: non_dev_helper.into(),
                    driver: pin::DRIVER_VERSION.into(),
                    valid_seal: true,
                },
            );
            let res = install_managed_helper(
                &HelperInstallInput {
                    app: app.clone(),
                    source: source.clone(),
                    bundle_id: non_dev_helper.into(),
                    root: root.clone(),
                    busy: false,
                },
                &adhoc_ops,
            )
            .await;
            assert!(
                matches!(res, HelperInstallResult::Unusable { .. }),
                "{non_dev_helper}: {res:?}"
            );
        }

        // 4. Dev signed mode (host signed with U9ATA49N28) REFUSES an ad-hoc bundled dev helper!
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "adhocdev".into(),
                team: None,
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let signed_dev_ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        let res = install_managed_helper(
            &HelperInstallInput {
                app: app.clone(),
                source: source.clone(),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                root: root.clone(),
                busy: false,
            },
            &signed_dev_ops,
        )
        .await;
        assert!(
            matches!(res, HelperInstallResult::Unusable { .. }),
            "{res:?}"
        );

        // 5. Release app signed with U9ATA49N28 REFUSES a `.dev` helper even if U9ATA49N28-signed!
        let release_app = dir.path().join("GOAT 2.app");
        FakeInstallerOps::write_fake_bundle(
            &release_app,
            &FakeBundleMeta {
                cdhash: "relapp01".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: "si.goat.goat2".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "signeddev".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let res = install_managed_helper(
            &HelperInstallInput {
                app: release_app,
                source: source.clone(),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                root: root.clone(),
                busy: false,
            },
            &signed_dev_ops,
        )
        .await;
        assert!(
            matches!(res, HelperInstallResult::Unusable { .. }),
            "{res:?}"
        );

        // 6. A helper bundle ID masquerading as the host app is REFUSED.
        let fake_host = dir.path().join("FakeHost.app");
        FakeInstallerOps::write_fake_bundle(
            &fake_host,
            &FakeBundleMeta {
                cdhash: "fakehost01".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: "si.goat.goat2.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let res = install_managed_helper(
            &HelperInstallInput {
                app: fake_host,
                source,
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                root,
                busy: false,
            },
            &signed_dev_ops,
        )
        .await;
        assert!(
            matches!(res, HelperInstallResult::Unusable { .. }),
            "{res:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_grants_captures_full_fields_and_bounded_stderr_diagnostics() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("fake-grants-helper");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        super::super::test_script::write_fake_executable(
            &exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, sys
sys.stderr.write("grant-probe: accessibility settled after 2 reads\n")
sys.stderr.write("grant-probe: inputMonitoring=false\n")
sys.stderr.flush()
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
line = sys.stdin.readline()
req = json.loads(line)
sys.stdout.write(json.dumps({{
    "id": req["id"],
    "result": {{
        "accessibility": True,
        "screenRecording": True,
        "inputMonitoring": False,
        "settled": True,
        "waitedMs": 45,
        "accessibilityReads": 2,
        "screenRecordingReads": 1,
    }}
}}) + "\n")
sys.stdout.flush()
"#,
                bundle_id = bundle_id,
            ),
        );
        let app = HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::Bundled,
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let grants = probe_grants(&app, false, deadline)
            .await
            .expect("probe_grants succeeds");
        assert!(grants.accessibility);
        assert!(grants.screen_recording);
        assert_eq!(grants.input_monitoring, Some(false));
        assert_eq!(grants.settled, Some(true));
        assert_eq!(grants.waited_ms, Some(45));
        assert_eq!(grants.accessibility_reads, Some(2));
        assert_eq!(grants.screen_recording_reads, Some(1));
        let stderr = grants
            .stderr_diagnostics
            .as_deref()
            .expect("stderr diagnostics captured");
        assert!(
            stderr.contains("accessibility settled after 2 reads"),
            "{stderr}"
        );
        assert!(stderr.contains("inputMonitoring=false"), "{stderr}");
    }

    /// Review r1 P2: a helper older than GOAT 2 needs gets no permissions request at all, so
    /// `prompt` never puts up macOS prompts for a helper GOAT 2 refuses to run.
    #[cfg(unix)]
    #[tokio::test]
    async fn probe_grants_sends_nothing_to_an_older_helper_generation() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("fake-goat1-grants-helper");
        let log = dir.path().join("requests.log");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        super::super::test_script::write_fake_executable(
            &exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, sys
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "frames", "captureCheck", "sessions"]}}) + "\n")
sys.stdout.flush()
for line in sys.stdin:
    with open({log:?}, "a") as f:
        f.write(line)
"#,
                log = log.display().to_string(),
            ),
        );
        let app = HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::Bundled,
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let err = probe_grants(&app, true, deadline)
            .await
            .expect_err("an older helper generation is refused");
        assert!(
            matches!(&err, HelperProbeError::InvalidHello(why) if why.contains("older than GOAT 2 needs")),
            "{err:?}"
        );
        let logged = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(logged.is_empty(), "no request may reach it: {logged}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_hello_and_grants_include_stderr_diagnostics_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("failing-helper");
        super::super::test_script::write_fake_executable(
            &exe,
            "#!/bin/sh\necho 'tcc-read-error: dyld missing symbol' >&2\nexit 1\n",
        );

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let err_hello = probe_hello(&exe, "si.goat.goat2.dev.computer-use", deadline)
            .await
            .expect_err("failing helper must error");
        assert!(
            matches!(err_hello, HelperProbeError::Closed { stderr: Some(_) }),
            "{err_hello:?}"
        );
        assert!(
            err_hello
                .to_string()
                .contains("tcc-read-error: dyld missing symbol"),
            "{err_hello}"
        );

        let app = HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: "si.goat.goat2.dev.computer-use".to_owned(),
            source: HelperSource::Bundled,
        };
        let err_grants = probe_grants(&app, false, deadline)
            .await
            .expect_err("failing helper must error on grants");
        assert!(
            matches!(err_grants, HelperProbeError::Closed { stderr: Some(_) }),
            "{err_grants:?}"
        );
        assert!(
            err_grants
                .to_string()
                .contains("tcc-read-error: dyld missing symbol"),
            "{err_grants}"
        );
    }

    #[test]
    fn stat_fingerprint_cache_hits_and_invalidates_on_file_change_policy_or_ttl() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT Computer Use.app");
        let source_driver = helper_driver_path(&source);
        std::fs::create_dir_all(source_driver.parent().unwrap()).unwrap();
        std::fs::write(&source_driver, b"driver-v1").unwrap();
        let host_exe = app.join("Contents/Resources/bin/goat2-host");
        std::fs::create_dir_all(host_exe.parent().unwrap()).unwrap();
        std::fs::write(&host_exe, b"host").unwrap();

        let helper_app = HelperApp {
            app: source.clone(),
            executable: source.join("Contents/MacOS/GOAT Computer Use"),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            source: HelperSource::Bundled,
        };
        std::fs::create_dir_all(helper_app.executable.parent().unwrap()).unwrap();
        std::fs::write(&helper_app.executable, b"helper-v1").unwrap();

        let resolved = CachedLaunchResolution {
            helper: HelperResolution {
                helper: Some(helper_app),
                diagnostic_reason: None,
            },
            direct_driver: None,
        };
        let key = HelperCacheLookupKey {
            data_dir: data_dir.clone(),
            host_exe: Some(host_exe.clone()),
            helper_env: None,
            driver_env: None,
            policy: HelperPolicyKey {
                gatekeeper: GatekeeperPolicy::Advisory,
                allow_downgrade: false,
            },
        };
        let fps = collect_resolution_fingerprints(
            &data_dir,
            Some(&host_exe),
            Some(&app),
            Some(&source),
            &resolved,
            None,
        );
        let t0 = std::time::Instant::now();
        let mut cache = HelperResolutionCache::new(Duration::from_secs(120));
        cache.put(key.clone(), resolved.clone(), fps, false, t0);

        // 1. Immediate hit within TTL for both busy=false and busy=true.
        assert_eq!(
            cache.get(&key, false, t0 + Duration::from_secs(30)),
            Some(resolved.clone())
        );
        assert_eq!(
            cache.get(&key, true, t0 + Duration::from_secs(30)),
            Some(resolved.clone())
        );

        // 2. Policy change misses immediately.
        let strict_key = HelperCacheLookupKey {
            policy: HelperPolicyKey {
                gatekeeper: GatekeeperPolicy::EnforceRelease,
                allow_downgrade: false,
            },
            ..key.clone()
        };
        assert_eq!(
            cache.get(&strict_key, false, t0 + Duration::from_secs(1)),
            None
        );

        // 3. TTL expiry misses.
        assert_eq!(cache.get(&key, false, t0 + Duration::from_secs(121)), None);

        // 4. Modifying a tracked file (driver content/size/mtime) invalidates IMMEDIATELY within TTL.
        std::fs::write(&source_driver, b"driver-v2-longer-content").unwrap();
        assert_eq!(
            cache.get(&key, false, t0 + Duration::from_secs(1)),
            None,
            "modifying driver binary must immediately invalidate the stat-fingerprint cache"
        );
    }

    #[tokio::test]
    async fn preverified_signatures_deduplicate_codesign_calls_in_installer() {
        use std::sync::atomic::AtomicUsize;

        struct CountingOps {
            inner: FakeInstallerOps,
            sig_calls: AtomicUsize,
            satisfies_calls: AtomicUsize,
        }

        #[async_trait]
        impl InstallerOps for CountingOps {
            async fn bundle_version(&self, bundle: &Path) -> Option<String> {
                self.inner.bundle_version(bundle).await
            }
            async fn signature(&self, bundle: &Path) -> Option<CodeSignatureInfo> {
                self.sig_calls.fetch_add(1, Ordering::SeqCst);
                self.inner.signature(bundle).await
            }
            async fn satisfies(&self, bundle: &Path, requirement: &str) -> bool {
                self.satisfies_calls.fetch_add(1, Ordering::SeqCst);
                self.inner.satisfies(bundle, requirement).await
            }
            async fn copy_bundle(&self, from: &Path, to: &Path) -> Result<(), String> {
                self.inner.copy_bundle(from, to).await
            }
            async fn driver_version_ok(&self, bundle: &Path) -> bool {
                self.inner.driver_version_ok(bundle).await
            }
            async fn same_driver(&self, a: &Path, b: &Path) -> bool {
                self.inner.same_driver(a, b).await
            }
            async fn probe(&self, bundle: &Path, bundle_id: &str) -> Result<(), String> {
                self.inner.probe(bundle, bundle_id).await
            }
            async fn grants(&self, bundle: &Path, bundle_id: &str) -> Option<HelperGrants> {
                self.inner.grants(bundle, bundle_id).await
            }
            async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf> {
                self.inner.resolve_executable(bundle).await
            }
            fn is_busy(&self) -> bool {
                self.inner.is_busy()
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        let root = dir.path().join("userdata/computer-use-helper");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen1aaa".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let ops = CountingOps {
            inner: FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM)),
            sig_calls: AtomicUsize::new(0),
            satisfies_calls: AtomicUsize::new(0),
        };
        let app_sig = ops.inner.signature(&app).await.unwrap();
        let source_sig = ops.inner.signature(&source).await.unwrap();
        let req =
            required_goat_requirement(&source_sig, Some(bundle_id), BundleTrustMode::StrictTeamPin)
                .unwrap();
        let input = HelperInstallInput {
            app,
            source,
            bundle_id: bundle_id.into(),
            root,
            busy: false,
        };

        // Install once with preverified app_sig, source_sig, and source requirement.
        let res = install_managed_helper_with_preverified(
            &input,
            &ops,
            PreverifiedSignatures {
                app_sig: Some(app_sig),
                source_sig: Some(source_sig),
                source_verified_requirement: Some(req),
            },
        )
        .await;
        assert!(matches!(
            res,
            HelperInstallResult::Found {
                source: HelperSource::Installed,
                ..
            }
        ));
        // Only the staged bundle needed `signature` + `satisfies` (1 each), zero redundant calls
        // for `app` or `source`!
        assert_eq!(ops.sig_calls.load(Ordering::SeqCst), 1);
        assert_eq!(ops.satisfies_calls.load(Ordering::SeqCst), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_grants_sends_settle_false_single_pass() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("fake-settle-check-helper");
        let captured = dir.path().join("req.json");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        super::super::test_script::write_fake_executable(
            &exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, sys
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
line = sys.stdin.readline()
with open({captured:?}, "w") as f:
    f.write(line)
req = json.loads(line)
sys.stdout.write(json.dumps({{
    "id": req["id"],
    "result": {{
        "accessibility": True,
        "screenRecording": True,
        "settled": True,
        "waitedMs": 0,
        "accessibilityReads": 1,
        "screenRecordingReads": 1,
    }}
}}) + "\n")
sys.stdout.flush()
"#,
                captured = captured.display().to_string(),
            ),
        );
        let app = HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::Bundled,
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let grants = probe_grants(&app, false, deadline).await.unwrap();
        assert!(grants.complete());
        let req: Value =
            serde_json::from_str(&std::fs::read_to_string(&captured).unwrap()).unwrap();
        assert_eq!(req["params"]["prompt"], false);
        assert_eq!(req["params"]["settle"], false);
    }

    #[tokio::test]
    async fn peer_lock_defers_swap_prunes_stale_and_blocks_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source_v1 = dir.path().join("src-v1/GOAT Computer Use.app");
        let source_v2 = dir.path().join("src-v2/GOAT Computer Use.app");
        let root = dir.path().join("computer-use-helper");
        let bundle_id = "si.goat.goat2.dev.computer-use";

        FakeInstallerOps::write_fake_bundle(
            &source_v1,
            &FakeBundleMeta {
                cdhash: "aabb01".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        FakeInstallerOps::write_fake_bundle(
            &source_v2,
            &FakeBundleMeta {
                cdhash: "aabb02".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );

        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        // 1. Seed initial v1 installation.
        let r1 = install_managed_helper(
            &HelperInstallInput {
                app: app.clone(),
                source: source_v1.clone(),
                bundle_id: bundle_id.into(),
                root: root.clone(),
                busy: false,
            },
            &ops,
        )
        .await;
        assert!(matches!(
            r1,
            HelperInstallResult::Found {
                source: HelperSource::Installed,
                ..
            }
        ));
        let active = root.join(helper_app_dir_name(None, &source_v1, bundle_id));
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "aabb01"
        );

        // 2. While a live peer holds a lock in `<root>/locks/`, updating to v2 is deferred and
        //    existing active v1 remains untouched.
        let mut peer_guard = acquire_helper_peer_lock(&root, None, Some("peer-cli")).unwrap();
        assert!(peer_guard.path().is_file());
        let r_deferred = install_managed_helper(
            &HelperInstallInput {
                app: app.clone(),
                source: source_v2.clone(),
                bundle_id: bundle_id.into(),
                root: root.clone(),
                busy: false,
            },
            &ops,
        )
        .await;
        match r_deferred {
            HelperInstallResult::Found {
                path,
                source: HelperSource::Installed,
                note: Some(note),
            } => {
                assert_eq!(path, active);
                assert!(note.contains("Deferred updating"), "{note}");
                assert!(note.contains("peer-cli"), "{note}");
            }
            other => panic!("expected deferred install with peer note, got {other:?}"),
        }
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "aabb01"
        );
        peer_guard.release();
        assert!(!peer_guard.path().exists());

        // 3. Stale dead-PID lock and pre-boot lock are pruned automatically; malformed recent lock
        //    fails safe.
        let locks_dir = root.join(HELPER_PEER_LOCKS_DIR);
        let dead_lock = locks_dir.join("999999-dead.lock");
        std::fs::write(&dead_lock, r#"{"pid": 999999, "owner": "crashed"}"#).unwrap();
        let holder = inspect_helper_peer_lock_with(&root, |_| false, || 0);
        assert!(holder.is_none());
        assert!(!dead_lock.exists(), "dead-PID stale lock should be pruned");

        let preboot_lock = locks_dir.join("42-preboot.lock");
        std::fs::write(&preboot_lock, r#"{"pid": 42}"#).unwrap();
        let future_boot = u64::MAX - 10_000;
        let holder = inspect_helper_peer_lock_with(&root, |_| true, || future_boot);
        assert!(holder.is_none());
        assert!(
            !preboot_lock.exists(),
            "pre-boot stale lock should be pruned"
        );

        let malformed_lock = locks_dir.join("bad.lock");
        std::fs::write(&malformed_lock, "not-valid-json-or-pid").unwrap();
        let holder = inspect_helper_peer_lock_with(&root, |_| false, || 0);
        assert!(holder.is_some(), "malformed recent lock must fail safe");
        std::fs::remove_file(&malformed_lock).unwrap();

        // 4. With stale locks gone, v2 installs cleanly.
        let r2 = install_managed_helper(
            &HelperInstallInput {
                app: app.clone(),
                source: source_v2.clone(),
                bundle_id: bundle_id.into(),
                root: root.clone(),
                busy: false,
            },
            &ops,
        )
        .await;
        assert!(matches!(
            r2,
            HelperInstallResult::Found {
                source: HelperSource::Installed,
                ..
            }
        ));
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "aabb02"
        );
    }

    #[tokio::test]
    async fn resolve_direct_driver_wires_provision_driver_and_fails_closed_when_packaged() {
        use super::super::provision::{ProvisionError, ProvisionOps, TargetPlatform};

        struct FixedVersionOps(String);
        #[async_trait]
        impl ProvisionOps for FixedVersionOps {
            async fn download_to_file(
                &self,
                _url: &str,
                _dest_file: &Path,
                _max_bytes: u64,
                _timeout: Duration,
            ) -> Result<String, ProvisionError> {
                Err(ProvisionError::DownloadFailed("offline test".into()))
            }
            async fn read_driver_version(
                &self,
                _driver_exe: &Path,
            ) -> Result<String, ProvisionError> {
                Ok(self.0.clone())
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let bin_dir = dir.path().join("resources").join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let host_exe = bin_dir.join("goat2-host.exe");
        std::fs::write(&host_exe, b"host").unwrap();
        std::fs::write(bin_dir.join("cua-driver.exe"), b"drv").unwrap();
        std::fs::write(bin_dir.join("cua-cursor-theme.exe"), b"cur").unwrap();
        // Missing `cua-driver-uia.exe` companion!
        let ops = FixedVersionOps(format!("cua-driver {}", pin::DRIVER_VERSION));

        // 1. Packaged Windows build missing required companion fails closed and ignores GOAT2_CUA_DRIVER.
        let (exe, diag) = resolve_direct_driver_with_ops(
            &data_dir,
            &host_exe,
            Some(OsStr::new("/tmp/untrusted-driver.exe")),
            Some(TargetPlatform::WindowsX86_64),
            false,
            &ops,
        )
        .await;
        assert_eq!(
            exe, None,
            "packaged host must never fail open to driver_env"
        );
        assert!(
            diag.as_deref().unwrap_or("").contains("cua-driver-uia.exe"),
            "diagnostic should name missing companion: {diag:?}"
        );

        // 2. Adding the missing companion succeeds through provision_driver.
        std::fs::write(bin_dir.join("cua-driver-uia.exe"), b"uia").unwrap();
        let (exe, diag) = resolve_direct_driver_with_ops(
            &data_dir,
            &host_exe,
            Some(OsStr::new("/tmp/untrusted-driver.exe")),
            Some(TargetPlatform::WindowsX86_64),
            false,
            &ops,
        )
        .await;
        assert_eq!(exe, Some(bin_dir.join("cua-driver.exe")));
        assert_eq!(diag, None);

        // 3. Unpackaged host falls back to driver_env when neither bundled nor cached driver exists.
        let unpackaged_host = dir.path().join("dev-bin").join("goat2-host");
        std::fs::create_dir_all(unpackaged_host.parent().unwrap()).unwrap();
        std::fs::write(&unpackaged_host, b"dev").unwrap();
        let (exe, diag) = resolve_direct_driver_with_ops(
            &data_dir,
            &unpackaged_host,
            Some(OsStr::new("/custom/dev/cua-driver")),
            Some(TargetPlatform::LinuxX86_64),
            false,
            &ops,
        )
        .await;
        assert_eq!(exe, Some(PathBuf::from("/custom/dev/cua-driver")));
        assert_eq!(diag, None);

        // 4. Packaged Linux without bundled cua-driver never falls back to untrusted driver_env,
        //    and resolves cleanly once the pinned SHA-256 verified cache is populated.
        let linux_bin = dir.path().join("linux-pkg/resources/bin");
        std::fs::create_dir_all(&linux_bin).unwrap();
        let linux_host = linux_bin.join("goat2-host");
        std::fs::write(&linux_host, b"host").unwrap();
        let (exe, diag) = resolve_direct_driver_with_ops(
            &data_dir,
            &linux_host,
            Some(OsStr::new("/tmp/untrusted-linux-driver")),
            Some(TargetPlatform::LinuxX86_64),
            false,
            &ops,
        )
        .await;
        assert_eq!(exe, None, "packaged Linux must never trust driver_env");
        assert!(
            diag.as_deref()
                .unwrap_or("")
                .contains(super::super::provision::AUTO_INSTALL_ENV),
            "packaged Linux diagnostic should explain opt-in install: {diag:?}"
        );

        // Populate verified Linux cache and confirm packaged Linux resolves it.
        let linux_cache =
            super::super::provision::cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
        let mut files = std::collections::BTreeMap::new();
        for rel in TargetPlatform::LinuxX86_64.required_entries() {
            let path = linux_cache.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let payload = format!("verified-{rel}");
            std::fs::write(&path, payload.as_bytes()).unwrap();
            let digest = <sha2::Sha256 as sha2::Digest>::digest(payload.as_bytes());
            let mut hex = String::with_capacity(64);
            for b in digest {
                use std::fmt::Write;
                let _ = write!(&mut hex, "{b:02x}");
            }
            files.insert((*rel).to_owned(), hex);
        }
        let archive = TargetPlatform::LinuxX86_64.archive();
        let manifest = serde_json::json!({
            "driver_version": pin::DRIVER_VERSION,
            "platform": TargetPlatform::LinuxX86_64.key(),
            "archive_name": archive.name,
            "archive_sha256": archive.sha256,
            "files": files,
        });
        std::fs::write(
            linux_cache.join(super::super::provision::VERIFIED_MANIFEST_FILE),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let (exe, diag) = resolve_direct_driver_with_ops(
            &data_dir,
            &linux_host,
            Some(OsStr::new("/tmp/untrusted-linux-driver")),
            Some(TargetPlatform::LinuxX86_64),
            false,
            &ops,
        )
        .await;
        assert_eq!(exe, Some(linux_cache.join("cua-driver")));
        assert_eq!(diag, None);

        // 5. Packaged macOS server archive (`runtime-manifest.json` beside `goat2-host`, no
        //    bundled `cua-driver`) never trusts `driver_env`, reports actionable opt-in install
        //    when uncached, honors `auto_install=true`, and resolves from the verified cache.
        let mac_server_dir = dir.path().join("macos-server-archive");
        std::fs::create_dir_all(&mac_server_dir).unwrap();
        let mac_host = mac_server_dir.join("goat2-host");
        std::fs::write(&mac_host, b"host").unwrap();
        std::fs::write(mac_server_dir.join("runtime-manifest.json"), b"{}").unwrap();
        let (exe, diag) = resolve_direct_driver_with_ops(
            &data_dir,
            &mac_host,
            Some(OsStr::new("/tmp/untrusted-mac-driver")),
            Some(TargetPlatform::DarwinUniversal),
            false,
            &ops,
        )
        .await;
        assert_eq!(
            exe, None,
            "packaged macOS server archive must never trust driver_env"
        );
        assert!(
            diag.as_deref()
                .unwrap_or("")
                .contains(super::super::provision::AUTO_INSTALL_ENV),
            "packaged macOS server archive diagnostic should explain opt-in install: {diag:?}"
        );

        let (exe, diag) = resolve_direct_driver_with_ops(
            &data_dir,
            &mac_host,
            Some(OsStr::new("/tmp/untrusted-mac-driver")),
            Some(TargetPlatform::DarwinUniversal),
            true,
            &ops,
        )
        .await;
        assert_eq!(exe, None);
        assert!(
            diag.as_deref().unwrap_or("").contains("offline test"),
            "packaged macOS server archive with auto_install=true must reach downloader: {diag:?}"
        );

        let mac_cache =
            super::super::provision::cache_dir_for(&data_dir, TargetPlatform::DarwinUniversal);
        let mut mac_files = std::collections::BTreeMap::new();
        for rel in TargetPlatform::DarwinUniversal.required_entries() {
            let path = mac_cache.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let payload = format!("verified-mac-{rel}");
            std::fs::write(&path, payload.as_bytes()).unwrap();
            let digest = <sha2::Sha256 as sha2::Digest>::digest(payload.as_bytes());
            let mut hex = String::with_capacity(64);
            for b in digest {
                use std::fmt::Write;
                let _ = write!(&mut hex, "{b:02x}");
            }
            mac_files.insert((*rel).to_owned(), hex);
        }
        let mac_archive = TargetPlatform::DarwinUniversal.archive();
        let mac_manifest = serde_json::json!({
            "driver_version": pin::DRIVER_VERSION,
            "platform": TargetPlatform::DarwinUniversal.key(),
            "archive_name": mac_archive.name,
            "archive_sha256": mac_archive.sha256,
            "files": mac_files,
        });
        std::fs::write(
            mac_cache.join(super::super::provision::VERIFIED_MANIFEST_FILE),
            serde_json::to_string_pretty(&mac_manifest).unwrap(),
        )
        .unwrap();
        let (exe, diag) = resolve_direct_driver_with_ops(
            &data_dir,
            &mac_host,
            Some(OsStr::new("/tmp/untrusted-mac-driver")),
            Some(TargetPlatform::DarwinUniversal),
            false,
            &ops,
        )
        .await;
        assert_eq!(exe, Some(mac_cache.join("cua-driver")));
        assert_eq!(diag, None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shared_helper_service_manager_multiplexes_open_session_and_attaches_socket() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("fake-shared-service");
        let sock_path = dir.path().join("svc.sock");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        super::super::test_script::write_fake_executable(
            &exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, socket, sys, threading

sock_path = {sock_path:?}
try:
    os.unlink(sock_path)
except FileNotFoundError:
    pass
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(8)

launch_tok = "launch-secret-token-1234567890"
sessions = {{}}

def accept_loop():
    while True:
        try:
            conn, _ = srv.accept()
        except OSError:
            break
        conn.sendall((json.dumps({{"type": "challenge", "protocol": 1}}) + "\n").encode())
        buf = b""
        while not buf.endswith(b"\n"):
            ch = conn.recv(1)
            if not ch:
                break
            buf += ch
        if not buf:
            conn.close()
            continue
        req = json.loads(buf.decode())
        sid = req.get("session")
        if req.get("launch") == launch_tok and sid in sessions and sessions[sid] == req.get("token"):
            reply = {{
                "type": "attached",
                "channel": req.get("channel"),
                "servicePid": os.getpid(),
                "driverPid": os.getpid(),
                "generation": 1,
                "bundleId": {bundle_id:?},
            }}
            conn.sendall((json.dumps(reply) + "\n").encode())
            if req.get("channel") == "mcp":
                conn.sendall(b"PING\n")
        else:
            conn.sendall((json.dumps({{"type": "refused", "reason": "unauthorized"}}) + "\n").encode())
        conn.close()

threading.Thread(target=accept_loop, daemon=True).start()

sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()

for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    method = req["method"]
    params = req.get("params") or {{}}
    if method == "openSession":
        sessions[params["sessionId"]] = params["token"]
        res = {{"sessionId": params["sessionId"], "socketPath": sock_path, "servicePid": os.getpid(), "launch": launch_tok}}
        sys.stdout.write(json.dumps({{"id": rid, "result": res}}) + "\n")
    elif method == "stopSession":
        sys.stdout.write(json.dumps({{"id": rid, "result": {{"stopped": params.get("sessionId") in sessions}}}}) + "\n")
    elif method == "closeSession":
        sessions.pop(params.get("sessionId"), None)
        sys.stdout.write(json.dumps({{"id": rid, "result": {{}}}}) + "\n")
    sys.stdout.flush()
srv.close()
"#,
                sock_path = sock_path.display().to_string(),
            ),
        );

        let app = HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::Bundled,
        };
        let manager = HelperServiceManager::new();
        let manifest = dir.path().join("manifest.yaml");
        std::fs::write(&manifest, "version: 1\n").unwrap();

        let lease_a = manager
            .open_agent_session(&app, &manifest, &[])
            .await
            .expect("open session A");
        let lease_b = manager
            .open_agent_session(&app, &manifest, &[])
            .await
            .expect("open session B");

        // Both concurrent sessions share a single service process and generation.
        assert_eq!(
            lease_a.descriptor().service_pid,
            lease_b.descriptor().service_pid
        );
        assert_eq!(lease_a.descriptor().generation, 1);
        assert_eq!(lease_b.descriptor().generation, 1);
        assert_ne!(
            lease_a.descriptor().session_id,
            lease_b.descriptor().session_id
        );
        assert_eq!(manager.active_claims(bundle_id).await, 2);

        // Attach `"mcp"` channel and confirm handshake does not over-read subsequent bytes.
        let (mut stream, info) =
            attach_session_channel(lease_a.descriptor(), "mcp", Duration::from_secs(5))
                .await
                .expect("attach mcp channel");
        assert_eq!(info.channel, "mcp");
        assert_eq!(info.service_pid, lease_a.descriptor().service_pid);
        let mut ping = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut stream, &mut ping)
            .await
            .unwrap();
        assert_eq!(ping, b"PING\n");

        assert!(lease_a.stop().await.unwrap());
        lease_a.close().await;
        assert_eq!(manager.active_claims(bundle_id).await, 1);
        lease_b.close().await;
        assert_eq!(manager.active_claims(bundle_id).await, 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shared_helper_service_drains_large_stderr_without_deadlock_and_bounds_stdout_line() {
        let dir = tempfile::tempdir().unwrap();
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let manifest = dir.path().join("manifest.yaml");
        std::fs::write(&manifest, "version: 1\n").unwrap();

        // 1. Service emits >128 KiB to stderr (exceeds OS pipe buffer) before and during
        //    openSession; must never deadlock because stderr is drained continuously.
        let noisy_exe = dir.path().join("noisy-stderr-service");
        super::super::test_script::write_fake_executable(
            &noisy_exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, sys
# Emit 160 KiB to stderr before hello (>64 KiB pipe buffer).
for i in range(160):
    sys.stderr.write(("noisy-diagnostic-" + str(i) + "-" + ("x" * 1000)) + "\n")
sys.stderr.flush()
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    method = req["method"]
    params = req.get("params") or {{}}
    if method == "openSession":
        for i in range(160):
            sys.stderr.write(("during-open-" + str(i) + "-" + ("y" * 1000)) + "\n")
        sys.stderr.flush()
        res = {{"sessionId": params["sessionId"], "socketPath": "/tmp/unused.sock", "servicePid": os.getpid(), "launch": "tok"}}
        sys.stdout.write(json.dumps({{"id": rid, "result": res}}) + "\n")
    else:
        sys.stdout.write(json.dumps({{"id": rid, "result": {{}}}}) + "\n")
    sys.stdout.flush()
"#
            ),
        );
        let noisy_app = HelperApp {
            app: dir.path().join("NoisyHelper.app"),
            executable: noisy_exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::Bundled,
        };
        let manager = HelperServiceManager::new();
        let lease = tokio::time::timeout(
            Duration::from_secs(5),
            manager.open_agent_session(&noisy_app, &manifest, &[]),
        )
        .await
        .expect("large stderr must not deadlock open_agent_session")
        .expect("open_agent_session should succeed");
        assert!(lease.is_alive());
        lease.close().await;
        assert_eq!(manager.active_claims(bundle_id).await, 0);

        // 2. Oversized stdout line (> MAX_LINE) fails cleanly, invalidates client, and drops claim.
        let giant_exe = dir.path().join("giant-line-service");
        super::super::test_script::write_fake_executable(
            &giant_exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, sys
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
for line in sys.stdin:
    sys.stdout.write("A" * (1024 * 1024 + 64) + "\n")
    sys.stdout.flush()
"#
            ),
        );
        let giant_app = HelperApp {
            app: dir.path().join("GiantHelper.app"),
            executable: giant_exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::Bundled,
        };
        let err = manager
            .open_agent_session(&giant_app, &manifest, &[])
            .await
            .err()
            .expect("oversized stdout line must fail");
        assert!(err.contains("exceeded"), "unexpected error: {err}");
        assert_eq!(manager.active_claims(bundle_id).await, 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shared_helper_service_cancellation_releases_claim_and_error_never_kills_live_sibling()
    {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(MANAGED_HELPER_DIR);
        let installed_app_path = root.join("GOAT 2 Computer Use (Dev).app");
        std::fs::create_dir_all(&installed_app_path).unwrap();
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let manifest = dir.path().join("manifest.yaml");
        std::fs::write(&manifest, "version: 1\n").unwrap();

        // Subtest A: Mid-await cancellation of open_agent_session releases provisional claim and
        // releases the peer lock under `<root>/locks/`.
        let slow_exe = dir.path().join("slow-open-service");
        let slow_started = dir.path().join("slow.started");
        super::super::test_script::write_fake_executable(
            &slow_exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, sys, time
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
for line in sys.stdin:
    req = json.loads(line)
    if req["method"] == "openSession":
        with open({started:?}, "w") as f:
            f.write("started\n")
        time.sleep(10)
    elif req["method"] == "closeSession":
        sys.stdout.write(json.dumps({{"id": req["id"], "result": {{}}}}) + "\n")
        sys.stdout.flush()
"#,
                started = slow_started.display().to_string(),
            ),
        );
        let slow_app = HelperApp {
            app: installed_app_path.clone(),
            executable: slow_exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::Installed,
        };
        let cancel_manager = std::sync::Arc::new(HelperServiceManager::new());
        let manifest_task = manifest.clone();
        let manager_task = cancel_manager.clone();
        let open_handle = tokio::spawn(async move {
            manager_task
                .open_agent_session(&slow_app, &manifest_task, &[])
                .await
        });

        // Wait deterministically until the helper has entered `openSession` so cancellation
        // always occurs mid-RPC under `ProvisionalClaimGuard` (never during Python startup).
        let start_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !slow_started.exists() {
            assert!(
                tokio::time::Instant::now() < start_deadline,
                "slow helper never entered openSession"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(cancel_manager.active_claims(bundle_id).await, 1);
        assert!(
            inspect_helper_peer_lock(&root).is_some(),
            "peer lock must be held while shared service is running"
        );

        open_handle.abort();
        let join_err = open_handle
            .await
            .err()
            .expect("aborted open_agent_session task must report cancellation");
        assert!(join_err.is_cancelled());

        // Mid-RPC cancellation invalidates the client immediately and last-claim release skips
        // `closeSession` to shut down the stalled helper + drop `<root>/locks/` well under 2s.
        let wait_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while cancel_manager.active_claims(bundle_id).await != 0
            || inspect_helper_peer_lock(&root).is_some()
        {
            assert!(
                tokio::time::Instant::now() < wait_deadline,
                "cancelled open_agent_session leaked claim={} or peer_lock={:?}",
                cancel_manager.active_claims(bundle_id).await,
                inspect_helper_peer_lock(&root)
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(cancel_manager.active_claims(bundle_id).await, 0);
        assert!(inspect_helper_peer_lock(&root).is_none());

        // Subtest B: A failing second open_agent_session MUST NOT kill the shared service held by
        // a live sibling session.
        let sibling_exe = dir.path().join("fail-second-open-service");
        super::super::test_script::write_fake_executable(
            &sibling_exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, sys
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
opens = 0
sessions = set()
for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    method = req["method"]
    params = req.get("params") or {{}}
    if method == "openSession":
        opens += 1
        if opens == 2:
            sys.stdout.write(json.dumps({{"id": rid, "error": {{"code": "too_many_sessions", "message": "simulated failure"}}}}) + "\n")
        else:
            sessions.add(params["sessionId"])
            res = {{"sessionId": params["sessionId"], "socketPath": "/tmp/sib.sock", "servicePid": os.getpid(), "launch": "launch-tok"}}
            sys.stdout.write(json.dumps({{"id": rid, "result": res}}) + "\n")
    elif method == "stopSession":
        sys.stdout.write(json.dumps({{"id": rid, "result": {{"stopped": params.get("sessionId") in sessions}}}}) + "\n")
    elif method == "closeSession":
        sessions.discard(params.get("sessionId"))
        sys.stdout.write(json.dumps({{"id": rid, "result": {{}}}}) + "\n")
    sys.stdout.flush()
"#
            ),
        );
        let sibling_app = HelperApp {
            app: dir.path().join("SiblingHelper.app"),
            executable: sibling_exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::Bundled,
        };
        let sib_manager = HelperServiceManager::new();
        let lease_a = sib_manager
            .open_agent_session(&sibling_app, &manifest, &[])
            .await
            .expect("first session opens");
        assert_eq!(sib_manager.active_claims(bundle_id).await, 1);

        let err_b = sib_manager
            .open_agent_session(&sibling_app, &manifest, &[])
            .await
            .err()
            .expect("second session fails with JSON-RPC error");
        assert!(err_b.contains("simulated failure"), "{err_b}");

        // Sibling session A must remain completely alive on the SAME service process.
        assert_eq!(sib_manager.active_claims(bundle_id).await, 1);
        assert!(lease_a.is_alive(), "live sibling must remain alive");
        assert!(
            lease_a.stop().await.unwrap(),
            "stopSession on live sibling must still reach the running shared service"
        );
        lease_a.close().await;
        assert_eq!(sib_manager.active_claims(bundle_id).await, 0);
    }

    #[tokio::test]
    async fn packaged_developer_id_nightly_runs_bundled_in_place_without_creating_managed_dir() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Nightly).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Nightly).app");
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "nightlygen1".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: "si.goat.goat2.nightly.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        std::fs::write(
            source.join("Contents/Info.plist"),
            r#"<plist><dict><key>CFBundleDisplayName</key><string>GOAT 2 Computer Use (Nightly)</string></dict></plist>"#,
        )
        .unwrap();
        let bundled = HelperApp {
            app: source.clone(),
            executable: source.join("Contents/MacOS/GOAT Computer Use"),
            bundle_id: "si.goat.goat2.nightly.computer-use".into(),
            source: HelperSource::Bundled,
        };
        let data = dir.path().join("data");
        let resolution = resolve_packaged_helper(
            PackagedHelperInput {
                app_bundle: app,
                bundled: Some(bundled),
                data_dir: &data,
                busy: false,
            },
            &FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM)),
        )
        .await;
        let helper = resolution
            .helper
            .expect("Developer ID nightly bundled helper must resolve");
        assert_eq!(helper.source, HelperSource::Bundled);
        assert_eq!(helper.app, source);
        assert_eq!(resolution.diagnostic_reason, None);
        assert!(
            !data.join(MANAGED_HELPER_DIR).exists(),
            "packaged Developer ID build must NOT copy into <dataDir>/computer-use-helper/"
        );
    }

    #[tokio::test]
    async fn managed_copy_fallback_uses_cfbundle_display_name_not_legacy_name() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Nightly).app");
        let source = app.join("Contents/Helpers/HelperSource.app");
        let root = dir.path().join("userdata/computer-use-helper");
        let bundle_id = "si.goat.goat2.nightly.computer-use";
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "nightlycopy1".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        std::fs::write(
            source.join("Contents/Info.plist"),
            r#"<plist><dict><key>CFBundleDisplayName</key><string>GOAT 2 Computer Use (Nightly)</string></dict></plist>"#,
        )
        .unwrap();
        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        let result = install_managed_helper(
            &HelperInstallInput {
                app,
                source,
                bundle_id: bundle_id.into(),
                root: root.clone(),
                busy: false,
            },
            &ops,
        )
        .await;
        let expected = root.join("GOAT 2 Computer Use (Nightly).app");
        assert_eq!(
            result,
            HelperInstallResult::Found {
                path: expected.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );
        assert!(expected.is_dir());
        assert!(
            !root.join(LEGACY_MANAGED_HELPER_APP_NAME).exists(),
            "managed copy must not create legacy GOAT Computer Use.app"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn safe_upgrade_cleanup_removes_legacy_helper_only_when_unlocked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(MANAGED_HELPER_DIR);
        let legacy_active = root.join(LEGACY_MANAGED_HELPER_APP_NAME);
        let legacy_gen = root
            .join("generations/oldgen1")
            .join(LEGACY_MANAGED_HELPER_APP_NAME);
        std::fs::create_dir_all(&legacy_active).unwrap();
        std::fs::create_dir_all(&legacy_gen).unwrap();
        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));

        // Busy -> must NOT clean up.
        assert!(!cleanup_legacy_managed_helper(&root, true, &ops));
        assert!(legacy_active.exists());

        // Active peer lock -> must NOT clean up.
        let mut peer_guard = acquire_helper_peer_lock(&root, None, Some("active-peer")).unwrap();
        assert!(!cleanup_legacy_managed_helper(&root, false, &ops));
        assert!(legacy_active.exists());
        peer_guard.release();

        // Unlocked and idle -> legacy copy and legacy-only generations are cleaned safely.
        assert!(cleanup_legacy_managed_helper(&root, false, &ops));
        assert!(!legacy_active.exists());
        assert!(!root.join("generations").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn safe_upgrade_cleanup_blocks_symlinks_and_preserves_siblings() {
        let dir = tempfile::tempdir().unwrap();
        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));

        // 1. Symlinked root must be refused without touching the target directory.
        let outside = dir.path().join("outside-target");
        std::fs::create_dir_all(outside.join(LEGACY_MANAGED_HELPER_APP_NAME)).unwrap();
        let symlink_root = dir.path().join("symlink-root");
        std::os::unix::fs::symlink(&outside, &symlink_root).unwrap();
        assert!(!cleanup_legacy_managed_helper(&symlink_root, false, &ops));
        assert!(outside.join(LEGACY_MANAGED_HELPER_APP_NAME).is_dir());

        // 2. Real root with a symlinked generation entry AND a generation dir containing both a
        // legacy bundle and a sibling bundle: symlink target must stay untouched, sibling must
        // stay untouched, and ONLY the legacy bundle inside the real generation dir is removed.
        let root = dir.path().join(MANAGED_HELPER_DIR);
        let generations = root.join("generations");
        let symlink_gen_target = dir.path().join("escaped-gen");
        std::fs::create_dir_all(symlink_gen_target.join(LEGACY_MANAGED_HELPER_APP_NAME)).unwrap();
        std::fs::create_dir_all(&generations).unwrap();
        std::os::unix::fs::symlink(&symlink_gen_target, generations.join("escape-link")).unwrap();

        let mixed_gen = generations.join("mixed-gen");
        let legacy_in_mixed = mixed_gen.join(LEGACY_MANAGED_HELPER_APP_NAME);
        let sibling_bundle = mixed_gen.join("GOAT 2 Computer Use (Nightly).app");
        std::fs::create_dir_all(&legacy_in_mixed).unwrap();
        std::fs::create_dir_all(&sibling_bundle).unwrap();
        std::fs::write(sibling_bundle.join("keep.txt"), "keep").unwrap();

        assert!(cleanup_legacy_managed_helper(&root, false, &ops));
        assert!(
            !legacy_in_mixed.exists(),
            "legacy bundle inside real generation dir should be removed"
        );
        assert!(
            sibling_bundle.join("keep.txt").is_file(),
            "sibling bundle inside generation dir must be preserved"
        );
        assert!(
            symlink_gen_target
                .join(LEGACY_MANAGED_HELPER_APP_NAME)
                .is_dir(),
            "symlinked generation target outside root must never be traversed or deleted"
        );
    }

    #[tokio::test]
    async fn packaged_developer_id_bundled_fast_path_rejects_invalid_cdhash() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2.app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use.app");
        let bundle_id = "si.goat.goat2.computer-use";
        FakeInstallerOps::write_fake_bundle(
            &app,
            &FakeBundleMeta {
                cdhash: "deadbeef01".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: "si.goat.goat2".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "not-a-valid-hex-cdhash!".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let bundled = HelperApp {
            app: source.clone(),
            executable: source.join("Contents/MacOS/GOAT Computer Use"),
            bundle_id: bundle_id.into(),
            source: HelperSource::Bundled,
        };
        let data = dir.path().join("data");
        let resolution = resolve_packaged_helper(
            PackagedHelperInput {
                app_bundle: app,
                bundled: Some(bundled),
                data_dir: &data,
                busy: false,
            },
            &FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM)),
        )
        .await;
        assert!(
            resolution.helper.is_none(),
            "Developer ID bundled fast-path must fail closed when cdhash is invalid"
        );
        assert!(resolution.diagnostic_reason.is_some());
    }

    #[tokio::test]
    async fn non_bundled_host_exe_reports_honest_outside_app_bundle_diagnostic() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let fake_host = dir.path().join(".local/bin/goat2-host");
        std::fs::create_dir_all(fake_host.parent().unwrap()).unwrap();
        std::fs::write(&fake_host, b"#!/bin/sh\n").unwrap();

        let resolved = resolve_launch_cached(&data, Some(&fake_host), None, None, false).await;
        assert!(resolved.helper.helper.is_none());
        assert!(resolved.direct_driver.is_none());
        let reason = resolved
            .helper
            .diagnostic_reason
            .expect("non-bundled host without driver must emit diagnostic_reason");
        assert!(
            reason.contains("outside a GOAT 2 app bundle"),
            "expected honest outside-app-bundle diagnostic, got: {reason}"
        );
    }
}
