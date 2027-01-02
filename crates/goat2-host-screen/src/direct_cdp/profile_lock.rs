//! Atomic profile locking (`flock` + PID/heartbeat metadata), owner-only `0700` non-symlink
//! profile/crashpad verification, PID+start-time orphan reaping, macOS Time Machine exclusion,
//! profile `Preferences` helpers, and `DevToolsActivePort` TCP liveness probing.

use rand::RngCore;
use serde::{Deserialize, Serialize};
#[cfg(any(target_os = "linux", test))]
use serde_json::{Map, Value, json};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Name of the atomic PID/heartbeat metadata lockfile inside a managed Chromium profile directory.
const LOCK_FILE_NAME: &str = ".goat2-cdp.lock";
/// Kernel-enforced exclusive lockfile (`flock` / `LockFileEx`), never unlinked while in use.
const FLOCK_FILE_NAME: &str = ".goat2-cdp.flock";
/// Persisted Chromium PID + start-time identity for safe post-crash orphan reaping.
const ORPHAN_FILE_NAME: &str = ".goat2-cdp.orphan";
/// Maximum atomic acquire retries when reclaiming a stale metadata lockfile.
const MAX_ACQUIRE_ATTEMPTS: usize = 4;
/// Maximum length of a persistent named profile identifier.
const MAX_PROFILE_NAME_LEN: usize = 64;
/// Bounded timeout for macOS `tmutil addexclusion` and `tmutil isexcluded` checks.
#[cfg(any(target_os = "macos", all(unix, test)))]
pub(crate) const TMUTIL_TIMEOUT: Duration = Duration::from_secs(1);

/// Why acquiring a managed profile lock failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProfileLockError {
    AlreadyHeld { pid: u32 },
    Io(String),
}

/// Why a profile or crashpad directory failed security validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProfileSecurityError {
    InvalidName,
    Symlink,
    NotDirectory,
    #[cfg(unix)]
    WrongOwner,
    #[cfg(unix)]
    InsecurePermissions,
    Io(String),
}

/// Verified process identity used to avoid reaping a recycled PID belonging to an unrelated process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProcessIdentity {
    pub(crate) pid: u32,
    pub(crate) start_time: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) boot_id: Option<String>,
}

/// Result of attempting PID+start-time verified orphan reaping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OrphanReapOutcome {
    NotRunning,
    StartTimeMismatch,
    BootIdMismatch,
    SelfOrProtected,
    Reaped,
    Failed,
}

/// Result of running macOS `tmutil addexclusion` + `isexcluded` verification.
#[cfg(any(target_os = "macos", all(unix, test)))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TmutilOutcome {
    Excluded,
    NotExcluded,
    TimedOut,
    Failed,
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

/// Validates a named persistent profile identifier (`[A-Za-z0-9][A-Za-z0-9_-]{0,63}`).
pub(crate) fn validate_profile_name(name: &str) -> Result<(), ProfileSecurityError> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_PROFILE_NAME_LEN {
        return Err(ProfileSecurityError::InvalidName);
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return Err(ProfileSecurityError::InvalidName);
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
    {
        return Err(ProfileSecurityError::InvalidName);
    }
    Ok(())
}

/// Resolves `<data_dir>/browser-profiles/<name>` after validating `name`.
pub(crate) fn persistent_profile_path(
    data_dir: &Path,
    name: &str,
) -> Result<PathBuf, ProfileSecurityError> {
    validate_profile_name(name)?;
    Ok(data_dir.join("browser-profiles").join(name))
}

/// Creates `path` with mode `0700` if absent, then verifies via an `O_NOFOLLOW` descriptor on Unix
/// (or reparse-point check on Windows) that it is a real directory owned by the current user with
/// strict `0700` permissions. Existing symlinks or looser permissions are rejected without chmod.
pub(crate) fn ensure_secure_dir(path: &Path) -> Result<(), ProfileSecurityError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(ProfileSecurityError::Symlink);
            }
            if !meta.file_type().is_dir() {
                return Err(ProfileSecurityError::NotDirectory);
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            match builder.create(path) {
                Ok(()) => {}
                Err(create_err) if create_err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(create_err) => return Err(ProfileSecurityError::Io(create_err.to_string())),
            }
        }
        Err(err) => return Err(ProfileSecurityError::Io(err.to_string())),
    }
    verify_secure_dir(path)
}

