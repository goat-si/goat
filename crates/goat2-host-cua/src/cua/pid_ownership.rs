//! Strictly public Darwin `libproc` process ownership and ancestry verification (`PidOwnership`).
//!
//! Uses only public `<libproc.h>` APIs (`proc_pidinfo(PROC_PIDTBSDINFO)` and `proc_pidpath`) on
//! macOS, decoupled behind [ProcessInspector] so pure ownership, PID-reuse, UID, cycle, and
//! bundle-family tests run deterministically on every platform.

use std::collections::HashSet;

/// Captured process identity from public `libproc` (`PROC_PIDTBSDINFO` + `proc_pidpath`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PidIdentity {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub ruid: u32,
    pub pgid: u32,
    /// Process start timestamp in microseconds (used solely for same-PID reuse verification).
    pub start_time_us: u64,
    pub executable_path: Option<String>,
}

/// Classification of a target PID relative to a set of host/owner root PIDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PidOwnershipKind {
    SelfOrDescendant,
    SameBundleFamily,
    Foreign,
    Exited,
    PidReused,
    UntrustedUid,
}

impl PidOwnershipKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SelfOrDescendant => "self_or_descendant",
            Self::SameBundleFamily => "same_bundle_family",
            Self::Foreign => "foreign",
            Self::Exited => "exited",
            Self::PidReused => "pid_reused",
            Self::UntrustedUid => "untrusted_uid",
        }
    }
}

/// Result of classifying a target process's ownership.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PidOwnershipResult {
    pub kind: PidOwnershipKind,
    pub matched_ancestor_pid: Option<u32>,
    pub identity: Option<PidIdentity>,
}

/// Injectable process inspector for deterministic unit testing and live OS queries.
pub trait ProcessInspector: Send + Sync {
    fn inspect(&self, pid: u32) -> Option<PidIdentity>;
    fn current_euid(&self) -> u32;
}

/// Maximum parent-chain depth walked during ancestry classification.
pub const MAX_ANCESTOR_DEPTH: usize = 32;

/// Extracts the enclosing `.app` bundle root path (normalized lowercase) from an executable path.
pub fn enclosing_app_bundle_path(executable_path: Option<&str>) -> Option<String> {
    let raw = executable_path?.trim();
    if !raw.starts_with('/') {
        return None;
    }
    let parts: Vec<&str> = raw.split('/').filter(|s| !s.is_empty()).collect();
    for (idx, seg) in parts.iter().enumerate() {
        if seg.to_ascii_lowercase().ends_with(".app") {
            let prefix = parts[..=idx].join("/");
            return Some(format!("/{}", prefix.to_ascii_lowercase()));
        }
    }
    None
}

/// Verifies whether `expected.pid` still refers to the same process instance captured earlier.
pub fn verify_pid_not_reused(
    expected: &PidIdentity,
    inspector: &dyn ProcessInspector,
) -> PidOwnershipKind {
    let Some(current) = inspector.inspect(expected.pid) else {
        return PidOwnershipKind::Exited;
    };
    if current.start_time_us == expected.start_time_us
        && current.uid == expected.uid
        && current.ruid == expected.ruid
    {
        PidOwnershipKind::SelfOrDescendant
    } else {
        PidOwnershipKind::PidReused
    }
}

