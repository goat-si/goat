//! Windows CUA host-side app identity resolution and path normalization.
//!
//! Single source of truth for turning a `list_apps` row + process PID into a stable, normalized
//! executable identity on Windows without falling back to ephemeral `pid <N>` keys:
//! - Uses `cua-driver` `0.73.1-goat.14+` `launch_path` (normalized) even when `bundle_id` is null.
//! - When both `bundle_id` and `launch_path` are absent/null (`0.73.1-goat.13` or edge processes),
//!   resolves the process executable image path host-side via a single Win32
//!   `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` handle (`GetExitCodeProcess == STILL_ACTIVE`,
//!   `GetProcessTimes`, `QueryFullProcessImageNameW`, and fail-closed
//!   `uipi::is_handle_same_or_lower_privilege`).
//! - Fails closed to `Unresolved` (ephemeral `pid <N>`) on access denied, elevated/UIPI targets,
//!   exited processes, or path/image mismatch. A window of the shared UWP container
//!   `ApplicationFrameHost.exe` is identified by [super::windows_hosted], one window at a time.
//! - Always enforces `approvals::is_excluded` on all reported fields and on any readable live
//!   kernel image path, and never promotes a bare process name (`name` / `app_name`) to a stable
//!   approval identity.

use serde_json::{Map, Value};

use super::approvals::{is_ephemeral_pid_key, is_excluded};
use super::manifest::{app_key, is_executable_path};
use super::windows_hosted::{names_packaged_app, packaged_app_id, resolve_hosted_window};

/// Shared Windows UWP container executable. Never promoted to a persistent executable identity
/// because it hosts unrelated apps (Calculator, Photos, Windows Settings, Windows Security).
const SHARED_UWP_HOST_EXECUTABLES: &[&str] = &["applicationframehost", "applicationframehost.exe"];

/// Snapshot captured atomically from a single `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)`
/// handle on Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveProcessProbe {
    pub image_path: String,
    pub same_or_lower_privilege: bool,
    pub start_time_us: u64,
}

/// Outcome of probing a live Windows PID on a single process handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveProbeOutcome {
    Alive(LiveProcessProbe),
    /// `OpenProcess` or image query failed with `ERROR_ACCESS_DENIED` (e.g., SYSTEM, PPL,
    /// other-user, or protected elevated process). Always fails closed.
    AccessDenied,
    /// Process exited, does not exist, or query unavailable (including non-Windows platforms).
    Unavailable,
}

/// Resolved host-side identity of a Windows app/window binding target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowsRowIdentity {
    /// Stable, canonical app identifier (AUMID, bundle id, or normalized Windows executable path).
    Stable(String),
    /// One window of `ApplicationFrameHost.exe`: the app it shows, when Windows names it, and the
    /// admission key of that window alone.
    HostedWindow { app: Option<String>, window: String },
    /// Proven excluded app (GOAT itself, credential manager, security/settings tool).
    Excluded,
    /// No stable identity could be safely proven (elevated/UIPI, access denied, exited, or UWP
    /// host without AUMID): caller fails closed to ephemeral `pid <N>`.
    Unresolved,
    /// Live HWND owner PID changed around the probe (TOCTOU / window closed or reassigned).
    StaleWindowOwner,
}

/// Returns `true` when `raw` looks like a Windows filesystem/device path (drive letter, backslash,
/// or UNC/double-slash prefix) rather than a reverse-DNS bundle id or UWP AUMID.
pub fn looks_like_windows_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let bytes = trimmed.as_bytes();
    let has_drive_prefix = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    has_drive_prefix
        || trimmed.starts_with('\\')
        || trimmed.starts_with("//")
        || trimmed.contains('\\')
}

/// True when `path_or_name` names Windows' shared `ApplicationFrameHost.exe` UWP container.
pub fn is_shared_uwp_host_executable(path_or_name: &str) -> bool {
    let lower = path_or_name.trim().to_ascii_lowercase();
    let raw_basename = lower.rsplit(['/', '\\']).next().unwrap_or("");
    let basename = raw_basename
        .split(':')
        .next()
        .unwrap_or(raw_basename)
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    SHARED_UWP_HOST_EXECUTABLES.contains(&basename)
}