#[cfg(unix)]
fn verify_dir_mode(path: &Path, require_0700: bool) -> Result<(), ProfileSecurityError> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| ProfileSecurityError::Io("path contains NUL byte".to_owned()))?;
    // SAFETY: `c_path` is a valid NUL-terminated path; `O_NOFOLLOW | O_DIRECTORY | O_CLOEXEC`
    // atomically rejects symlinks and non-directories without following the final component.
    let raw_fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw_fd < 0 {
        let err = std::io::Error::last_os_error();
        return Err(match err.raw_os_error() {
            Some(libc::ELOOP) => ProfileSecurityError::Symlink,
            Some(libc::ENOTDIR) => match std::fs::symlink_metadata(path) {
                Ok(m) if m.file_type().is_symlink() => ProfileSecurityError::Symlink,
                _ => ProfileSecurityError::NotDirectory,
            },
            _ => ProfileSecurityError::Io(err.to_string()),
        });
    }
    // SAFETY: `raw_fd` was just returned by a successful `open` call.
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is open and `stat` is valid writable storage.
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut stat) } != 0 {
        return Err(ProfileSecurityError::Io(
            std::io::Error::last_os_error().to_string(),
        ));
    }
    if (stat.st_mode & libc::S_IFMT) != libc::S_IFDIR {
        return Err(ProfileSecurityError::NotDirectory);
    }
    // SAFETY: `geteuid` has no preconditions and never fails.
    if stat.st_uid != unsafe { libc::geteuid() } {
        return Err(ProfileSecurityError::WrongOwner);
    }
    if require_0700 && (stat.st_mode & 0o777) != 0o700 {
        return Err(ProfileSecurityError::InsecurePermissions);
    }
    Ok(())
}

#[cfg(unix)]
fn verify_secure_dir(path: &Path) -> Result<(), ProfileSecurityError> {
    verify_dir_mode(path, true)
}

#[cfg(windows)]
fn verify_dir_mode(path: &Path, _require_0700: bool) -> Result<(), ProfileSecurityError> {
    verify_secure_dir(path)
}

#[cfg(windows)]
fn verify_secure_dir(path: &Path) -> Result<(), ProfileSecurityError> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    let meta =
        std::fs::symlink_metadata(path).map_err(|e| ProfileSecurityError::Io(e.to_string()))?;
    if meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    {
        return Err(ProfileSecurityError::Symlink);
    }
    if !meta.file_type().is_dir() {
        return Err(ProfileSecurityError::NotDirectory);
    }
    Ok(())
}

/// Prepares and validates both `profile_dir` and `<profile_dir>/crashpad` as owner-only `0700`
/// non-symlink directories, returning the isolated `crashpad` path for `BREAKPAD_DUMP_LOCATION`.
pub(crate) fn prepare_profile_dirs(
    profile_dir: &Path,
    ensure_profiles_parent: bool,
) -> Result<PathBuf, ProfileSecurityError> {
    if ensure_profiles_parent && let Some(parent) = profile_dir.parent() {
        if let Some(grandparent) = parent.parent()
            && !grandparent.exists()
        {
            std::fs::create_dir_all(grandparent)
                .map_err(|e| ProfileSecurityError::Io(e.to_string()))?;
        }
        match std::fs::symlink_metadata(parent) {
            Ok(_) => verify_dir_mode(parent, false)?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                #[cfg_attr(not(unix), allow(unused_mut))]
                let mut builder = std::fs::DirBuilder::new();
                #[cfg(unix)]
                std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
                builder
                    .create(parent)
                    .map_err(|e| ProfileSecurityError::Io(e.to_string()))?;
                verify_secure_dir(parent)?;
            }
            Err(err) => return Err(ProfileSecurityError::Io(err.to_string())),
        }
    }
    ensure_secure_dir(profile_dir)?;
    let crashpad = profile_dir.join("crashpad");
    ensure_secure_dir(&crashpad)?;
    Ok(crashpad)
}