/// Classifies `target_pid` against `owner_pids`, UID, optional expected start time, and optional
/// reference executable path (for `.app` bundle family matching).
///
/// Safety invariants:
/// - Never treats PID `<= 1` (`launchd`/kernel) as an owned ancestor.
/// - Verifies both `uid` and `ruid` match `expected_uid`.
/// - Re-reads each child after reading its parent to fence PID reuse / reparenting races.
/// - Stops cleanly on `pid <= 1`, cycle, `MAX_ANCESTOR_DEPTH`, or exited process (`None`).
pub fn classify_pid_ownership(
    target_pid: u32,
    owner_pids: &HashSet<u32>,
    expected_start_time_us: Option<u64>,
    reference_executable_path: Option<&str>,
    inspector: &dyn ProcessInspector,
) -> PidOwnershipResult {
    if target_pid <= 1 {
        return PidOwnershipResult {
            kind: PidOwnershipKind::Exited,
            matched_ancestor_pid: None,
            identity: None,
        };
    }
    let expected_uid = inspector.current_euid();
    let Some(initial) = inspector.inspect(target_pid) else {
        return PidOwnershipResult {
            kind: PidOwnershipKind::Exited,
            matched_ancestor_pid: None,
            identity: None,
        };
    };
    if let Some(expected_start) = expected_start_time_us
        && initial.start_time_us != expected_start
    {
        return PidOwnershipResult {
            kind: PidOwnershipKind::PidReused,
            matched_ancestor_pid: None,
            identity: Some(initial),
        };
    }
    if initial.uid != expected_uid || initial.ruid != expected_uid {
        return PidOwnershipResult {
            kind: PidOwnershipKind::UntrustedUid,
            matched_ancestor_pid: None,
            identity: Some(initial),
        };
    }
    if owner_pids.contains(&target_pid) {
        return PidOwnershipResult {
            kind: PidOwnershipKind::SelfOrDescendant,
            matched_ancestor_pid: Some(target_pid),
            identity: Some(initial),
        };
    }

    let mut visited = HashSet::from([target_pid]);
    let mut child = initial.clone();
    let mut current_pid = initial.ppid;
    let mut depth = 0usize;

    while current_pid > 1 && depth < MAX_ANCESTOR_DEPTH {
        if !visited.insert(current_pid) {
            break;
        }
        let Some(parent) = inspector.inspect(current_pid) else {
            break;
        };
        // Fence PID reuse / reparenting race: re-read child and confirm start_time_us & ppid match.
        let Some(rechecked) = inspector.inspect(child.pid) else {
            return PidOwnershipResult {
                kind: PidOwnershipKind::PidReused,
                matched_ancestor_pid: None,
                identity: Some(initial),
            };
        };
        if rechecked.start_time_us != child.start_time_us || rechecked.ppid != current_pid {
            return PidOwnershipResult {
                kind: PidOwnershipKind::PidReused,
                matched_ancestor_pid: None,
                identity: Some(initial),
            };
        }
        if parent.uid != expected_uid || parent.ruid != expected_uid {
            break;
        }
        // Fence static-PPID reuse (e.g., Windows `InheritedFromUniqueProcessId`): a true parent
        // started no later than its child.
        if parent.start_time_us > child.start_time_us {
            break;
        }
        if owner_pids.contains(&current_pid) {
            return PidOwnershipResult {
                kind: PidOwnershipKind::SelfOrDescendant,
                matched_ancestor_pid: Some(current_pid),
                identity: Some(initial),
            };
        }
        child = parent;
        current_pid = child.ppid;
        depth += 1;
    }

    if let (Some(ref_bundle), Some(target_bundle)) = (
        enclosing_app_bundle_path(reference_executable_path),
        enclosing_app_bundle_path(initial.executable_path.as_deref()),
    ) && ref_bundle == target_bundle
    {
        return PidOwnershipResult {
            kind: PidOwnershipKind::SameBundleFamily,
            matched_ancestor_pid: None,
            identity: Some(initial),
        };
    }

    PidOwnershipResult {
        kind: PidOwnershipKind::Foreign,
        matched_ancestor_pid: None,
        identity: Some(initial),
    }
}

/// Live OS inspector: public Darwin `libproc` on macOS, conservative fallback elsewhere.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemProcessInspector;

#[cfg(target_os = "macos")]
impl ProcessInspector for SystemProcessInspector {
    fn inspect(&self, pid: u32) -> Option<PidIdentity> {
        if pid <= 1 {
            return None;
        }
        let pid_i32 = i32::try_from(pid).ok()?;
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let expected = i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
        // SAFETY: public Darwin libproc API (`<libproc.h>`); buffer size matches `proc_bsdinfo`.
        let read = unsafe {
            libc::proc_pidinfo(
                pid_i32,
                libc::PROC_PIDTBSDINFO,
                0,
                (&raw mut info).cast::<libc::c_void>(),
                expected,
            )
        };
        if read != expected {
            return None;
        }
        let start_time_us = info
            .pbi_start_tvsec
            .wrapping_mul(1_000_000)
            .wrapping_add(info.pbi_start_tvusec);
        let executable_path = macos_pid_path(pid_i32);
        Some(PidIdentity {
            pid,
            ppid: info.pbi_ppid,
            uid: info.pbi_uid,
            ruid: info.pbi_ruid,
            pgid: info.pbi_pgid,
            start_time_us,
            executable_path,
        })
    }