fn valid_windows_component(component: &str) -> bool {
    if component.is_empty() || component == "." || component == ".." {
        return false;
    }
    if component.ends_with('.') || component.ends_with(' ') {
        return false;
    }
    !component
        .chars()
        .any(|c| matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*'))
}

/// Validates and canonicalizes an absolute Windows executable path (`C:\...`, `C:/...`,
/// `\\server\share\...`, `\\?\C:\...`, `\\?\UNC\server\share\...`) into its lowercase
/// `manifest::app_key` form.
///
/// Rejects bare process names, relative/drive-relative paths, Win32 device namespace paths
/// (`\\.\`, `//./`), non-drive/non-UNC extended paths (`\\?\Volume{...}`, `\\?\GlobalRoot\...`),
/// forward slashes inside `\\?\` paths, trailing separators, consecutive separators, `.`/`..`
/// traversal, NTFS alternate data streams (`:`), invalid Win32 filename chars, trailing dots or
/// spaces on components, control characters, and Unicode line/paragraph separators.
pub fn normalize_windows_executable_path(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw != raw.trim()
        || raw
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        || raw.ends_with('\\')
        || raw.ends_with('/')
    {
        return None;
    }
    let trimmed = raw;

    let (is_unc, components_str) = if let Some(ext_rest) = trimmed.strip_prefix(r"\\?\") {
        // Win32 extended-length `\\?\` paths do not normalize forward slashes.
        if trimmed.contains('/') {
            return None;
        }
        let ext_bytes = ext_rest.as_bytes();
        if ext_bytes.len() >= 4 && ext_bytes[..4].eq_ignore_ascii_case(b"unc\\") {
            (true, &ext_rest[4..])
        } else if ext_bytes.len() >= 4
            && ext_bytes[0].is_ascii_alphabetic()
            && ext_bytes[1] == b':'
            && ext_bytes[2] == b'\\'
        {
            (false, &ext_rest[3..])
        } else {
            return None;
        }
    } else {
        let backslash = trimmed.replace('/', "\\");
        if backslash.starts_with(r"\\.\") || backslash.starts_with(r"\\?\") {
            return None;
        }
        let bytes = backslash.as_bytes();
        if bytes.len() >= 4
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
        {
            // Borrow from a freshly normalized copy below by validating segments here.
            let mut seg_count = 0usize;
            for seg in backslash[3..].split('\\') {
                if !valid_windows_component(seg) {
                    return None;
                }
                seg_count += 1;
            }
            if seg_count == 0 {
                return None;
            }
            let normalized = app_key(&backslash);
            return is_executable_path(&normalized).then_some(normalized);
        } else if let Some(unc_rest) = backslash.strip_prefix(r"\\") {
            let mut seg_count = 0usize;
            for seg in unc_rest.split('\\') {
                if !valid_windows_component(seg) {
                    return None;
                }
                seg_count += 1;
            }
            if seg_count < 3 {
                return None;
            }
            let normalized = app_key(&backslash);
            return is_executable_path(&normalized).then_some(normalized);
        } else {
            return None;
        }
    };

    let min_segments = if is_unc { 3 } else { 1 };
    let mut seg_count = 0usize;
    for seg in components_str.split('\\') {
        if !valid_windows_component(seg) {
            return None;
        }
        seg_count += 1;
    }
    if seg_count < min_segments {
        return None;
    }
    let normalized = app_key(trimmed);
    is_executable_path(&normalized).then_some(normalized)
}

fn non_empty_field<'a>(row: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a str> {
    row?.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

/// Extracts a pure, field-only app identifier from a `list_apps` row:
/// `bundle_id` -> `executable` -> normalized Windows `launch_path`.
/// Never falls back to bare `name` and never promotes `ApplicationFrameHost.exe` or malformed
/// Windows paths.
pub fn bundle_of_row(row: &Map<String, Value>) -> Option<String> {
    // A package's launch path names the app, its bundle id only the package.
    if let Some(id) = ["launch_path", "bundle_id"]
        .into_iter()
        .filter_map(|key| non_empty_field(Some(row), key))
        .find_map(packaged_app_id)
    {
        return Some(id.to_owned());
    }
    if let Some(b) = non_empty_field(Some(row), "bundle_id") {
        if is_shared_uwp_host_executable(b) {
            return None;
        }
        if !is_ephemeral_pid_key(b) {
            if looks_like_windows_path(b) {
                if let Some(norm) = normalize_windows_executable_path(b)
                    && !is_shared_uwp_host_executable(&norm)
                {
                    return Some(norm);
                }
            } else {
                return Some(b.to_owned());
            }
        }
    }
    if let Some(exe) = non_empty_field(Some(row), "executable")
        && !is_ephemeral_pid_key(exe)
    {
        if looks_like_windows_path(exe) {
            if let Some(norm) = normalize_windows_executable_path(exe)
                && !is_shared_uwp_host_executable(&norm)
            {
                return Some(norm);
            }
        } else if exe.starts_with('/') {
            return Some(exe.to_owned());
        }
    }
    if let Some(lp) = non_empty_field(Some(row), "launch_path")
        && let Some(norm) = normalize_windows_executable_path(lp)
        && !is_shared_uwp_host_executable(&norm)
    {
        return Some(norm);
    }
    None
}

/// Resolve app identity using live process and window ownership probes.
#[allow(
    clippy::too_many_arguments,
    reason = "injectable probes keep live OS FFI decoupled from deterministic security tests"
)]
pub fn resolve_windows_row_identity_with(
    row: Option<&Map<String, Value>>,
    pid: u64,
    requested_window: u64,
    extra_names: &[&str],
    window_owner: &dyn Fn(u64) -> Option<u32>,
    probe_process: &dyn Fn(u32) -> LiveProbeOutcome,
    is_host_owned: &dyn Fn(u32) -> bool,
) -> WindowsRowIdentity {
    let pid32 = u32::try_from(pid).ok().filter(|&p| p > 0);
    let owner_before = if requested_window > 0 {
        let owner = window_owner(requested_window);
        if let (Some(live), Some(expected)) = (owner, pid32)
            && live != expected
        {
            return WindowsRowIdentity::StaleWindowOwner;
        }
        owner
    } else {
        None
    };

    if pid32.is_some_and(is_host_owned) {
        return WindowsRowIdentity::Excluded;
    }

    let executable = non_empty_field(row, "executable");
    let launch_path = non_empty_field(row, "launch_path");
    let package = launch_path
        .and_then(packaged_app_id)
        .or_else(|| non_empty_field(row, "bundle_id").and_then(packaged_app_id));
    let bundle_id = package.or_else(|| non_empty_field(row, "bundle_id"));
    let launch_path = launch_path.filter(|path| packaged_app_id(path).is_none());
    let row_name = non_empty_field(row, "name");

    if [
        bundle_id,
        non_empty_field(row, "bundle_id"),
        executable,
        non_empty_field(row, "launch_path"),
        row_name,
    ]
    .into_iter()
    .flatten()
    .chain(extra_names.iter().copied())
    .any(is_excluded)
    {
        return WindowsRowIdentity::Excluded;
    }

    let live_probe = pid32
        .map(probe_process)
        .unwrap_or(LiveProbeOutcome::Unavailable);

    if requested_window > 0 {
        let owner_after = window_owner(requested_window);
        if owner_before.is_some() && owner_after != owner_before {
            return WindowsRowIdentity::StaleWindowOwner;
        }
        if let (Some(live), Some(expected)) = (owner_after, pid32)
            && live != expected
        {
            return WindowsRowIdentity::StaleWindowOwner;
        }
    }

    let live_norm = match &live_probe {
        LiveProbeOutcome::Alive(info) => {
            if is_excluded(&info.image_path) {
                return WindowsRowIdentity::Excluded;
            }
            let norm = normalize_windows_executable_path(&info.image_path);
            if norm.as_deref().is_some_and(is_excluded) {
                return WindowsRowIdentity::Excluded;
            }
            if !info.same_or_lower_privilege {
                return WindowsRowIdentity::Unresolved;
            }
            norm
        }
        LiveProbeOutcome::AccessDenied => return WindowsRowIdentity::Unresolved,
        LiveProbeOutcome::Unavailable => None,
    };

    // The driver authorizes a running process by its image path, so a known path is the identity of
    // a packaged app too.
    let bundle_id = bundle_id.filter(|_| package.is_none() || live_norm.is_none());

    // If the live kernel image path is known, verify any Windows-path row field agrees with it.
    // A row of the shared UWP host names the process, never one of its windows.
    if let Some(ref live_path) = live_norm {
        if is_shared_uwp_host_executable(live_path) {
            return WindowsRowIdentity::Unresolved;
        }
        for candidate in [executable, launch_path].into_iter().flatten() {
            match normalize_windows_executable_path(candidate) {
                Some(norm) if norm == *live_path => {}
                _ => return WindowsRowIdentity::Unresolved,
            }
        }
        if let Some(b) = bundle_id
            && looks_like_windows_path(b)
        {
            match normalize_windows_executable_path(b) {
                Some(norm) if norm == *live_path => {}
                _ => return WindowsRowIdentity::Unresolved,
            }
        }
    }

    let resolved = if let Some(b) = bundle_id {
        if is_ephemeral_pid_key(b) || is_shared_uwp_host_executable(b) {
            None
        } else if looks_like_windows_path(b) {
            normalize_windows_executable_path(b).filter(|p| !is_shared_uwp_host_executable(p))
        } else {
            Some(b.to_owned())
        }
    } else if let Some(exe) = executable {
        normalize_windows_executable_path(exe).filter(|p| !is_shared_uwp_host_executable(p))
    } else if let Some(lp) = launch_path {
        normalize_windows_executable_path(lp).filter(|p| !is_shared_uwp_host_executable(p))
    } else {
        live_norm.filter(|p| !is_shared_uwp_host_executable(p))
    };

    match resolved {
        Some(id) if is_excluded(&id) => WindowsRowIdentity::Excluded,
        Some(id) => WindowsRowIdentity::Stable(id),
        None => WindowsRowIdentity::Unresolved,
    }
}