/// Removes stale Chromium `SingletonLock` / `SingletonSocket` / `SingletonCookie` entries after
/// exclusive `flock` ownership is held and any verified orphan browser has exited.
pub(crate) fn clean_stale_chromium_singletons(profile_dir: &Path) {
    for name in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
        let _ = std::fs::remove_file(profile_dir.join(name));
    }
}

/// Merges `"printing": { "enabled": false }` into `<profile_dir>/Default/Preferences` atomically
/// before Chromium starts so headed sessions never open a blocking OS print dialog.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn write_disable_printing_preference(profile_dir: &Path) -> std::io::Result<()> {
    let default_dir = profile_dir.join("Default");
    match std::fs::symlink_metadata(&default_dir) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder.create(&default_dir)?;
        }
        Err(err) => return Err(err),
    }
    verify_dir_mode(&default_dir, false).map_err(|err| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("Default profile directory failed security check: {err:?}"),
        )
    })?;

    let prefs_path = default_dir.join("Preferences");
    let mut read_opts = OpenOptions::new();
    read_opts.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut read_opts, libc::O_NOFOLLOW);
    let mut root: Map<String, Value> = match read_opts.open(&prefs_path) {
        Ok(mut file) => {
            let mut raw = String::new();
            let _ = std::io::Read::read_to_string(&mut file, &mut raw);
            serde_json::from_str::<Value>(&raw)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default()
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Map::new(),
        Err(err) => return Err(err),
    };

    let printing = root
        .entry("printing".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(obj) = printing.as_object_mut() {
        obj.insert("enabled".to_owned(), Value::Bool(false));
    } else {
        *printing = json!({"enabled": false});
    }

    let bytes = serde_json::to_vec(&Value::Object(root)).map_err(std::io::Error::other)?;
    let tmp = default_dir.join(format!("Preferences.tmp-{}", random_nonce()));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut file = opts.open(&tmp)?;
    if let Err(err) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    drop(file);
    if let Err(err) = std::fs::rename(&tmp, &prefs_path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Returns the kernel boot ID on Linux so persisted start ticks never false-match across reboots.
pub(crate) fn current_boot_id() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let raw = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
        let trimmed = raw.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Reads the OS-native start timestamp of `pid` (Linux `/proc/<pid>/stat` field 22, macOS
/// `proc_pidinfo` `pbi_start_tvsec`/`usec`, Windows `GetProcessTimes` creation FILETIME).
/// Returns `None` if the process does not exist or is a zombie.
pub(crate) fn process_start_time(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        let raw = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        parse_linux_proc_stat_start_time(&raw)
    }
    #[cfg(target_os = "macos")]
    {
        let raw_pid = i32::try_from(pid).ok()?;
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let expected = i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
        // SAFETY: `info` is properly sized and aligned for `PROC_PIDTBSDINFO`.
        let written = unsafe {
            libc::proc_pidinfo(
                raw_pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                expected,
            )
        };
        if written < expected || info.pbi_status == libc::SZOMB {
            return None;
        }
        Some(
            info.pbi_start_tvsec
                .saturating_mul(1_000_000)
                .saturating_add(info.pbi_start_tvusec),
        )
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{
            GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        };
        // SAFETY: Win32 handle lifecycle is scoped strictly inside this block.
        unsafe {
            let handle = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            );
            if handle.is_null() {
                return None;
            }
            let alive = WaitForSingleObject(handle, 0) == WAIT_TIMEOUT;
            let mut creation: FILETIME = std::mem::zeroed();
            let mut exit: FILETIME = std::mem::zeroed();
            let mut kernel: FILETIME = std::mem::zeroed();
            let mut user: FILETIME = std::mem::zeroed();
            let ok = alive
                && GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) != 0;
            CloseHandle(handle);
            ok.then(|| {
                (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime)
            })
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = pid;
        None
    }
}

/// Parses Linux `/proc/<pid>/stat` field 22 (`starttime`), rejecting zombies (`Z`) and dead (`X`).
#[cfg(target_os = "linux")]
pub(crate) fn parse_linux_proc_stat_start_time(stat: &str) -> Option<u64> {
    let after_comm = stat.rsplit_once(')')?.1;
    let mut fields = after_comm.split_whitespace();
    let state = fields.next()?;
    if matches!(state, "Z" | "X" | "x") {
        return None;
    }
    // Field 3 (`state`) was consumed as index 0; field 22 (`starttime`) is 19 items later (index 18 of remaining).
    fields.nth(18)?.parse::<u64>().ok()
}

impl ProcessIdentity {
    /// Captures the live `(pid, start_time, boot_id)` identity of `pid`.
    pub(crate) fn for_pid(pid: u32) -> Option<Self> {
        Some(Self {
            pid,
            start_time: process_start_time(pid)?,
            boot_id: current_boot_id(),
        })
    }
}

/// Atomically persists the launched browser's [`ProcessIdentity`] for orphan verification.
pub(crate) fn write_orphan_record(profile_dir: &Path, identity: &ProcessIdentity) {
    let Ok(bytes) = serde_json::to_vec(identity) else {
        return;
    };
    let tmp = profile_dir.join(format!("{ORPHAN_FILE_NAME}.tmp-{}", random_nonce()));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    if let Ok(mut file) = opts.open(&tmp) {
        if file
            .write_all(&bytes)
            .and_then(|()| file.sync_all())
            .is_ok()
        {
            drop(file);
            if std::fs::rename(&tmp, profile_dir.join(ORPHAN_FILE_NAME)).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// Reads a previously recorded orphan browser identity from `profile_dir`, if present.
pub(crate) fn read_orphan_record(profile_dir: &Path) -> Option<ProcessIdentity> {
    let path = profile_dir.join(ORPHAN_FILE_NAME);
    if std::fs::symlink_metadata(&path)
        .ok()?
        .file_type()
        .is_symlink()
    {
        return None;
    }
    let raw = std::fs::read_to_string(&path).ok()?;
    serde_json::from_str::<ProcessIdentity>(&raw).ok()
}

/// Clears the orphan browser identity record on clean shutdown.
pub(crate) fn clear_orphan_record(profile_dir: &Path) {
    let _ = std::fs::remove_file(profile_dir.join(ORPHAN_FILE_NAME));
}

/// Terminates `recorded` ONLY when both PID and OS start-time (and Linux boot ID) match the live
/// process, preventing recycled PIDs of unrelated processes from ever being signalled.
pub(crate) fn reap_verified_orphan(
    recorded: &ProcessIdentity,
    term_wait: Duration,
) -> OrphanReapOutcome {
    if recorded.pid <= 1 || recorded.pid == std::process::id() {
        return OrphanReapOutcome::SelfOrProtected;
    }
    if let (Some(expected_boot), Some(actual_boot)) = (&recorded.boot_id, current_boot_id())
        && expected_boot != &actual_boot
    {
        return OrphanReapOutcome::BootIdMismatch;
    }
    match process_start_time(recorded.pid) {
        None => return OrphanReapOutcome::NotRunning,
        Some(actual) if actual != recorded.start_time => {
            return OrphanReapOutcome::StartTimeMismatch;
        }
        Some(_) => {}
    }

    #[cfg(unix)]
    {
        let Ok(raw_pid) = i32::try_from(recorded.pid) else {
            return OrphanReapOutcome::SelfOrProtected;
        };
        // Signal the process group only when this orphan is itself the group leader.
        // SAFETY: `getpgid` and `kill` operate on the verified live PID.
        let target = unsafe {
            if libc::getpgid(raw_pid) == raw_pid {
                -raw_pid
            } else {
                raw_pid
            }
        };
        // SAFETY: `target` was verified to match `(pid, start_time)` immediately above.
        unsafe {
            libc::kill(target, libc::SIGTERM);
        }
        let deadline = std::time::Instant::now() + term_wait;
        while std::time::Instant::now() < deadline {
            if process_start_time(recorded.pid) != Some(recorded.start_time) {
                return OrphanReapOutcome::Reaped;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if process_start_time(recorded.pid) == Some(recorded.start_time) {
            // SAFETY: re-verified `(pid, start_time)` still matches before escalating to SIGKILL.
            unsafe {
                libc::kill(target, libc::SIGKILL);
            }
            let kill_deadline = std::time::Instant::now() + Duration::from_secs(1);
            while std::time::Instant::now() < kill_deadline {
                if process_start_time(recorded.pid) != Some(recorded.start_time) {
                    return OrphanReapOutcome::Reaped;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            if process_start_time(recorded.pid) == Some(recorded.start_time) {
                return OrphanReapOutcome::Failed;
            }
        }
        OrphanReapOutcome::Reaped
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{
            GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
        };
        let _ = term_wait;
        // SAFETY: verifies process creation time on the opened handle before terminating it.
        unsafe {
            let handle = OpenProcess(
                PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                recorded.pid,
            );
            if handle.is_null() {
                return OrphanReapOutcome::Failed;
            }
            let alive = WaitForSingleObject(handle, 0) == WAIT_TIMEOUT;
            let mut creation: FILETIME = std::mem::zeroed();
            let mut exit: FILETIME = std::mem::zeroed();
            let mut kernel: FILETIME = std::mem::zeroed();
            let mut user: FILETIME = std::mem::zeroed();
            let matches = alive
                && GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) != 0
                && ((u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
                    == recorded.start_time;
            let outcome = if matches && TerminateProcess(handle, 1) != 0 {
                if WaitForSingleObject(handle, 2_000) == WAIT_OBJECT_0 {
                    OrphanReapOutcome::Reaped
                } else {
                    OrphanReapOutcome::Failed
                }
            } else if !matches {
                OrphanReapOutcome::StartTimeMismatch
            } else {
                OrphanReapOutcome::Failed
            };
            CloseHandle(handle);
            outcome
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = term_wait;
        OrphanReapOutcome::Failed
    }
}

/// Runs a short-lived command with a strict blocking timeout under `spawn_guard` and kills its
/// whole process tree on timeout.
#[cfg(any(target_os = "macos", all(unix, test)))]
fn run_bounded_tool(
    binary: &Path,
    args: &[&std::ffi::OsStr],
    timeout: Duration,
) -> Result<std::process::Output, bool> {
    use goat2_engine_api::spawn_guard::{NoConsoleWindow as _, ProcessTree, spawn_locked};
    use std::io::Read;
    use std::process::{Command, Stdio};

    let mut cmd = Command::new(binary);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.no_console_window();
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);

    let (mut child, tree) =
        ProcessTree::spawn_std(&mut cmd, |c| spawn_locked(|| c.spawn())).map_err(|_| false)?;
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() >= deadline => {
                #[cfg(unix)]
                if let Ok(pgid) = i32::try_from(child.id()) {
                    // SAFETY: `child` is unreaped so its process group id is still pinned.
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                }
                tree.close();
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_reader.join();
                let _ = err_reader.join();
                return Err(true);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => {
                tree.close();
                let _ = child.kill();
                let _ = child.wait();
                return Err(false);
            }
        }
    };
    tree.release();
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

/// Excludes `path` from macOS Time Machine backups via `/usr/bin/tmutil addexclusion` and verifies
/// the result via `tmutil isexcluded`, each bounded by `timeout` (1s in production).
#[cfg(any(target_os = "macos", all(unix, test)))]
pub(crate) fn exclude_from_time_machine_with(
    tmutil_bin: &Path,
    path: &Path,
    timeout: Duration,
) -> TmutilOutcome {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let add_args = [std::ffi::OsStr::new("addexclusion"), target.as_os_str()];
    match run_bounded_tool(tmutil_bin, &add_args, timeout) {
        Ok(out) if out.status.success() => {}
        Err(true) => return TmutilOutcome::TimedOut,
        _ => return TmutilOutcome::Failed,
    }
    let check_args = [std::ffi::OsStr::new("isexcluded"), target.as_os_str()];
    match run_bounded_tool(tmutil_bin, &check_args, timeout) {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            if text.trim_start().starts_with("[Excluded]") {
                TmutilOutcome::Excluded
            } else {
                TmutilOutcome::NotExcluded
            }
        }
        Err(true) => TmutilOutcome::TimedOut,
        _ => TmutilOutcome::Failed,
    }
}

/// Applies macOS Time Machine exclusion to a persistent profile directory (no-op on other OSes).
#[cfg(target_os = "macos")]
pub(crate) fn exclude_from_time_machine(path: &Path) -> TmutilOutcome {
    exclude_from_time_machine_with(Path::new("/usr/bin/tmutil"), path, TMUTIL_TIMEOUT)
}

/// Opens and exclusively `flock`s `<profile_dir>/.goat2-cdp.flock` (never unlinked on drop).
fn acquire_os_flock(profile_dir: &Path, metadata_path: &Path) -> Result<File, ProfileLockError> {
    let flock_path = profile_dir.join(FLOCK_FILE_NAME);
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts.open(&flock_path).map_err(|err| {
        #[cfg(unix)]
        if err.raw_os_error() == Some(libc::ELOOP) {
            return ProfileLockError::Io("profile flock path is a symlink".to_owned());
        }
        ProfileLockError::Io(err.to_string())
    })?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => {
            let pid = read_lock_payload(metadata_path).map_or(0, |p| p.pid);
            Err(ProfileLockError::AlreadyHeld { pid })
        }
        Err(std::fs::TryLockError::Error(err)) => Err(ProfileLockError::Io(err.to_string())),
    }
}

/// Kernel-enforced (`flock`) + ownership-checked RAII profile lock.
#[derive(Debug)]
pub(crate) struct ProfileLock {
    flock_file: File,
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
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut file = opts.open(&tmp)?;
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
    /// Exclusively locks `profile_dir` via OS `flock` (`LOCK_EX | LOCK_NB`) and atomically creates
    /// `<profile_dir>/.goat2-cdp.lock`, reclaiming stale metadata locks whose PID is dead or whose
    /// heartbeat has expired past `stale_after`.
    pub(crate) fn acquire(
        profile_dir: &Path,
        stale_after: Duration,
    ) -> Result<Self, ProfileLockError> {
        let path = profile_dir.join(LOCK_FILE_NAME);
        let flock_file = acquire_os_flock(profile_dir, &path)?;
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
                        flock_file,
                        path,
                        pid,
                        started_at_ms: now,
                        nonce,
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    let Some(existing) = read_lock_payload(&path) else {
                        if !lockfile_older_than(&path, CORRUPT_LOCK_GRACE) {
                            let _ = flock_file.unlock();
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
                        let _ = flock_file.unlock();
                        return Err(ProfileLockError::AlreadyHeld { pid: existing.pid });
                    }
                    let reclaim_tmp =
                        profile_dir.join(format!("{LOCK_FILE_NAME}.reclaim-{}", random_nonce()));
                    if std::fs::rename(&path, &reclaim_tmp).is_ok() {
                        let _ = std::fs::remove_file(&reclaim_tmp);
                    }
                }
                Err(err) => {
                    let _ = flock_file.unlock();
                    return Err(ProfileLockError::Io(err.to_string()));
                }
            }
        }
        let _ = flock_file.unlock();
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
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let mut file = opts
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
        let _ = self.flock_file.unlock();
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