    fn current_euid(&self) -> u32 {
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        unsafe { libc::geteuid() }
    }
}

#[cfg(target_os = "macos")]
fn macos_pid_path(pid: i32) -> Option<String> {
    const BUF_SIZE: usize = 4096; // PROC_PIDPATHINFO_MAXSIZE (4 * MAXPATHLEN)
    let mut buf = vec![0u8; BUF_SIZE];
    // SAFETY: public Darwin libproc API; buffer capacity is passed in `u32`.
    let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), BUF_SIZE as u32) };
    if len <= 0 {
        return None;
    }
    let slice = &buf[..usize::try_from(len).ok()?];
    let raw = std::str::from_utf8(slice).ok()?.trim_end_matches('\0');
    if raw.is_empty() {
        return None;
    }
    Some(
        std::fs::canonicalize(raw)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| raw.to_owned()),
    )
}

#[cfg(windows)]
mod win_inspect {
    use std::collections::HashMap;
    use std::mem::size_of;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    use super::{PidIdentity, ProcessInspector};
    use crate::cua::windows_identity::{LiveProbeOutcome, probe_windows_process};

    struct OwnedSnapshot(HANDLE);
    impl Drop for OwnedSnapshot {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: handle came from CreateToolhelp32Snapshot and is closed once here.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    pub(super) fn snapshot_ppids() -> HashMap<u32, u32> {
        let mut map = HashMap::new();
        // SAFETY: read-only process table snapshot; checked against INVALID_HANDLE_VALUE.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            return map;
        }
        let snap = OwnedSnapshot(raw);
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0);
        // SAFETY: `entry.dwSize` is initialized to `size_of::<PROCESSENTRY32W>()`.
        if unsafe { Process32FirstW(snap.0, &mut entry) } == 0 {
            return map;
        }
        loop {
            map.insert(entry.th32ProcessID, entry.th32ParentProcessID);
            // SAFETY: continues enumerating the valid snapshot handle into `entry`.
            if unsafe { Process32NextW(snap.0, &mut entry) } == 0 {
                break;
            }
        }
        map
    }

    pub(super) fn inspect_with_ppids(pid: u32, ppids: &HashMap<u32, u32>) -> Option<PidIdentity> {
        let LiveProbeOutcome::Alive(info) = probe_windows_process(pid) else {
            return None;
        };
        let uid = u32::from(!info.same_or_lower_privilege);
        Some(PidIdentity {
            pid,
            ppid: ppids.get(&pid).copied().unwrap_or(0),
            uid,
            ruid: uid,
            pgid: 0,
            start_time_us: info.start_time_us,
            executable_path: Some(info.image_path),
        })
    }

    /// Snapshot-backed inspector so a multi-hop ownership check takes at most one Toolhelp32
    /// snapshot.
    pub(super) struct SnapshotInspector {
        ppids: HashMap<u32, u32>,
    }

    impl SnapshotInspector {
        pub(super) fn capture() -> Self {
            Self {
                ppids: snapshot_ppids(),
            }
        }
    }

    impl ProcessInspector for SnapshotInspector {
        fn inspect(&self, pid: u32) -> Option<PidIdentity> {
            inspect_with_ppids(pid, &self.ppids)
        }

        fn current_euid(&self) -> u32 {
            0
        }
    }
}

#[cfg(windows)]
impl ProcessInspector for SystemProcessInspector {
    fn inspect(&self, pid: u32) -> Option<PidIdentity> {
        let crate::cua::windows_identity::LiveProbeOutcome::Alive(info) =
            crate::cua::windows_identity::probe_windows_process(pid)
        else {
            return None;
        };
        let uid = u32::from(!info.same_or_lower_privilege);
        let ppids = win_inspect::snapshot_ppids();
        Some(PidIdentity {
            pid,
            ppid: ppids.get(&pid).copied().unwrap_or(0),
            uid,
            ruid: uid,
            pgid: 0,
            start_time_us: info.start_time_us,
            executable_path: Some(info.image_path),
        })
    }