/// Live host-side Windows identity resolution for a `bind_app` row/window.
pub fn resolve_windows_row_identity_live(
    row: Option<&Map<String, Value>>,
    pid: u64,
    requested_window: u64,
    extra_names: &[&str],
) -> WindowsRowIdentity {
    let identity = resolve_windows_row_identity_with(
        row,
        pid,
        requested_window,
        extra_names,
        &live_window_owner,
        &probe_windows_process,
        &super::pid_ownership::is_host_owned_pid,
    );
    match identity {
        WindowsRowIdentity::Excluded | WindowsRowIdentity::StaleWindowOwner => identity,
        _ => resolve_hosted_window(pid, requested_window).unwrap_or(identity),
    }
}

/// Pure, field-only row matcher (zero Win32 syscalls) checking `bundle_id`, `executable`, and
/// normalized Windows `launch_path`. Used for O(N) `list_apps` scans before O(1) live PID checks.
pub fn row_matches_app_id_fields(row: &Map<String, Value>, wanted: &str) -> bool {
    if is_shared_uwp_host_executable(wanted) || is_ephemeral_pid_key(wanted) {
        return false;
    }
    if row.get("bundle_id").and_then(Value::as_str) == Some(wanted)
        || row.get("executable").and_then(Value::as_str) == Some(wanted)
    {
        return true;
    }
    if let Some(wanted) = packaged_app_id(wanted) {
        return bundle_of_row(row)
            .is_some_and(|id| id.eq_ignore_ascii_case(wanted) || names_packaged_app(wanted, &id));
    }
    let Some(wanted_norm) = normalize_windows_executable_path(wanted) else {
        return false;
    };
    if is_shared_uwp_host_executable(&wanted_norm) {
        return false;
    }
    for field in ["bundle_id", "executable", "launch_path"] {
        if let Some(raw) = non_empty_field(Some(row), field)
            && normalize_windows_executable_path(raw).as_deref() == Some(wanted_norm.as_str())
        {
            return true;
        }
    }
    false
}

/// Returns `true` if `row` matches a caller-supplied `wanted` bundle/app id across `bundle_id`,
/// `executable`, and normalized Windows `launch_path` (with injectable live PID fallback).
pub fn row_matches_app_id_with(
    row: &Map<String, Value>,
    wanted: &str,
    probe_process: &dyn Fn(u32) -> LiveProbeOutcome,
) -> bool {
    if row_matches_app_id_fields(row, wanted) {
        return true;
    }
    if is_shared_uwp_host_executable(wanted) || is_ephemeral_pid_key(wanted) {
        return false;
    }
    let Some(wanted_norm) = normalize_windows_executable_path(wanted) else {
        return false;
    };
    if is_shared_uwp_host_executable(&wanted_norm) {
        return false;
    }
    // On `0.73.1-goat.13` where bundle_id/executable/launch_path are all absent, match a running
    // row against its live non-elevated Windows executable image path.
    if non_empty_field(Some(row), "bundle_id").is_none()
        && non_empty_field(Some(row), "executable").is_none()
        && non_empty_field(Some(row), "launch_path").is_none()
        && row.get("running") != Some(&Value::Bool(false))
        && let Some(pid) = row
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok())
            .filter(|&p| p > 0)
        && let LiveProbeOutcome::Alive(info) = probe_process(pid)
        && info.same_or_lower_privilege
        && normalize_windows_executable_path(&info.image_path).as_deref()
            == Some(wanted_norm.as_str())
    {
        return true;
    }
    false
}