    fn current_euid(&self) -> u32 {
        0
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
impl ProcessInspector for SystemProcessInspector {
    fn inspect(&self, _pid: u32) -> Option<PidIdentity> {
        None
    }

    fn current_euid(&self) -> u32 {
        0
    }
}

fn windows_basename(path: &str) -> &str {
    let raw = path.rsplit(['\\', '/']).next().unwrap_or(path);
    raw.split(':')
        .next()
        .unwrap_or(raw)
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace())
}

fn is_windows_goat_desktop_basename(basename_lower: &str) -> bool {
    basename_lower == "electron.exe"
        || basename_lower == "goat 2.exe"
        || basename_lower == "goat 2 (dev).exe"
        || basename_lower == "goat 2 (nightly).exe"
        || basename_lower.starts_with("goat2-desktop")
}

/// Windows-specific host-process ownership check (#5974).
///
/// Unlike macOS (where `launch_app` spawns via `launchd`), Windows `cua-driver` spawns launched
/// apps directly (`goat2-host.exe -> cua-driver.exe -> app.exe`), so blindly excluding every
/// descendant of `self_pid` would break `launch_app` + `observe()` on Windows. Instead, a
/// process is host-owned iff it is `self_pid`, `host_pid`, matches `self_exe` or
/// `GOAT_EXCLUDED_EXECUTABLES`, or belongs to this host's verified GOAT/Electron desktop root
/// (main + direct/nested same-executable children with monotonic `parent.start_time_us <=
/// child.start_time_us`).
pub fn is_windows_host_owned_pid_with(
    target_pid: u32,
    self_pid: u32,
    host_pid: Option<u32>,
    self_exe: Option<&str>,
    inspector: &dyn ProcessInspector,
) -> bool {
    use crate::cua::manifest::GOAT_EXCLUDED_EXECUTABLES;
    use crate::cua::windows_identity::normalize_windows_executable_path;

    if target_pid <= 1 {
        return false;
    }
    if target_pid == self_pid || host_pid.is_some_and(|h| h > 1 && target_pid == h) {
        return true;
    }
    let Some(target) = inspector.inspect(target_pid) else {
        return false;
    };
    let target_exe = target
        .executable_path
        .as_deref()
        .and_then(normalize_windows_executable_path);
    if let Some(ref exe) = target_exe {
        let base = windows_basename(exe);
        if GOAT_EXCLUDED_EXECUTABLES.contains(&base) {
            return true;
        }
        if self_exe
            .and_then(normalize_windows_executable_path)
            .as_deref()
            == Some(exe.as_str())
        {
            return true;
        }
    }

    let expected_uid = inspector.current_euid();
    if target.uid != expected_uid || target.ruid != expected_uid {
        return false;
    }

    // Collect verified GOAT desktop roots (direct Electron/GOAT parent of self_pid and/or
    // GOAT2_COMPUTER_USE_HOST_PID).
    let mut roots: Vec<(u32, String)> = Vec::new();
    if let Some(self_ident) = inspector.inspect(self_pid)
        && self_ident.ppid > 1
        && let Some(parent) = inspector.inspect(self_ident.ppid)
        && parent.uid == expected_uid
        && parent.ruid == expected_uid
        && parent.start_time_us <= self_ident.start_time_us
        && let Some(parent_exe) = parent
            .executable_path
            .as_deref()
            .and_then(normalize_windows_executable_path)
        && is_windows_goat_desktop_basename(windows_basename(&parent_exe))
    {
        roots.push((parent.pid, parent_exe));
    }
    if let Some(h) = host_pid.filter(|&h| h > 1)
        && let Some(host_ident) = inspector.inspect(h)
        && host_ident.uid == expected_uid
        && host_ident.ruid == expected_uid
        && let Some(host_exe) = host_ident
            .executable_path
            .as_deref()
            .and_then(normalize_windows_executable_path)
        && is_windows_goat_desktop_basename(windows_basename(&host_exe))
        && !roots.iter().any(|(pid, _)| *pid == h)
    {
        roots.push((h, host_exe));
    }

    if roots.iter().any(|(rpid, _)| *rpid == target_pid) {
        return true;
    }
    let Some(ref target_exe) = target_exe else {
        return false;
    };
    let matching_roots: HashSet<u32> = roots
        .iter()
        .filter(|(_, rexe)| rexe == target_exe)
        .map(|(rpid, _)| *rpid)
        .collect();
    if matching_roots.is_empty() {
        return false;
    }

    let mut visited = HashSet::from([target_pid]);
    let mut child = target;
    let mut current_pid = child.ppid;
    let mut depth = 0usize;
    while current_pid > 1 && depth < MAX_ANCESTOR_DEPTH {
        if !visited.insert(current_pid) {
            break;
        }
        let Some(parent) = inspector.inspect(current_pid) else {
            break;
        };
        let Some(rechecked) = inspector.inspect(child.pid) else {
            return false;
        };
        if rechecked.start_time_us != child.start_time_us || rechecked.ppid != current_pid {
            return false;
        }
        if parent.uid != expected_uid
            || parent.ruid != expected_uid
            || parent.start_time_us > child.start_time_us
        {
            break;
        }
        let parent_exe = parent
            .executable_path
            .as_deref()
            .and_then(normalize_windows_executable_path);
        if parent_exe.as_deref() != Some(target_exe.as_str()) {
            break;
        }
        if matching_roots.contains(&current_pid) {
            return true;
        }
        child = parent;
        current_pid = child.ppid;
        depth += 1;
    }
    false
}

/// Convenience helper returning true when `target_pid` is owned by this host process tree
/// (directly, as a verified descendant on macOS, inside the same enclosing `.app` bundle family,
/// or on Windows as this host / its verified GOAT/Electron desktop tree).
pub fn is_host_owned_pid(target_pid: u32) -> bool {
    let self_pid = std::process::id();
    let host_pid = std::env::var("GOAT2_COMPUTER_USE_HOST_PID")
        .ok()
        .and_then(|raw| raw.trim().parse::<u32>().ok())
        .filter(|&pid| pid > 1);
    #[cfg(windows)]
    {
        if target_pid <= 4 {
            return false;
        }
        if target_pid == self_pid || host_pid == Some(target_pid) {
            return true;
        }
        let ref_exe = std::env::current_exe()
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
        let inspector = win_inspect::SnapshotInspector::capture();
        is_windows_host_owned_pid_with(
            target_pid,
            self_pid,
            host_pid,
            ref_exe.as_deref(),
            &inspector,
        )
    }
    #[cfg(not(windows))]
    {
        let mut owners = HashSet::from([self_pid]);
        if let Some(pid) = host_pid {
            owners.insert(pid);
        }
        let ref_exe = std::env::current_exe()
            .ok()
            .and_then(|p| std::fs::canonicalize(&p).ok().or(Some(p)))
            .map(|p| p.to_string_lossy().into_owned());
        let res = classify_pid_ownership(
            target_pid,
            &owners,
            None,
            ref_exe.as_deref(),
            &SystemProcessInspector,
        );
        matches!(
            res.kind,
            PidOwnershipKind::SelfOrDescendant | PidOwnershipKind::SameBundleFamily
        )
    }
}

/// Inspects a live process identity via the platform inspector (public `libproc` on macOS).
pub fn inspect_live_pid(target_pid: u32) -> Option<PidIdentity> {
    SystemProcessInspector.inspect(target_pid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    struct FakeInspector {
        euid: u32,
        entries: Mutex<HashMap<u32, PidIdentity>>,
        mutate_on_second_read: Option<(u32, PidIdentity)>,
        reads: Mutex<HashMap<u32, usize>>,
    }

    impl FakeInspector {
        fn new(euid: u32, list: Vec<PidIdentity>) -> Self {
            Self {
                euid,
                entries: Mutex::new(list.into_iter().map(|i| (i.pid, i)).collect()),
                mutate_on_second_read: None,
                reads: Mutex::new(HashMap::new()),
            }
        }
    }

    impl ProcessInspector for FakeInspector {
        fn inspect(&self, pid: u32) -> Option<PidIdentity> {
            let count = {
                let mut r = self.reads.lock().unwrap();
                let c = r.entry(pid).or_insert(0);
                *c += 1;
                *c
            };
            if let Some((target, replacement)) = &self.mutate_on_second_read
                && *target == pid
                && count >= 2
            {
                return Some(replacement.clone());
            }
            self.entries.lock().unwrap().get(&pid).cloned()
        }

        fn current_euid(&self) -> u32 {
            self.euid
        }
    }

    fn id(pid: u32, ppid: u32, uid: u32, start: u64, path: Option<&str>) -> PidIdentity {
        PidIdentity {
            pid,
            ppid,
            uid,
            ruid: uid,
            pgid: pid,
            start_time_us: start,
            executable_path: path.map(str::to_owned),
        }
    }

    #[test]
    fn classifies_descendant_foreign_uid_and_bundle_family() {
        let fake = FakeInspector::new(
            501,
            vec![
                id(
                    100,
                    1,
                    501,
                    10,
                    Some("/Applications/GOAT 2.app/Contents/MacOS/GOAT 2"),
                ),
                id(200, 100, 501, 20, Some("/usr/local/bin/helper")),
                id(300, 200, 501, 30, Some("/usr/local/bin/node")),
                id(
                    400,
                    1,
                    501,
                    40,
                    Some("/Applications/Notes.app/Contents/MacOS/Notes"),
                ),
                id(
                    401,
                    1,
                    501,
                    41,
                    Some("/Applications/Notes.app/Contents/XPCServices/Sub.xpc/Sub"),
                ),
                id(500, 100, 0, 50, Some("/usr/sbin/rootd")),
            ],
        );
        let owners = HashSet::from([1, 100]); // PID 1 must be ignored

        let grand = classify_pid_ownership(300, &owners, None, None, &fake);
        assert_eq!(grand.kind, PidOwnershipKind::SelfOrDescendant);
        assert_eq!(grand.matched_ancestor_pid, Some(100));

        let foreign = classify_pid_ownership(400, &owners, None, None, &fake);
        assert_eq!(foreign.kind, PidOwnershipKind::Foreign);

        let family = classify_pid_ownership(
            401,
            &owners,
            None,
            Some("/Applications/Notes.app/Contents/MacOS/Notes"),
            &fake,
        );
        assert_eq!(family.kind, PidOwnershipKind::SameBundleFamily);

        let bad_uid = classify_pid_ownership(500, &owners, None, None, &fake);
        assert_eq!(bad_uid.kind, PidOwnershipKind::UntrustedUid);

        let reused = classify_pid_ownership(300, &owners, Some(999), None, &fake);
        assert_eq!(reused.kind, PidOwnershipKind::PidReused);
    }

    #[test]
    fn detects_mid_walk_reparenting_and_cycles() {
        let mut racy = FakeInspector::new(
            501,
            vec![
                id(100, 1, 501, 10, None),
                id(200, 100, 501, 20, None),
                id(300, 200, 501, 30, None),
            ],
        );
        racy.mutate_on_second_read = Some((300, id(300, 1, 501, 30, None)));
        let owners = HashSet::from([100]);
        assert_eq!(
            classify_pid_ownership(300, &owners, None, None, &racy).kind,
            PidOwnershipKind::PidReused
        );

        let cyclic = FakeInspector::new(
            501,
            vec![id(600, 601, 501, 1, None), id(601, 600, 501, 2, None)],
        );
        assert_eq!(
            classify_pid_ownership(600, &owners, None, None, &cyclic).kind,
            PidOwnershipKind::Foreign
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn live_macos_libproc_inspects_current_process() {
        let self_pid = std::process::id();
        let inspector = SystemProcessInspector;
        let ident = inspector
            .inspect(self_pid)
            .expect("public libproc inspects current pid");
        assert_eq!(ident.pid, self_pid);
        assert_eq!(ident.uid, inspector.current_euid());
        assert!(ident.start_time_us > 0);
        assert!(is_host_owned_pid(self_pid));
    }
}