/// Live row matcher used by `bind.rs` and `desktop/windows.rs`.
pub fn row_matches_app_id(row: &Map<String, Value>, wanted: &str) -> bool {
    row_matches_app_id_with(row, wanted, &probe_windows_process)
}

/// Live PID matcher for `match_bind_window` when `list_apps` had no row for `pid` on Windows
/// (`0.73.1-goat.13` or freshly spawned process).
pub fn pid_matches_windows_app_id(pid: u64, wanted: &str) -> bool {
    let Some(wanted_norm) = normalize_windows_executable_path(wanted) else {
        return false;
    };
    if is_shared_uwp_host_executable(&wanted_norm) {
        return false;
    }
    let Some(pid32) = u32::try_from(pid).ok().filter(|&p| p > 0) else {
        return false;
    };
    let LiveProbeOutcome::Alive(info) = probe_windows_process(pid32) else {
        return false;
    };
    info.same_or_lower_privilege
        && normalize_windows_executable_path(&info.image_path).as_deref()
            == Some(wanted_norm.as_str())
}

/// Resolves a live non-elevated, non-UWP-host normalized Windows executable path for `pid`.
/// Returns `None` on non-Windows, `pid <= 4`, exited processes, `ERROR_ACCESS_DENIED`, elevated
/// processes, or `ApplicationFrameHost.exe`.
pub fn query_non_elevated_process_image_path(pid: u32) -> Option<String> {
    match probe_windows_process(pid) {
        LiveProbeOutcome::Alive(info) if info.same_or_lower_privilege => {
            normalize_windows_executable_path(&info.image_path)
                .filter(|p| !is_shared_uwp_host_executable(p))
        }
        _ => None,
    }
}

/// Convenience helper returning the raw Win32 executable image path for a live `pid`
/// (`QueryFullProcessImageNameW` with `PROCESS_QUERY_LIMITED_INFORMATION`).
pub fn query_process_image_path_raw(pid: u32) -> Option<String> {
    match probe_windows_process(pid) {
        LiveProbeOutcome::Alive(info) => Some(info.image_path),
        _ => None,
    }
}

pub(super) fn live_window_owner(window_id: u64) -> Option<u32> {
    #[cfg(windows)]
    {
        super::uipi::window_owner_pid(window_id)
    }
    #[cfg(not(windows))]
    {
        let _ = window_id;
        None
    }
}

/// Probes `pid` atomically on a single `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` handle
/// (`GetExitCodeProcess == STILL_ACTIVE`, `GetProcessTimes`, `QueryFullProcessImageNameW`, and
/// fail-closed `uipi::is_handle_same_or_lower_privilege`).
pub fn probe_windows_process(pid: u32) -> LiveProbeOutcome {
    #[cfg(windows)]
    {
        win::probe_process(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        LiveProbeOutcome::Unavailable
    }
}

#[cfg(windows)]
mod win {
    use super::{LiveProbeOutcome, LiveProcessProbe};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, FILETIME, GetLastError, HANDLE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    const STILL_ACTIVE: u32 = 259;
    const INITIAL_PATH_UNITS: usize = 1024;
    const MAX_PATH_UNITS: usize = 32_768;

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was opened by `OpenProcess` and is closed exactly once here.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    fn filetime_to_us(ft: FILETIME) -> u64 {
        let ticks_100ns = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
        ticks_100ns / 10
    }

    pub(super) fn probe_process(pid: u32) -> LiveProbeOutcome {
        // PID 0 (System Idle) and PID 4 (System) are kernel processes, never controllable apps.
        if pid <= 4 {
            return LiveProbeOutcome::Unavailable;
        }
        // SAFETY: `OpenProcess` returns null on failure and an owned handle on success.
        let raw_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw_handle.is_null() {
            // SAFETY: `GetLastError` reads the calling thread's last-error value.
            let err = unsafe { GetLastError() };
            return if err == ERROR_ACCESS_DENIED {
                LiveProbeOutcome::AccessDenied
            } else {
                LiveProbeOutcome::Unavailable
            };
        }
        let handle = OwnedHandle(raw_handle);

        // Fail closed on exited/zombie processes whose handle is still held elsewhere.
        let mut exit_code: u32 = 0;
        // SAFETY: `handle.0` is a valid `PROCESS_QUERY_LIMITED_INFORMATION` handle.
        if unsafe { GetExitCodeProcess(handle.0, &mut exit_code) } == 0 || exit_code != STILL_ACTIVE
        {
            return LiveProbeOutcome::Unavailable;
        }

        let mut creation = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exit = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut kernel = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut user = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        // SAFETY: `handle.0` is valid and all four `FILETIME` pointers are writable.
        if unsafe { GetProcessTimes(handle.0, &mut creation, &mut exit, &mut kernel, &mut user) }
            == 0
        {
            return LiveProbeOutcome::Unavailable;
        }
        // Also reject any process with a non-zero exit timestamp (closes even an exit-code 259
        // collision with STILL_ACTIVE).
        if exit.dwLowDateTime != 0 || exit.dwHighDateTime != 0 {
            return LiveProbeOutcome::Unavailable;
        }
        let start_time_us = filetime_to_us(creation);
        if start_time_us == 0 {
            return LiveProbeOutcome::Unavailable;
        }

        let mut cap = INITIAL_PATH_UNITS;
        let image_path = loop {
            let mut buf = vec![0u16; cap];
            let mut size = u32::try_from(cap).unwrap_or(u32::MAX);
            // SAFETY: `buf` has capacity `size` UTF-16 code units; `handle.0` is valid.
            let ok =
                unsafe { QueryFullProcessImageNameW(handle.0, 0, buf.as_mut_ptr(), &mut size) };
            if ok != 0 {
                if size == 0 {
                    return LiveProbeOutcome::Unavailable;
                }
                let len = usize::try_from(size).unwrap_or(0).min(buf.len());
                let Some(path) = String::from_utf16(&buf[..len]).ok() else {
                    return LiveProbeOutcome::Unavailable;
                };
                break path;
            }
            // SAFETY: reads thread-local Win32 last-error code immediately after failed Win32 call.
            let err = unsafe { GetLastError() };
            if err == ERROR_INSUFFICIENT_BUFFER && cap < MAX_PATH_UNITS {
                cap = (cap * 2).min(MAX_PATH_UNITS);
                continue;
            }
            return if err == ERROR_ACCESS_DENIED {
                LiveProbeOutcome::AccessDenied
            } else {
                LiveProbeOutcome::Unavailable
            };
        };

        // SAFETY: `handle.0` is a live `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` handle
        // verified non-null above and kept open by `OwnedHandle` across this call.
        let same_or_lower_privilege =
            unsafe { crate::cua::uipi::is_handle_same_or_lower_privilege(handle.0) };

        LiveProbeOutcome::Alive(LiveProcessProbe {
            image_path,
            same_or_lower_privilege,
            start_time_us,
        })
    }
}

#[cfg(test)]
#[path = "windows_identity_tests.rs"]
mod tests;
