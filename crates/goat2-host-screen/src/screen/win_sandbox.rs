//! Phase 1.5 Windows zero-UAC AppContainer-0 sandbox for `goat2-screen-cell` (`D-2026-12-01-R` §9.4)
//! plus cross-platform policy, environment, mitigation-flag, and first-run probe helpers.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

/// Gate reason while the first-run probe for this host start is still running.
pub const PROBE_PENDING_REASON: &str = "windows_sandbox_probe_pending";
/// Gate reason when the first-run probe did not finish within its deadline.
pub const PROBE_TIMED_OUT_REASON: &str = "windows_sandbox_probe_timed_out";
/// Deadline for the whole first-run probe (hash, ACE, sandboxed spawn, handshake, one cell).
/// The helper's own startup timeout is 30 s and the probe cell's wall limit 5 s.
pub const FIRST_RUN_PROBE_DEADLINE: Duration = Duration::from_secs(60);
/// File an earlier build wrote in the host data dir to remember a passing probe. It is never
/// read: Host::start deletes a leftover copy.
pub const LEGACY_PROBE_CACHE_FILE: &str = "sandbox_probe.json";

/// Telemetry / diagnostic tag identifying the active OS sandbox mechanism for `goat2-screen-cell`.
pub fn sandbox_tag() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "win-appcontainer-v1"
    }
    #[cfg(target_os = "macos")]
    {
        "macos-seatbelt-v1"
    }
    #[cfg(target_os = "linux")]
    {
        "linux-seccomp-v1"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        "unsupported"
    }
}

/// Prefix of every AppContainer profile GOAT registers for a cell. A sweep only ever deletes
/// profiles with this prefix and a well-formed owner.
pub const PROFILE_PREFIX: &str = "Goat2.Cell.";

/// The host process that registered a cell profile: its pid and its creation time (a Windows
/// FILETIME; 0 on other platforms). The creation time tells a live owner from a later, unrelated
/// process that reused the pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProfileOwner {
    pub pid: u32,
    pub started: u64,
}

impl ProfileOwner {
    /// This process.
    pub fn current() -> Self {
        static CURRENT: std::sync::OnceLock<ProfileOwner> = std::sync::OnceLock::new();
        *CURRENT.get_or_init(|| ProfileOwner {
            pid: std::process::id(),
            started: current_process_started(),
        })
    }
}

#[cfg(windows)]
fn current_process_started() -> u64 {
    platform::process_started(std::process::id()).unwrap_or(0)
}

#[cfg(not(windows))]
fn current_process_started() -> u64 {
    0
}

/// Generate a fresh per-spawn random AppContainer name owned by this process
/// (Goat2.Cell.<pid>.<16-hex start time>.<16-hex random>, 55 characters at most; the limit
/// is 64). Fixed AppContainer profile names are forbidden (W1): they would keep one writable
/// package folder and one AppContainerNamedObjects\<SID> directory shared by every cell. Each
/// spawn therefore registers its own random profile and deletes it when the child's Job Object
/// is dropped; the owner in the name lets a later host start delete the profiles of a host that
/// crashed before its guards ran ([platform::sweep_stale_profiles]).
pub fn random_appcontainer_name() -> String {
    appcontainer_name_for(ProfileOwner::current())
}

/// A per-spawn profile name for this owner.
pub fn appcontainer_name_for(owner: ProfileOwner) -> String {
    use rand::RngCore;
    format!(
        "{PROFILE_PREFIX}{}.{:016x}.{:016x}",
        owner.pid,
        owner.started,
        rand::rng().next_u64()
    )
}

/// The owner of a GOAT cell profile name, or None for any other name (including names without
/// an owner). Profile names are case-insensitive; the package folder holds the name in lower case.
pub fn profile_owner(name: &str) -> Option<ProfileOwner> {
    let head = name.get(..PROFILE_PREFIX.len())?;
    if !head.eq_ignore_ascii_case(PROFILE_PREFIX) {
        return None;
    }
    let mut parts = name[PROFILE_PREFIX.len()..].split('.');
    let (pid, started, random) = (parts.next()?, parts.next()?, parts.next()?);
    let hex16 = |p: &str| p.len() == 16 && p.bytes().all(|b| b.is_ascii_hexdigit());
    if parts.next().is_some() || !hex16(started) || !hex16(random) {
        return None;
    }
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(ProfileOwner {
        pid: pid.parse().ok()?,
        started: u64::from_str_radix(started, 16).ok()?,
    })
}

/// The GOAT cell profiles a sweep deletes: those whose owning host process is gone (no process
/// with that pid and start time), and this process's own profiles that no live cell holds. A
/// profile owned by another live host process is never touched, nor is any name without the
/// GOAT prefix and owner.
pub fn stale_profiles<'a>(
    names: impl IntoIterator<Item = &'a str>,
    me: ProfileOwner,
    live: &std::collections::HashSet<String>,
    owner_alive: impl Fn(ProfileOwner) -> bool,
) -> Vec<String> {
    let mut stale: Vec<String> = Vec::new();
    for name in names {
        let take = match profile_owner(name) {
            Some(owner) if owner == me => !live.iter().any(|l| l.eq_ignore_ascii_case(name)),
            Some(owner) => !owner_alive(owner),
            None => false,
        };
        if take && !stale.iter().any(|s| s.eq_ignore_ascii_case(name)) {
            stale.push(name.to_owned());
        }
    }
    stale
}

/// One sweep: what was deleted and what failed (left registered, so the next sweep retries it).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SweepReport {
    pub deleted: Vec<String>,
    pub failed: Vec<(String, String)>,
}

/// Delete each stale profile with the given delete step; a failure is reported and the profile
/// stays registered for the next sweep.
pub fn sweep_profiles<'a>(
    names: impl IntoIterator<Item = &'a str>,
    me: ProfileOwner,
    live: &std::collections::HashSet<String>,
    owner_alive: impl Fn(ProfileOwner) -> bool,
    mut delete: impl FnMut(&str) -> Result<(), String>,
) -> SweepReport {
    let mut report = SweepReport::default();
    for name in stale_profiles(names, me, live, owner_alive) {
        match delete(&name) {
            Ok(()) => report.deleted.push(name),
            Err(err) => report.failed.push((name, err)),
        }
    }
    report
}

/// Build the cell's Windows `CREATE_UNICODE_ENVIRONMENT` block: `SystemRoot` plus
/// `LOCALAPPDATA`, `TEMP` and `TMP` pointing into the cell's own per-spawn AppContainer folder
/// (`container_folder`, from `GetAppContainerFolderPath`). `CreateProcessW` refuses an
/// AppContainer launch whose block lacks `LOCALAPPDATA` with `ERROR_ENVVAR_NOT_FOUND` (203);
/// no host path or other host variable is passed. Entries are sorted case-insensitively as
/// Windows requires, and the block ends with a double NUL. Embedded NULs or newlines are stripped.
pub fn build_cell_env_block(system_root: &str, container_folder: &str) -> Vec<u16> {
    let clean = |value: &str| -> String {
        value
            .chars()
            .filter(|&c| c != '\0' && c != '\r' && c != '\n')
            .collect()
    };
    let folder = clean(container_folder);
    let temp = format!(r"{}\Temp", folder.trim_end_matches('\\'));
    let entries = [
        ("LOCALAPPDATA", folder.clone()),
        ("SystemRoot", clean(system_root)),
        ("TEMP", temp.clone()),
        ("TMP", temp),
    ];
    let mut block: Vec<u16> = Vec::new();
    for (name, value) in entries {
        block.extend(format!("{name}={value}").encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

// Windows `PROCESS_CREATION_MITIGATION_POLICY_*` bit masks (WinBase.h).
pub const MITIGATION_HEAP_TERMINATE_ALWAYS_ON: u64 = 0x1u64 << 12;
pub const MITIGATION_BOTTOM_UP_ASLR_ALWAYS_ON: u64 = 0x1u64 << 16;
pub const MITIGATION_HIGH_ENTROPY_ASLR_ALWAYS_ON: u64 = 0x1u64 << 20;
pub const MITIGATION_STRICT_HANDLE_CHECKS_ALWAYS_ON: u64 = 0x1u64 << 24;
pub const MITIGATION_WIN32K_SYSTEM_CALL_DISABLE_ALWAYS_ON: u64 = 0x1u64 << 28;
pub const MITIGATION_EXTENSION_POINT_DISABLE_ALWAYS_ON: u64 = 0x1u64 << 32;
pub const MITIGATION_PROHIBIT_DYNAMIC_CODE_ALWAYS_ON: u64 = 0x1u64 << 36;
pub const MITIGATION_FONT_DISABLE_NONSYSTEM_FONTS: u64 = 0x1u64 << 48;
pub const MITIGATION_IMAGE_LOAD_NO_REMOTE_ALWAYS_ON: u64 = 0x1u64 << 52;
pub const MITIGATION_IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON: u64 = 0x1u64 << 56;
pub const MITIGATION_IMAGE_LOAD_PREFER_SYSTEM32_ALWAYS_ON: u64 = 0x1u64 << 60;

/// Builder for the Windows `PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY` `DWORD64[2]` payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinMitigationFlags {
    pub prohibit_dynamic_code: bool,
    /// Toggleable for EDR environments that inject win32k-calling DLLs (W5 fallback flag).
    pub win32k_system_call_disable: bool,
    pub font_disable_nonsystem: bool,
    pub extension_point_disable: bool,
    pub image_load_no_remote: bool,
    pub image_load_no_low_label: bool,
    pub strict_handle_checks: bool,
    pub heap_terminate: bool,
    pub bottom_up_aslr: bool,
    pub high_entropy_aslr: bool,
    pub prefer_system32: bool,
}

impl Default for WinMitigationFlags {
    fn default() -> Self {
        Self::strict()
    }
}

impl WinMitigationFlags {
    /// Default hardened mitigation set for `goat2-screen-cell` (JIT-free QuickJS).
    pub const fn strict() -> Self {
        Self {
            prohibit_dynamic_code: true,
            win32k_system_call_disable: true,
            font_disable_nonsystem: true,
            extension_point_disable: true,
            image_load_no_remote: true,
            image_load_no_low_label: true,
            strict_handle_checks: true,
            heap_terminate: true,
            bottom_up_aslr: true,
            high_entropy_aslr: true,
            prefer_system32: true,
        }
    }

    /// Toggle `WIN32K_SYSTEM_CALL_DISABLE_ALWAYS_ON` (for EDR compatibility fallback).
    pub const fn with_win32k_disable(mut self, enabled: bool) -> Self {
        self.win32k_system_call_disable = enabled;
        self
    }

    /// Encode into the two-word `DWORD64[2]` array expected by
    /// `UpdateProcThreadAttribute(PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY)`.
    pub const fn to_dword64_pair(self) -> [u64; 2] {
        let mut word0 = 0u64;
        if self.heap_terminate {
            word0 |= MITIGATION_HEAP_TERMINATE_ALWAYS_ON;
        }
        if self.bottom_up_aslr {
            word0 |= MITIGATION_BOTTOM_UP_ASLR_ALWAYS_ON;
        }
        if self.high_entropy_aslr {
            word0 |= MITIGATION_HIGH_ENTROPY_ASLR_ALWAYS_ON;
        }
        if self.strict_handle_checks {
            word0 |= MITIGATION_STRICT_HANDLE_CHECKS_ALWAYS_ON;
        }
        if self.win32k_system_call_disable {
            word0 |= MITIGATION_WIN32K_SYSTEM_CALL_DISABLE_ALWAYS_ON;
        }
        if self.extension_point_disable {
            word0 |= MITIGATION_EXTENSION_POINT_DISABLE_ALWAYS_ON;
        }
        if self.prohibit_dynamic_code {
            word0 |= MITIGATION_PROHIBIT_DYNAMIC_CODE_ALWAYS_ON;
        }
        if self.font_disable_nonsystem {
            word0 |= MITIGATION_FONT_DISABLE_NONSYSTEM_FONTS;
        }
        if self.image_load_no_remote {
            word0 |= MITIGATION_IMAGE_LOAD_NO_REMOTE_ALWAYS_ON;
        }
        if self.image_load_no_low_label {
            word0 |= MITIGATION_IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON;
        }
        if self.prefer_system32 {
            word0 |= MITIGATION_IMAGE_LOAD_PREFER_SYSTEM32_ALWAYS_ON;
        }
        // Word 1 holds extended mitigation policy 2 bits (reserved 0 for maximum Win10/11 compat).
        [word0, 0]
    }
}

/// Result of a first-run sandbox probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxProbeOutcome {
    Ok,
    Failed(String),
}

impl SandboxProbeOutcome {
    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Ok)
    }
}

/// Fail-closed record of this host's sandbox probe outcome, kept in memory only.
///
/// The first-run probe runs once per host process start; nothing about it is written to disk, so
/// no file in the data dir can claim a passing probe (a leftover sandbox_probe.json from an
/// earlier build is deleted at host start and never read).
pub struct SandboxProbeState {
    inner: Mutex<ProbeCacheInner>,
    settled: tokio::sync::watch::Sender<u64>,
}

impl Default for SandboxProbeState {
    fn default() -> Self {
        Self {
            inner: Mutex::default(),
            settled: tokio::sync::watch::channel(0).0,
        }
    }
}

#[derive(Default)]
struct ProbeCacheInner {
    active_key: Option<(String, String)>,
    cache: HashMap<(String, String), SandboxProbeOutcome>,
    /// A probe is running (or about to: set before it is polled).
    pending: bool,
}

/// Key under which [SandboxProbeState::probe_once] records this host start's probe.
const START_PROBE_KEY: (&str, &str) = ("first_run_probe", "this_host_start");

/// What [SandboxProbeState::probe_once] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeRun {
    pub outcome: SandboxProbeOutcome,
    /// False when this host start already had an outcome and no probe ran.
    pub ran: bool,
}

/// Clears pending and aborts the spawned probe task when a probe future is dropped before it
/// recorded an outcome.
struct PendingGuard<'a> {
    state: &'a SandboxProbeState,
    abort: Option<tokio::task::AbortHandle>,
    armed: bool,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            if let Some(abort) = self.abort.take() {
                abort.abort();
            }
            self.state.inner.lock().unwrap().pending = false;
            self.state.bump();
        }
    }
}

impl SandboxProbeState {
    pub fn new() -> Self {
        Self::default()
    }

    fn bump(&self) {
        self.settled.send_modify(|n| *n = n.wrapping_add(1));
    }

    pub fn set_active_key(&self, binary_sha256: String, os_build: String) {
        self.inner.lock().unwrap().active_key = Some((binary_sha256, os_build));
    }

    pub fn get(&self, binary_sha256: &str, os_build: &str) -> Option<SandboxProbeOutcome> {
        self.inner
            .lock()
            .unwrap()
            .cache
            .get(&(binary_sha256.to_owned(), os_build.to_owned()))
            .cloned()
    }

    pub fn record(&self, binary_sha256: &str, os_build: &str, outcome: SandboxProbeOutcome) {
        {
            let mut guard = self.inner.lock().unwrap();
            let key = (binary_sha256.to_owned(), os_build.to_owned());
            guard.cache.insert(key.clone(), outcome);
            guard.active_key = Some(key);
            guard.pending = false;
        }
        self.bump();
    }

    /// Mark a probe as started, so gate_reason says it is pending.
    pub fn mark_pending(&self) {
        self.inner.lock().unwrap().pending = true;
        self.bump();
    }

    pub fn is_pending(&self) -> bool {
        self.inner.lock().unwrap().pending
    }

    /// Resolves once no probe is pending (immediately when none is).
    pub async fn wait_settled(&self) {
        let mut rx = self.settled.subscribe();
        loop {
            if !self.is_pending() {
                return;
            }
            if rx.changed().await.is_err() {
                return;
            }
        }
    }

    /// Run this host start's probe unless it already has an outcome (memory only). The probe
    /// runs as its own task and the whole of it is bounded by the deadline, measured from the
    /// call: a probe still running then (a step blocked in the file system or the registry
    /// included, as long as the runtime has another worker) is recorded as
    /// [PROBE_TIMED_OUT_REASON] and aborted. While it runs, gate_reason returns
    /// [PROBE_PENDING_REASON].
    pub async fn probe_once<F, Fut>(&self, deadline: Duration, probe: F) -> ProbeRun
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        let (k0, k1) = START_PROBE_KEY;
        let key = (k0.to_owned(), k1.to_owned());
        let cached = {
            let mut guard = self.inner.lock().unwrap();
            guard.active_key = Some(key.clone());
            let cached = guard.cache.get(&key).cloned();
            guard.pending = cached.is_none();
            cached
        };
        self.bump();
        if let Some(outcome) = cached {
            return ProbeRun {
                outcome,
                ran: false,
            };
        }
        let task = tokio::spawn(probe());
        let abort = task.abort_handle();
        let mut pending = PendingGuard {
            state: self,
            abort: Some(abort.clone()),
            armed: true,
        };
        let outcome = match tokio::time::timeout(deadline, task).await {
            Ok(Ok(Ok(()))) => SandboxProbeOutcome::Ok,
            Ok(Ok(Err(reason))) => SandboxProbeOutcome::Failed(reason),
            Ok(Err(join)) => {
                SandboxProbeOutcome::Failed(format!("sandbox_probe_task_failed: {join}"))
            }
            Err(_) => {
                abort.abort();
                SandboxProbeOutcome::Failed(PROBE_TIMED_OUT_REASON.to_owned())
            }
        };
        self.record(k0, k1, outcome.clone());
        pending.armed = false;
        ProbeRun { outcome, ran: true }
    }

    /// Record a probe failure (for tests or runtime startup failures) so `gate_reason()` fails
    /// closed immediately.
    pub fn record_failure(&self, reason: impl Into<String>) {
        self.record(
            "active",
            "current",
            SandboxProbeOutcome::Failed(reason.into()),
        );
    }

    /// Returns `None` when `goat_run` is allowed to run under this host's sandbox probe state, or
    /// `Some(reason)` when Code Mode must be gated off (fail-closed).
    ///
    /// - On non-Windows (Linux/macOS): returns `None` unless a probe failure was recorded.
    /// - On Windows: returns `None` ONLY when a verified `Ok` probe entry exists for the active
    ///   helper binary; returns `Some("windows_sandbox_probe_unverified")` while unverified or
    ///   `Some(reason)` on failure.
    /// - On every platform: [PROBE_PENDING_REASON] while a probe runs and the active key has no
    ///   outcome yet (production starts probes on Windows only).
    pub fn gate_reason(&self) -> Option<String> {
        let guard = self.inner.lock().unwrap();
        let cached_active = guard
            .active_key
            .as_ref()
            .and_then(|key| guard.cache.get(key));
        if guard.pending && cached_active.is_none() {
            return Some(PROBE_PENDING_REASON.to_owned());
        }
        if let Some(ref key) = guard.active_key {
            return match guard.cache.get(key) {
                Some(SandboxProbeOutcome::Ok) => None,
                Some(SandboxProbeOutcome::Failed(reason)) => Some(reason.clone()),
                None => {
                    #[cfg(windows)]
                    {
                        Some("windows_sandbox_probe_unverified".to_owned())
                    }
                    #[cfg(not(windows))]
                    {
                        None
                    }
                }
            };
        }
        if let Some(reason) = guard.cache.values().find_map(|o| match o {
            SandboxProbeOutcome::Failed(r) => Some(r.clone()),
            SandboxProbeOutcome::Ok => None,
        }) {
            return Some(reason);
        }
        #[cfg(windows)]
        {
            if guard.cache.values().any(|o| o.is_ok()) {
                None
            } else {
                Some("windows_sandbox_probe_unverified".to_owned())
            }
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    /// Run `probe` once per `(binary_sha256, os_build)` and cache its outcome.
    /// Any error or failed check is cached as `Failed(reason)` (fail-closed, never bypassed).
    pub fn get_or_probe(
        &self,
        binary_sha256: &str,
        os_build: &str,
        probe: impl FnOnce() -> Result<(), String>,
    ) -> SandboxProbeOutcome {
        if let Some(existing) = self.get(binary_sha256, os_build) {
            return existing;
        }
        let outcome = match probe() {
            Ok(()) => SandboxProbeOutcome::Ok,
            Err(reason) => SandboxProbeOutcome::Failed(reason),
        };
        self.record(binary_sha256, os_build, outcome.clone());
        outcome
    }

    pub fn clear(&self) {
        let mut guard = self.inner.lock().unwrap();
        guard.cache.clear();
        guard.active_key = None;
        guard.pending = false;
    }
}

#[cfg(windows)]
pub mod platform {
    use super::*;
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use std::path::Path;
    use std::ptr;
    use std::sync::Mutex;

    use windows_sys::Win32::Foundation::{
        CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, FALSE, HANDLE, HANDLE_FLAG_INHERIT,
        INVALID_HANDLE_VALUE, SetHandleInformation, TRUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::{
        FreeSid, GetTokenInformation, PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES,
        TOKEN_GROUPS, TOKEN_QUERY, TokenCapabilities, TokenIsAppContainer,
    };
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOB_OBJECT_LIMIT_PROCESS_TIME, JOB_OBJECT_UILIMIT,
        JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS,
        JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES,
        JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
        JOB_OBJECT_UILIMIT_WRITECLIPBOARD, JOBOBJECT_BASIC_UI_RESTRICTIONS,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicUIRestrictions,
        JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
    };
    // winnt.h JOB_OBJECT_UILIMIT_ALL (0xFF); windows-sys 0.61 exports only the eight single flags.
    const JOB_OBJECT_UILIMIT_ALL: JOB_OBJECT_UILIMIT = JOB_OBJECT_UILIMIT_HANDLES
        | JOB_OBJECT_UILIMIT_READCLIPBOARD
        | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
        | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
        | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
        | JOB_OBJECT_UILIMIT_GLOBALATOMS
        | JOB_OBJECT_UILIMIT_DESKTOP
        | JOB_OBJECT_UILIMIT_EXITWINDOWS;
    const _: () = assert!(JOB_OBJECT_UILIMIT_ALL == 0xFF);
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
        DETACHED_PROCESS, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
        GetCurrentProcess, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
        OpenProcessToken, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW,
        STARTUPINFOW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
    };

    const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: usize = 0x0002_0002;
    const PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY: usize = 0x0002_0007;
    const PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES: usize = 0x0002_0009;
    const PROC_THREAD_ATTRIBUTE_JOB_LIST: usize = 0x0002_000D;
    const PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY: usize = 0x0002_000E;
    const PROCESS_CREATION_CHILD_PROCESS_RESTRICTED: u32 = 1;

    const JOB_MEMORY_LIMIT_BYTES: usize = 512 * 1024 * 1024;
    // 60 seconds in 100-nanosecond intervals.
    const JOB_PROCESS_TIME_100NS: i64 = 60 * 10_000_000;

    // Process mitigation policy queries for pre-flight verification.
    const PROCESS_DYNAMIC_CODE_POLICY: i32 = 2;
    const PROCESS_CHILD_PROCESS_POLICY: i32 = 13;

    #[repr(C)]
    struct ProcessMitigationDynamicCodePolicy {
        flags: u32,
    }

    #[repr(C)]
    struct ProcessMitigationChildProcessPolicy {
        flags: u32,
    }

    #[link(name = "userenv")]
    unsafe extern "system" {
        fn CreateAppContainerProfile(
            psz_app_container_name: *const u16,
            psz_display_name: *const u16,
            psz_description: *const u16,
            p_capabilities: *const core::ffi::c_void,
            dw_capability_count: u32,
            ppsid_app_container_sid: *mut PSID,
        ) -> i32;

        fn DeleteAppContainerProfile(psz_app_container_name: *const u16) -> i32;

        fn GetAppContainerFolderPath(
            psz_app_container_sid: *const u16,
            ppsz_path: *mut *mut u16,
        ) -> i32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoTaskMemFree(pv: *const core::ffi::c_void);
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertSidToStringSidW(sid: PSID, string_sid: *mut *mut u16) -> i32;
    }

    /// Reads a NUL-terminated UTF-16 string.
    ///
    /// # Safety
    /// `ptr` must point to a valid NUL-terminated UTF-16 string.
    unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
        let mut len = 0usize;
        // SAFETY: the caller guarantees a NUL terminator.
        while unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` u16 values were just read from `ptr`.
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
    }

    /// The folder Windows made for the AppContainer `sid` (`...\Packages\<name>\AC`).
    fn container_folder_path(sid: PSID) -> io::Result<String> {
        let mut sid_str: *mut u16 = ptr::null_mut();
        // SAFETY: valid SID and out pointer; the string is freed with LocalFree below.
        if unsafe { ConvertSidToStringSidW(sid, &mut sid_str) } == 0 || sid_str.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _sid_str_guard = LocalMemGuard(sid_str as *mut core::ffi::c_void);
        let mut path: *mut u16 = ptr::null_mut();
        // SAFETY: valid NUL-terminated SID string and out pointer.
        let hr = unsafe { GetAppContainerFolderPath(sid_str, &mut path) };
        if hr < 0 || path.is_null() {
            return Err(io::Error::other(format!(
                "GetAppContainerFolderPath failed: HRESULT 0x{:08x}",
                hr as u32
            )));
        }
        // SAFETY: Windows returned a NUL-terminated string allocated with CoTaskMemAlloc.
        let folder = unsafe { wide_ptr_to_string(path) };
        // SAFETY: frees the string Windows allocated above.
        unsafe { CoTaskMemFree(path as *const core::ffi::c_void) };
        Ok(folder)
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreatePipe(
            h_read_pipe: *mut HANDLE,
            h_write_pipe: *mut HANDLE,
            lp_pipe_attributes: *const SECURITY_ATTRIBUTES,
            n_size: u32,
        ) -> i32;

        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *const SECURITY_ATTRIBUTES,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: HANDLE,
        ) -> HANDLE;

        fn GetProcessMitigationPolicy(
            h_process: HANDLE,
            mitigation_policy: i32,
            lp_buffer: *mut core::ffi::c_void,
            dw_length: usize,
        ) -> i32;
    }

    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const OPEN_EXISTING: u32 = 3;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;

    /// Global critical section protecting pipe inheritance & `CreateProcessW` so concurrent spawns
    /// in the host can never inherit each other's pipe handles (W3).
    static SPAWN_LOCK: Mutex<()> = Mutex::new(());

    /// Owned Win32 `HANDLE` closed on drop.
    pub struct OwnedHandle(HANDLE);

    // SAFETY: Win32 process/job/pipe handles are kernel handles safe to send across threads.
    unsafe impl Send for OwnedHandle {}
    unsafe impl Sync for OwnedHandle {}

    impl OwnedHandle {
        pub fn raw(&self) -> HANDLE {
            self.0
        }

        fn into_raw(self) -> HANDLE {
            let h = self.0;
            std::mem::forget(self);
            h
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: owned valid handle.
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    /// Guard for the child's Job Object: calls TerminateJobObject + CloseHandle on kill() / Drop.
    /// It also owns the child's per-spawn AppContainer profile and a handle to the child process:
    /// on drop it terminates the job, waits (bounded) for the child to exit, and only then deletes
    /// the profile. A child that has not exited in time, or a delete that fails, leaves the
    /// profile on the retry list (see [AppContainerProfile]).
    pub struct WinJobGuard {
        handle: HANDLE,
        profile: Option<AppContainerProfile>,
        child: Option<OwnedHandle>,
    }

    /// How long dropping a job guard waits for its terminated child to exit before it leaves the
    /// profile for a later retry.
    const CHILD_EXIT_WAIT_MS: u32 = 2_000;

    unsafe impl Send for WinJobGuard {}
    unsafe impl Sync for WinJobGuard {}

    impl WinJobGuard {
        pub fn raw(&self) -> HANDLE {
            self.handle
        }

        /// The name of the child's AppContainer profile, while it is registered.
        pub fn profile_name(&self) -> Option<String> {
            self.profile.as_ref().map(AppContainerProfile::name)
        }

        pub fn terminate(&self) {
            if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
                // SAFETY: valid job handle owned by this guard.
                unsafe {
                    TerminateJobObject(self.handle, 1);
                }
            }
        }

        /// Keep a handle to the child so drop can wait for its exit.
        fn watch_child(&mut self, process: HANDLE) -> io::Result<()> {
            let mut dup: HANDLE = ptr::null_mut();
            // SAFETY: duplicates a valid process handle within this process.
            let ok = unsafe {
                DuplicateHandle(
                    GetCurrentProcess(),
                    process,
                    GetCurrentProcess(),
                    &mut dup,
                    0,
                    FALSE,
                    DUPLICATE_SAME_ACCESS,
                )
            };
            if ok == 0 || dup.is_null() {
                return Err(io::Error::last_os_error());
            }
            self.child = Some(OwnedHandle(dup));
            Ok(())
        }
    }

    impl Drop for WinJobGuard {
        fn drop(&mut self) {
            self.terminate();
            let child = self.child.take();
            // SAFETY: valid owned process handle.
            let exited = child.as_ref().is_none_or(|child| unsafe {
                WaitForSingleObject(child.raw(), CHILD_EXIT_WAIT_MS) == WAIT_OBJECT_0
            });
            if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
                // SAFETY: owned valid handle.
                unsafe {
                    CloseHandle(self.handle);
                }
                self.handle = ptr::null_mut();
            }
            // The profile goes only after the child exited; otherwise it waits for a retry.
            if let Some(profile) = self.profile.take() {
                if exited {
                    drop(profile);
                } else {
                    tracing::warn!(
                        profile = %profile.name(),
                        "a terminated screen cell had not exited; its AppContainer profile is kept for a retry"
                    );
                    profile.defer(child);
                }
            }
        }
    }

    /// A per-spawn AppContainer profile registered with CreateAppContainerProfile, deleted on drop
    /// together with its storage (%LOCALAPPDATA%\Packages\<name>).
    ///
    /// CreateProcessW with PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES needs a registered
    /// profile: a SID from DeriveAppContainerSidFromAppContainerName alone (no profile) makes
    /// process creation fail with ERROR_FILE_NOT_FOUND (os error 2), which was every screen cell
    /// on Windows (helper_unavailable).
    ///
    /// A delete that fails is recorded and retried before the next profile is created, and by
    /// every sweep; a profile left by a crashed host is deleted by the next host start's sweep.
    pub struct AppContainerProfile {
        name: Vec<u16>,
        sid: OwnedSid,
    }

    // SAFETY: the SID is an immutable heap allocation owned by this value.
    unsafe impl Send for AppContainerProfile {}
    unsafe impl Sync for AppContainerProfile {}

    impl AppContainerProfile {
        /// Registers a fresh random 0-capability profile owned by this process.
        pub fn create() -> io::Result<Self> {
            Self::create_named(&random_appcontainer_name())
        }

        /// Registers the profile with this name; fails when it already exists.
        pub(super) fn create_named(name: &str) -> io::Result<Self> {
            retry_pending_deletes();
            // Marked live before it exists, so a concurrent sweep in this process never takes it.
            profile_registry().live.insert(name.to_owned());
            let name_w = to_wide_nul(OsStr::new(name));
            let display_w = to_wide_nul(OsStr::new("GOAT screen cell"));
            let mut sid_raw: PSID = ptr::null_mut();
            // SAFETY: valid NUL-terminated UTF-16 strings, no capabilities, valid out pointer.
            let hr = unsafe {
                CreateAppContainerProfile(
                    name_w.as_ptr(),
                    display_w.as_ptr(),
                    display_w.as_ptr(),
                    ptr::null(),
                    0,
                    &mut sid_raw,
                )
            };
            if hr < 0 || sid_raw.is_null() {
                profile_registry().live.remove(name);
                // A random name never exists already; any failure (ERROR_ALREADY_EXISTS included)
                // is fail-closed, so a cell never joins another cell's profile.
                return Err(io::Error::other(format!(
                    "CreateAppContainerProfile failed: HRESULT 0x{:08x}",
                    hr as u32
                )));
            }
            Ok(Self {
                name: name_w,
                sid: OwnedSid(sid_raw),
            })
        }

        /// The profile's name without the trailing NUL.
        pub fn name(&self) -> String {
            String::from_utf16_lossy(&self.name[..self.name.len().saturating_sub(1)])
        }

        fn sid(&self) -> PSID {
            self.sid.0
        }

        /// Leave the profile registered and put it on the retry list with the handle of its cell,
        /// so it is deleted only after that cell exited. Transitions out of `live` and into
        /// `pending`/`overflow` under a single lock so a concurrent sweep sees zero gap.
        fn defer(self, child: Option<OwnedHandle>) {
            let name = self.name();
            let mut reg = profile_registry();
            reg.record_pending_locked(name.clone(), child);
            reg.live.remove(&name);
            drop(reg);
            std::mem::forget(self);
        }
    }

    impl Drop for AppContainerProfile {
        fn drop(&mut self) {
            let name = self.name();
            if let Err(err) = delete_profile(&name) {
                tracing::warn!(
                    profile = %name,
                    error = %err,
                    "could not delete a cell AppContainer profile; it is retried later"
                );
                // The cell is gone by now (the job guard waited for it), so no handle is kept.
                // Transition atomically under the single registry lock so sweeps see no gap.
                let mut reg = profile_registry();
                reg.record_pending_locked(name.clone(), None);
                reg.live.remove(&name);
                return;
            }
            profile_registry().live.remove(&name);
        }
    }

    /// Single-lock registry for live cell profiles, pending retry deletes, and bounded overflow
    /// entries so sweeps never observe a gap between leaving `live` and entering `pending`.
    #[derive(Default)]
    struct ProfileRegistry {
        live: std::collections::HashSet<String>,
        pending: HashMap<String, Option<OwnedHandle>>,
        overflow: std::collections::VecDeque<String>,
    }

    /// Bound of the retry list.
    pub const MAX_PENDING_DELETES: usize = 256;

    /// Bound of the overflow set so long-lived hosts never grow unboundedly after retry overflow.
    pub const MAX_OVERFLOW_PROFILES: usize = MAX_PENDING_DELETES;

    impl ProfileRegistry {
        fn record_pending_locked(&mut self, name: String, child: Option<OwnedHandle>) {
            if self.pending.len() >= MAX_PENDING_DELETES && !self.pending.contains_key(&name) {
                static WARNED: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    tracing::warn!(
                        limit = MAX_PENDING_DELETES,
                        "the cell profile retry list is full; the next host start's sweep deletes the rest"
                    );
                }
                // Keep overflowed names out of this process's sweeps in a strictly bounded FIFO
                // set (leaving `live` solely for active `AppContainerProfile` instances).
                if !self.overflow.iter().any(|existing| existing == &name) {
                    while self.overflow.len() >= MAX_OVERFLOW_PROFILES {
                        self.overflow.pop_front();
                    }
                    self.overflow.push_back(name);
                }
            } else {
                self.pending.insert(name, child);
            }
        }

        fn protected_snapshot(&self) -> std::collections::HashSet<String> {
            let mut protected = self.live.clone();
            protected.extend(self.overflow.iter().cloned());
            protected.extend(
                self.pending
                    .iter()
                    .filter(|(_, child)| !cell_exited(child))
                    .map(|(name, _)| name.clone()),
            );
            protected
        }
    }

    fn profile_registry() -> std::sync::MutexGuard<'static, ProfileRegistry> {
        static REGISTRY: std::sync::LazyLock<Mutex<ProfileRegistry>> =
            std::sync::LazyLock::new(Mutex::default);
        REGISTRY.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Put a profile on the retry list.
    fn record_pending(name: String, child: Option<OwnedHandle>) {
        profile_registry().record_pending_locked(name, child);
    }

    fn cell_exited(child: &Option<OwnedHandle>) -> bool {
        // SAFETY: valid owned process handle; a zero timeout only polls.
        child
            .as_ref()
            .is_none_or(|h| unsafe { WaitForSingleObject(h.raw(), 0) } == WAIT_OBJECT_0)
    }

    /// Retry the recorded deletes whose cell exited; what still fails stays on the list.
    pub fn retry_pending_deletes() {
        let ready: Vec<String> = profile_registry()
            .pending
            .iter()
            .filter(|(_, child)| cell_exited(child))
            .map(|(name, _)| name.clone())
            .collect();
        for name in ready {
            if delete_profile(&name).is_ok() {
                profile_registry().pending.remove(&name);
            }
        }
    }

    /// Test support: the names waiting for a retried delete.
    #[doc(hidden)]
    pub fn pending_deletes_for_test() -> Vec<String> {
        profile_registry().pending.keys().cloned().collect()
    }

    /// Test support: put a name on the retry list (no registered profile needed).
    #[doc(hidden)]
    pub fn record_pending_for_test(name: &str) {
        record_pending(name.to_owned(), None);
    }

    /// Test support: whether this process treats the name as held by a live cell or bounded
    /// overflow.
    #[doc(hidden)]
    pub fn is_live_for_test(name: &str) -> bool {
        let reg = profile_registry();
        reg.live.contains(name) || reg.overflow.iter().any(|existing| existing == name)
    }

    /// Test support: forget a name in the live/overflow sets.
    #[doc(hidden)]
    pub fn forget_live_for_test(name: &str) {
        let mut reg = profile_registry();
        reg.live.remove(name);
        reg.overflow.retain(|existing| existing != name);
    }

    /// Test support: number of names currently tracked in the bounded overflow set.
    #[doc(hidden)]
    pub fn overflow_count_for_test() -> usize {
        profile_registry().overflow.len()
    }

    /// Test support: register a profile and put it on the retry list as if its cell (the
    /// process with this pid) had not exited when its job guard dropped.
    #[doc(hidden)]
    pub fn defer_profile_for_test(name: &str, cell_pid: u32) -> io::Result<()> {
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
        let profile = AppContainerProfile::create_named(name)?;
        // SAFETY: plain open; the handle is owned by OwnedHandle.
        let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, FALSE, cell_pid) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        profile.defer(Some(OwnedHandle(raw)));
        Ok(())
    }

    /// The profile's storage folder, %LOCALAPPDATA%\Packages\<name>.
    pub fn profile_storage_dir(name: &str) -> Option<std::path::PathBuf> {
        let local = std::env::var_os("LOCALAPPDATA")?;
        Some(Path::new(&local).join("Packages").join(name))
    }

    /// Delete the profile registration and its storage folder. A registration that is already
    /// gone counts as deleted (a retry after a partial delete); a storage folder that cannot be
    /// removed is an error, so the name is retried.
    fn delete_profile(name: &str) -> io::Result<()> {
        // HRESULT_FROM_WIN32 of ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_NOT_FOUND.
        const GONE: [u32; 3] = [0x8007_0002, 0x8007_0003, 0x8007_0490];
        let name_w = to_wide_nul(OsStr::new(name));
        // SAFETY: valid NUL-terminated UTF-16 name.
        let hr = unsafe { DeleteAppContainerProfile(name_w.as_ptr()) };
        if hr < 0 && !GONE.contains(&(hr as u32)) {
            return Err(io::Error::other(format!(
                "DeleteAppContainerProfile failed: HRESULT 0x{:08x}",
                hr as u32
            )));
        }
        if let Some(dir) = profile_storage_dir(name)
            && dir.exists()
        {
            std::fs::remove_dir_all(&dir).map_err(|err| {
                io::Error::new(
                    err.kind(),
                    format!("profile storage {}: {err}", dir.display()),
                )
            })?;
        }
        Ok(())
    }

    /// GOAT cell profiles registered for this user: the monikers in the AppContainer mappings
    /// registry key and the package folders under %LOCALAPPDATA%\Packages that carry the GOAT
    /// prefix (either source alone finds a profile).
    pub fn registered_profile_names() -> io::Result<Vec<String>> {
        let from_registry = registry_profile_names();
        let from_folders = package_folder_names();
        if let (Err(registry), Err(folders)) = (&from_registry, &from_folders) {
            return Err(io::Error::other(format!(
                "registry: {registry}; package folders: {folders}"
            )));
        }
        let mut names: Vec<String> = Vec::new();
        for name in from_registry
            .into_iter()
            .flatten()
            .chain(from_folders.into_iter().flatten())
        {
            if profile_owner(&name).is_some()
                && !names.iter().any(|n| n.eq_ignore_ascii_case(&name))
            {
                names.push(name);
            }
        }
        Ok(names)
    }

    fn package_folder_names() -> io::Result<Vec<String>> {
        let local = std::env::var_os("LOCALAPPDATA")
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not set"))?;
        let entries = match std::fs::read_dir(Path::new(&local).join("Packages")) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err),
        };
        Ok(entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .collect())
    }

    /// Monikers under HKCU\Software\Classes\Local Settings\Software\Microsoft\Windows\
    /// CurrentVersion\AppContainer\Mappings\<SID>.
    fn registry_profile_names() -> io::Result<Vec<String>> {
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW,
            RegGetValueW, RegOpenKeyExW,
        };
        const ERROR_FILE_NOT_FOUND: u32 = 2;
        const ERROR_NO_MORE_ITEMS: u32 = 259;
        struct KeyGuard(HKEY);
        impl Drop for KeyGuard {
            fn drop(&mut self) {
                // SAFETY: key opened below.
                unsafe {
                    RegCloseKey(self.0);
                }
            }
        }
        let path = to_wide_nul(OsStr::new(
            r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppContainer\Mappings",
        ));
        let mut raw: HKEY = ptr::null_mut();
        // SAFETY: NUL-terminated path, valid out pointer.
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut raw) };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(Vec::new());
        }
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let key = KeyGuard(raw);
        let moniker_w = to_wide_nul(OsStr::new("Moniker"));
        let mut names = Vec::new();
        for index in 0u32.. {
            let mut sid_buf = [0u16; 256];
            let mut sid_len = sid_buf.len() as u32;
            // SAFETY: writable buffer of sid_len characters; the optional outputs are null.
            let status = unsafe {
                RegEnumKeyExW(
                    key.0,
                    index,
                    sid_buf.as_mut_ptr(),
                    &mut sid_len,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status != 0 {
                return Err(io::Error::from_raw_os_error(status as i32));
            }
            let mut subkey: Vec<u16> = sid_buf[..sid_len as usize].to_vec();
            subkey.push(0);
            let mut buf = [0u16; 256];
            let mut len = std::mem::size_of_val(&buf) as u32;
            // SAFETY: NUL-terminated subkey and value names, writable buffer of len bytes.
            let status = unsafe {
                RegGetValueW(
                    key.0,
                    subkey.as_ptr(),
                    moniker_w.as_ptr(),
                    RRF_RT_REG_SZ,
                    ptr::null_mut(),
                    buf.as_mut_ptr().cast(),
                    &mut len,
                )
            };
            if status == 0 {
                let chars = (len as usize / 2).min(buf.len());
                names.push(
                    String::from_utf16_lossy(&buf[..chars])
                        .trim_end_matches('\0')
                        .to_owned(),
                );
            }
        }
        Ok(names)
    }

    /// The creation time (FILETIME) of the running process with this pid, or None when no such
    /// process runs or it cannot be queried.
    pub fn process_started(pid: u32) -> Option<u64> {
        match owner_query(pid) {
            OwnerQuery::Running(started) => started,
            OwnerQuery::Gone | OwnerQuery::Unknown => None,
        }
    }

    enum OwnerQuery {
        /// Running, with its creation time when it could be read.
        Running(Option<u64>),
        Gone,
        /// Exists but this user may not open it.
        Unknown,
    }

    fn owner_query(pid: u32) -> OwnerQuery {
        use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, FILETIME, GetLastError};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        const STILL_ACTIVE: u32 = 259;
        // SAFETY: a plain query; the handle is closed by OwnedHandle.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid) };
        if handle.is_null() {
            // SAFETY: reads this thread's last error.
            return if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
                OwnerQuery::Gone
            } else {
                OwnerQuery::Unknown
            };
        }
        let handle = OwnedHandle(handle);
        let mut code = 0u32;
        // SAFETY: valid process handle and out pointer.
        if unsafe { GetExitCodeProcess(handle.raw(), &mut code) } != 0 && code != STILL_ACTIVE {
            return OwnerQuery::Gone;
        }
        let zero = || FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero(), zero(), zero(), zero());
        // SAFETY: valid process handle and out pointers.
        let ok = unsafe {
            GetProcessTimes(
                handle.raw(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        };
        OwnerQuery::Running(
            (ok != 0).then(|| {
                (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
            }),
        )
    }

    /// Whether the host that owns a profile still runs: a process with its pid and its start
    /// time. A process this user may not open, or whose start time cannot be read, counts as
    /// the owner (its profiles are left alone).
    pub fn owner_alive(owner: ProfileOwner) -> bool {
        match owner_query(owner.pid) {
            OwnerQuery::Running(Some(started)) => started == owner.started,
            OwnerQuery::Running(None) | OwnerQuery::Unknown => true,
            OwnerQuery::Gone => false,
        }
    }

    /// Delete GOAT cell profiles (registration and storage) left by hosts that are gone, and
    /// this process's own profiles no live cell holds (failed or put-off deletes included). A
    /// failure is reported and retried by the next sweep.
    pub fn sweep_stale_profiles() -> io::Result<SweepReport> {
        let names = registered_profile_names()?;
        // Snapshot live, bounded overflow, and running-cell pending profiles atomically under the
        // single registry lock so a concurrent `defer()` or `Drop` can never leave a sweep gap.
        let live = profile_registry().protected_snapshot();
        let report = super::sweep_profiles(
            names.iter().map(String::as_str),
            ProfileOwner::current(),
            &live,
            owner_alive,
            |name| delete_profile(name).map_err(|e| e.to_string()),
        );
        {
            let mut reg = profile_registry();
            for name in &report.deleted {
                reg.pending.retain(|p, _| !p.eq_ignore_ascii_case(name));
            }
        }
        for (name, err) in &report.failed {
            tracing::warn!(profile = %name, error = %err, "could not delete a stale cell AppContainer profile; the next sweep retries it");
        }
        Ok(report)
    }

    /// Test support: register a GOAT-named profile and drop its guard without deleting it, as a
    /// host that crashed right after creating it would leave it.
    #[doc(hidden)]
    pub fn leak_profile_for_test(name: &str) -> io::Result<()> {
        let profile = AppContainerProfile::create_named(name)?;
        profile_registry().live.remove(name);
        std::mem::forget(profile);
        Ok(())
    }

    /// Test support: whether `name` is registered (creating it fails while it exists).
    #[doc(hidden)]
    pub fn profile_exists_for_test(name: &str) -> bool {
        AppContainerProfile::create_named(name).is_err()
    }

    struct OwnedSid(PSID);
    impl Drop for OwnedSid {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: SID allocated by `CreateAppContainerProfile`, freed with `FreeSid`.
                unsafe {
                    FreeSid(self.0);
                }
            }
        }
    }

    struct AttrListGuard {
        buf: Vec<u8>,
        initialized: bool,
    }

    impl AttrListGuard {
        fn new(count: u32) -> io::Result<Self> {
            let mut size = 0usize;
            // SAFETY: querying required buffer size.
            unsafe {
                InitializeProcThreadAttributeList(ptr::null_mut(), count, 0, &mut size);
            }
            if size == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut buf = vec![0u8; size];
            // SAFETY: buffer has the exact size returned by Windows.
            let ok = unsafe {
                InitializeProcThreadAttributeList(
                    buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST,
                    count,
                    0,
                    &mut size,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                buf,
                initialized: true,
            })
        }

        fn as_mut_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
            self.buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST
        }
    }

    impl Drop for AttrListGuard {
        fn drop(&mut self) {
            if self.initialized {
                // SAFETY: list was initialized above.
                unsafe {
                    DeleteProcThreadAttributeList(self.as_mut_ptr());
                }
            }
        }
    }

    /// Sandboxed Windows `goat2-screen-cell` child process with stdio pipes and Job guard.
    pub struct SandboxedWinChild {
        pub process: OwnedHandle,
        pub job: WinJobGuard,
        pub stdin: tokio::fs::File,
        pub stdout: tokio::fs::File,
    }

    impl SandboxedWinChild {
        pub fn is_alive(&self) -> io::Result<bool> {
            // SAFETY: valid process handle.
            let wait = unsafe { WaitForSingleObject(self.process.raw(), 0) };
            Ok(wait == WAIT_TIMEOUT)
        }

        pub fn kill_sync(&self) {
            self.job.terminate();
            // SAFETY: valid process handle.
            unsafe {
                TerminateProcess(self.process.raw(), 1);
            }
        }
    }

    fn to_wide_nul(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn create_non_inheritable_pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: ptr::null_mut(),
            bInheritHandle: FALSE,
        };
        let mut r: HANDLE = ptr::null_mut();
        let mut w: HANDLE = ptr::null_mut();
        // SAFETY: valid pointers.
        let ok = unsafe { CreatePipe(&mut r, &mut w, &sa, 0) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((OwnedHandle(r), OwnedHandle(w)))
    }

    fn create_job_object() -> io::Result<WinJobGuard> {
        // SAFETY: anonymous job object with default security.
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let guard = WinJobGuard {
            handle: job,
            profile: None,
            child: None,
        };

        // Strictly NO `JOB_OBJECT_LIMIT_BREAKAWAY_OK` or `SILENT_BREAKAWAY_OK`.
        let mut extended: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        extended.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_PROCESS_TIME;
        extended.BasicLimitInformation.ActiveProcessLimit = 1;
        extended.BasicLimitInformation.PerProcessUserTimeLimit = JOB_PROCESS_TIME_100NS;
        extended.ProcessMemoryLimit = JOB_MEMORY_LIMIT_BYTES;

        // SAFETY: valid job handle and matching struct size.
        let ok = unsafe {
            SetInformationJobObject(
                guard.raw(),
                JobObjectExtendedLimitInformation,
                &extended as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }

        let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: JOB_OBJECT_UILIMIT_ALL,
        };
        let ok = unsafe {
            SetInformationJobObject(
                guard.raw(),
                JobObjectBasicUIRestrictions,
                &ui as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }

        Ok(guard)
    }

    /// Host-side fail-closed pre-flight verification BEFORE sending the first protocol frame (W6).
    /// Verifies `TokenIsAppContainer == 1`, `TokenCapabilities.GroupCount == 0`,
    /// `IsProcessInJob == TRUE`, and Dynamic Code + Child Process mitigation policies.
    ///
    /// # Safety
    ///
    /// `process_handle` must be a valid Windows process handle with `PROCESS_QUERY_LIMITED_INFORMATION`
    /// (or `PROCESS_QUERY_INFORMATION`) access, and `job_handle` must be a valid Windows Job Object
    /// handle for the duration of this call.
    pub unsafe fn verify_child_sandbox(
        process_handle: HANDLE,
        job_handle: HANDLE,
    ) -> io::Result<()> {
        let mut token_raw: HANDLE = ptr::null_mut();
        // SAFETY: querying token of child process we just created.
        if unsafe { OpenProcessToken(process_handle, TOKEN_QUERY, &mut token_raw) } == 0 {
            return Err(io::Error::other(format!(
                "sandbox verify failed: OpenProcessToken: {}",
                io::Error::last_os_error()
            )));
        }
        let token = OwnedHandle(token_raw);

        // 1. TokenIsAppContainer == 1
        let mut is_app_container: u32 = 0;
        let mut ret_len: u32 = 0;
        if unsafe {
            GetTokenInformation(
                token.raw(),
                TokenIsAppContainer,
                &mut is_app_container as *mut _ as *mut _,
                std::mem::size_of::<u32>() as u32,
                &mut ret_len,
            )
        } == 0
            || is_app_container != 1
        {
            return Err(io::Error::other(
                "sandbox verify failed: child token is not an AppContainer",
            ));
        }

        // 2. TokenCapabilities.GroupCount == 0 (0-capability AppContainer)
        let mut cap_len: u32 = 0;
        unsafe {
            GetTokenInformation(
                token.raw(),
                TokenCapabilities,
                ptr::null_mut(),
                0,
                &mut cap_len,
            );
        }
        if cap_len < std::mem::size_of::<u32>() as u32 {
            return Err(io::Error::other(
                "sandbox verify failed: TokenCapabilities query failed",
            ));
        }
        let mut cap_buf = vec![0u8; cap_len as usize];
        if unsafe {
            GetTokenInformation(
                token.raw(),
                TokenCapabilities,
                cap_buf.as_mut_ptr() as *mut _,
                cap_len,
                &mut cap_len,
            )
        } == 0
        {
            return Err(io::Error::other(format!(
                "sandbox verify failed: GetTokenInformation(TokenCapabilities): {}",
                io::Error::last_os_error()
            )));
        }
        // SAFETY: buffer is sized per Windows and starts with `TOKEN_GROUPS::GroupCount`.
        let group_count = unsafe { (*(cap_buf.as_ptr() as *const TOKEN_GROUPS)).GroupCount };
        if group_count != 0 {
            return Err(io::Error::other(format!(
                "sandbox verify failed: expected 0 AppContainer capabilities, got {group_count}"
            )));
        }

        // 3. IsProcessInJob == TRUE
        let mut in_job: i32 = 0;
        if unsafe { IsProcessInJob(process_handle, job_handle, &mut in_job) } == 0 || in_job == 0 {
            return Err(io::Error::other(
                "sandbox verify failed: child is not assigned to the sandbox Job Object",
            ));
        }

        // 4. ProcessDynamicCodePolicy: ProhibitDynamicCode (bit 0) must be active.
        let mut dyn_code = ProcessMitigationDynamicCodePolicy { flags: 0 };
        if unsafe {
            GetProcessMitigationPolicy(
                process_handle,
                PROCESS_DYNAMIC_CODE_POLICY,
                &mut dyn_code as *mut _ as *mut _,
                std::mem::size_of::<ProcessMitigationDynamicCodePolicy>(),
            )
        } == 0
            || (dyn_code.flags & 0x1) == 0
        {
            return Err(io::Error::other(
                "sandbox verify failed: ProhibitDynamicCode mitigation not active",
            ));
        }

        // 5. ProcessChildProcessPolicy: NoChildProcessCreation (bit 0) must be active.
        let mut child_proc = ProcessMitigationChildProcessPolicy { flags: 0 };
        if unsafe {
            GetProcessMitigationPolicy(
                process_handle,
                PROCESS_CHILD_PROCESS_POLICY,
                &mut child_proc as *mut _ as *mut _,
                std::mem::size_of::<ProcessMitigationChildProcessPolicy>(),
            )
        } == 0
            || (child_proc.flags & 0x1) == 0
        {
            return Err(io::Error::other(
                "sandbox verify failed: NoChildProcessCreation mitigation not active",
            ));
        }

        Ok(())
    }

    /// Spawn `goat2-screen-cell` inside a per-spawn random 0-capability AppContainer profile with an
    /// atomic Job Object, strict Process Mitigation Policies, minimal `{SystemRoot}` environment,
    /// `%SystemRoot%\System32` CWD, and host-side pre-flight verification before resuming execution.
    pub fn spawn_sandboxed(path: &Path) -> io::Result<SandboxedWinChild> {
        let win32k_disable = std::env::var("GOAT2_WIN_SANDBOX_DISABLE_WIN32K_MITIGATION")
            .ok()
            .as_deref()
            != Some("1");
        let mitigations = WinMitigationFlags::strict().with_win32k_disable(win32k_disable);

        // 1. Per-spawn random 0-capability AppContainer profile (fail-closed, NO fixed profile
        //    fallback). It is deleted when the job guard drops, after the child was terminated.
        let profile = AppContainerProfile::create()?;
        let sid = profile.sid();

        // 2. Atomic Job Object (no BREAKAWAY_OK); it owns the profile from here on.
        let mut job = create_job_object()?;
        job.profile = Some(profile);

        // 3. Minimal environment (`SystemRoot`, and `LOCALAPPDATA`/`TEMP`/`TMP` inside the cell's
        //    own container folder) and CWD `%SystemRoot%\System32`.
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
        let container_folder = container_folder_path(sid)?;
        let mut env_block = build_cell_env_block(&system_root, &container_folder);
        let cwd_w = to_wide_nul(OsStr::new(&format!(r"{system_root}\System32")));
        let app_w = to_wide_nul(path.as_os_str());
        let mut cmdline_w = to_wide_nul(OsStr::new(&format!("\"{}\"", path.display())));

        // 4. Global spawn critical section protecting inheritable handles.
        let (stdin_w, stdout_r, process_handle, thread_handle) = {
            let _guard = SPAWN_LOCK.lock().unwrap();
            let (stdin_r, stdin_w) = create_non_inheritable_pipe()?;
            let (stdout_r, stdout_w) = create_non_inheritable_pipe()?;

            let nul_w_name = to_wide_nul(OsStr::new("NUL"));
            let sa_nul = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: ptr::null_mut(),
                bInheritHandle: TRUE,
            };
            // SAFETY: opening Windows NUL device for stderr.
            let nul_raw = unsafe {
                CreateFileW(
                    nul_w_name.as_ptr(),
                    GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    &sa_nul,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    ptr::null_mut(),
                )
            };
            if nul_raw == INVALID_HANDLE_VALUE || nul_raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            let nul_w = OwnedHandle(nul_raw);

            // Mark ONLY the three child stdio handles inheritable while holding SPAWN_LOCK.
            for h in [stdin_r.raw(), stdout_w.raw(), nul_w.raw()] {
                if unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0
                {
                    return Err(io::Error::last_os_error());
                }
            }

            let mut attr_list = AttrListGuard::new(5)?;

            let mut sec_caps = SECURITY_CAPABILITIES {
                AppContainerSid: sid,
                Capabilities: ptr::null_mut(),
                CapabilityCount: 0,
                Reserved: 0,
            };
            if unsafe {
                UpdateProcThreadAttribute(
                    attr_list.as_mut_ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                    &mut sec_caps as *mut _ as *mut _,
                    std::mem::size_of::<SECURITY_CAPABILITIES>(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }

            let mut job_handles = [job.raw()];
            if unsafe {
                UpdateProcThreadAttribute(
                    attr_list.as_mut_ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_JOB_LIST,
                    job_handles.as_mut_ptr() as *mut _,
                    std::mem::size_of_val(&job_handles),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }

            let mut inherit_handles = [stdin_r.raw(), stdout_w.raw(), nul_w.raw()];
            if unsafe {
                UpdateProcThreadAttribute(
                    attr_list.as_mut_ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                    inherit_handles.as_mut_ptr() as *mut _,
                    std::mem::size_of_val(&inherit_handles),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }

            let mut policy_pair = mitigations.to_dword64_pair();
            let mut single_policy = policy_pair[0];
            let mitigation_ok = unsafe {
                UpdateProcThreadAttribute(
                    attr_list.as_mut_ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
                    policy_pair.as_mut_ptr() as *mut _,
                    std::mem::size_of_val(&policy_pair),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if mitigation_ok == 0 {
                // Fallback to single DWORD64 mitigation policy on older Windows builds.
                if unsafe {
                    UpdateProcThreadAttribute(
                        attr_list.as_mut_ptr(),
                        0,
                        PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
                        &mut single_policy as *mut _ as *mut _,
                        std::mem::size_of::<u64>(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                    )
                } == 0
                {
                    return Err(io::Error::last_os_error());
                }
            }

            let mut child_policy: u32 = PROCESS_CREATION_CHILD_PROCESS_RESTRICTED;
            if unsafe {
                UpdateProcThreadAttribute(
                    attr_list.as_mut_ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY,
                    &mut child_policy as *mut _ as *mut _,
                    std::mem::size_of::<u32>(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }

            let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
            startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            startup.StartupInfo.hStdInput = stdin_r.raw();
            startup.StartupInfo.hStdOutput = stdout_w.raw();
            startup.StartupInfo.hStdError = nul_w.raw();
            startup.lpAttributeList = attr_list.as_mut_ptr();

            let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
            // DETACHED_PROCESS: no console. With CREATE_NO_WINDOW Windows still starts a
            // conhost.exe for the console app inside the job, which the one-process job limit and
            // the no-child-process policy refuse, so the child died in DLL init (0xC0000142) before
            // its first frame. Its stdio are the pipes in STARTUPINFO, so it needs no console.
            let flags = EXTENDED_STARTUPINFO_PRESENT
                | DETACHED_PROCESS
                | CREATE_UNICODE_ENVIRONMENT
                | BELOW_NORMAL_PRIORITY_CLASS
                | CREATE_SUSPENDED;

            // SAFETY: all pointers and buffers stay live for the duration of `CreateProcessW`.
            let created = unsafe {
                CreateProcessW(
                    app_w.as_ptr(),
                    cmdline_w.as_mut_ptr(),
                    ptr::null(),
                    ptr::null(),
                    TRUE,
                    flags,
                    env_block.as_mut_ptr() as *const _,
                    cwd_w.as_ptr(),
                    &startup.StartupInfo as *const STARTUPINFOW,
                    &mut pi,
                )
            };
            // Drop child-side handles immediately before unlocking SPAWN_LOCK.
            drop(stdin_r);
            drop(stdout_w);
            drop(nul_w);

            if created == 0 {
                return Err(io::Error::last_os_error());
            }
            (
                stdin_w,
                stdout_r,
                OwnedHandle(pi.hProcess),
                OwnedHandle(pi.hThread),
            )
        };

        // The job guard waits for this child's exit before it deletes the profile.
        if let Err(err) = job.watch_child(process_handle.raw()) {
            job.terminate();
            return Err(err);
        }

        // 5. Pre-flight verification BEFORE resuming the child or sending any frame (fail-closed).
        // SAFETY: `process_handle` and `job` are live owned handles created above.
        if let Err(err) = unsafe { verify_child_sandbox(process_handle.raw(), job.raw()) } {
            job.terminate();
            return Err(err);
        }

        // 6. Verification passed — resume the sandboxed child.
        if unsafe { ResumeThread(thread_handle.raw()) } == u32::MAX {
            let err = io::Error::last_os_error();
            job.terminate();
            return Err(err);
        }
        drop(thread_handle);

        // SAFETY: transfer ownership of the raw Win32 pipe handles into `std::fs::File` -> `tokio::fs::File`.
        let stdin_std = unsafe { std::fs::File::from_raw_handle(stdin_w.into_raw() as RawHandle) };
        let stdout_std =
            unsafe { std::fs::File::from_raw_handle(stdout_r.into_raw() as RawHandle) };

        Ok(SandboxedWinChild {
            process: process_handle,
            job,
            stdin: tokio::fs::File::from_std(stdin_std),
            stdout: tokio::fs::File::from_std(stdout_std),
        })
    }

    const SE_FILE_OBJECT: u32 = 1;
    const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
    const GRANT_ACCESS: u32 = 1;
    const NO_INHERITANCE: u32 = 0;
    const TRUSTEE_IS_SID: u32 = 0;
    const TRUSTEE_IS_WELL_KNOWN_GROUP: u32 = 5;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_EXECUTE: u32 = 0x2000_0000;

    #[repr(C)]
    struct TrusteeW {
        p_multiple_trustee: *mut core::ffi::c_void,
        multiple_trustee_operation: u32,
        trustee_form: u32,
        trustee_type: u32,
        ptstr_name: *mut core::ffi::c_void,
    }

    #[repr(C)]
    struct ExplicitAccessW {
        grf_access_permissions: u32,
        grf_access_mode: u32,
        grf_inheritance: u32,
        trustee: TrusteeW,
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSidToSidW(string_sid: *const u16, sid: *mut PSID) -> i32;
        fn GetNamedSecurityInfoW(
            p_object_name: *const u16,
            object_type: u32,
            security_info: u32,
            ppsid_owner: *mut PSID,
            ppsid_group: *mut PSID,
            pp_dacl: *mut *mut core::ffi::c_void,
            pp_sacl: *mut *mut core::ffi::c_void,
            pp_security_descriptor: *mut *mut core::ffi::c_void,
        ) -> u32;
        fn SetEntriesInAclW(
            c_count_of_explicit_entries: u32,
            p_list_of_explicit_entries: *const ExplicitAccessW,
            old_acl: *mut core::ffi::c_void,
            new_acl: *mut *mut core::ffi::c_void,
        ) -> u32;
        fn SetNamedSecurityInfoW(
            p_object_name: *mut u16,
            object_type: u32,
            security_info: u32,
            psid_owner: PSID,
            psid_group: PSID,
            p_dacl: *mut core::ffi::c_void,
            p_sacl: *mut core::ffi::c_void,
        ) -> u32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(h_mem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    }

    struct LocalMemGuard(*mut core::ffi::c_void);
    impl Drop for LocalMemGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: pointer allocated by Windows LocalAlloc-backed APIs.
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
    }

    /// Verify `binary_path` resides in a dedicated cell subfolder (never granting ACE to
    /// `%LOCALAPPDATA%\Goat2` root!) and apply/verify an `S-1-15-2-1` (`ALL APPLICATION PACKAGES`)
    /// Read+Execute ACE on `binary_path` fail-closed.
    pub fn ensure_cell_binary_ace(binary_path: &Path) -> io::Result<()> {
        if !binary_path.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "cell helper binary does not exist",
            ));
        }
        let canonical = std::fs::canonicalize(binary_path)?;
        let parent = canonical.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to grant ACE: helper binary has no parent directory",
            )
        })?;
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let forbidden_root = std::fs::canonicalize(Path::new(&local_app_data).join("Goat2"))
                .unwrap_or_else(|_| Path::new(&local_app_data).join("Goat2"));
            if parent == forbidden_root || parent == Path::new(&local_app_data) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "refusing to grant ALL APPLICATION PACKAGES ACE at %LOCALAPPDATA%\\Goat2 root; helper must live in a dedicated subfolder",
                ));
            }
        }

        let sid_str = to_wide_nul(OsStr::new("S-1-15-2-1"));
        let mut aap_sid: PSID = ptr::null_mut();
        // SAFETY: valid NUL-terminated UTF-16 SID string and out pointer.
        if unsafe { ConvertStringSidToSidW(sid_str.as_ptr(), &mut aap_sid) } == 0
            || aap_sid.is_null()
        {
            return Err(io::Error::last_os_error());
        }
        let _sid_guard = LocalMemGuard(aap_sid);

        let mut path_w = to_wide_nul(canonical.as_os_str());
        let mut old_dacl: *mut core::ffi::c_void = ptr::null_mut();
        let mut sd: *mut core::ffi::c_void = ptr::null_mut();
        // SAFETY: valid NUL-terminated path and out pointers.
        let status = unsafe {
            GetNamedSecurityInfoW(
                path_w.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut old_dacl,
                ptr::null_mut(),
                &mut sd,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let _sd_guard = LocalMemGuard(sd);

        let ea = ExplicitAccessW {
            grf_access_permissions: GENERIC_READ | GENERIC_EXECUTE,
            grf_access_mode: GRANT_ACCESS,
            grf_inheritance: NO_INHERITANCE,
            trustee: TrusteeW {
                p_multiple_trustee: ptr::null_mut(),
                multiple_trustee_operation: 0,
                trustee_form: TRUSTEE_IS_SID,
                trustee_type: TRUSTEE_IS_WELL_KNOWN_GROUP,
                ptstr_name: aap_sid,
            },
        };
        let mut new_dacl: *mut core::ffi::c_void = ptr::null_mut();
        // SAFETY: valid ExplicitAccessW and old_dacl pointer.
        let acl_status = unsafe { SetEntriesInAclW(1, &ea, old_dacl, &mut new_dacl) };
        if acl_status != 0 || new_dacl.is_null() {
            return Err(io::Error::from_raw_os_error(acl_status as i32));
        }
        let _acl_guard = LocalMemGuard(new_dacl);

        // SAFETY: valid path and newly constructed DACL.
        let set_status = unsafe {
            SetNamedSecurityInfoW(
                path_w.as_mut_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                new_dacl,
                ptr::null_mut(),
            )
        };
        if set_status != 0 {
            return Err(io::Error::from_raw_os_error(set_status as i32));
        }
        Ok(())
    }

    /// The Windows first-run probe body (no deadline of its own; [run_first_run_probe] and
    /// [start_time_probe] bound it): the AppContainer read/execute ACE on the helper (on the
    /// blocking pool), a real sandboxed child via ScreenChild::spawn (spawn_sandboxed verifies
    /// AppContainer + 0 capabilities + Job Object + ProhibitDynamicCode + NoChildProcessCreation
    /// before resume), the hello/boot/ready handshake and one trivial cell.
    async fn probe_body(helper_path: std::path::PathBuf) -> Result<(), String> {
        let ace_path = helper_path.clone();
        tokio::task::spawn_blocking(move || ensure_cell_binary_ace(&ace_path))
            .await
            .map_err(|e| format!("cell_binary_ace_failed: {e}"))?
            .map_err(|e| format!("cell_binary_ace_failed: {e}"))?;
        let mut child = crate::screen::child::ScreenChild::spawn(&helper_path)
            .await
            .map_err(|e| format!("sandbox_spawn_failed: {e}"))?;
        let frame = child
            .run(crate::screen::child::CellRequest {
                run_id: "probe",
                turn_id: "probe",
                cell_id: "probe_1",
                code: "return 1 + 1;",
                reset: true,
                limits: serde_json::json!({}),
                wall_ms: 5_000,
                mode: crate::screen::goat_port::CellMode::Code,
                code_ctx: None,
                binding_hints: crate::screen::ScreenBindingHints::empty(),
                upload_roots: &[],
                brain_deadline: None,
            })
            .await
            .map_err(|e| format!("sandbox_probe_eval_failed: {e}"))?;
        child.kill().await;
        if frame["status"] != "completed" || frame["value"] != serde_json::json!(2) {
            return Err(format!(
                "sandbox_probe_unexpected_frame: {}",
                frame["status"]
            ));
        }
        Ok(())
    }

    /// Run the first-run probe once for this host start (memory only), bounded by the deadline.
    pub async fn run_first_run_probe(
        probe_state: &SandboxProbeState,
        helper_path: &Path,
        deadline: std::time::Duration,
    ) -> Result<(), String> {
        let helper = helper_path.to_path_buf();
        outcome_result(
            probe_state
                .probe_once(deadline, move || probe_body(helper))
                .await,
        )
    }

    /// What Host::start runs on Windows, all of it under one deadline: delete cell profiles a
    /// crashed host left behind (see [sweep_stale_profiles], on the blocking pool), then the probe
    /// body.
    pub async fn start_time_probe(
        probe_state: &SandboxProbeState,
        helper_path: &Path,
        deadline: std::time::Duration,
    ) -> Result<(), String> {
        let helper = helper_path.to_path_buf();
        let run = probe_state
            .probe_once(deadline, move || async move {
                match tokio::task::spawn_blocking(sweep_stale_profiles).await {
                    Ok(Ok(report)) if !report.deleted.is_empty() => tracing::info!(
                        count = report.deleted.len(),
                        "deleted cell AppContainer profiles left by an earlier host"
                    ),
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => tracing::warn!(
                        error = %err,
                        "could not sweep stale cell AppContainer profiles"
                    ),
                    Err(err) => {
                        tracing::warn!(error = %err, "cell AppContainer profile sweep panicked")
                    }
                }
                probe_body(helper).await
            })
            .await;
        outcome_result(run)
    }

    fn outcome_result(run: ProbeRun) -> Result<(), String> {
        match run.outcome {
            SandboxProbeOutcome::Ok => Ok(()),
            SandboxProbeOutcome::Failed(reason) => Err(reason),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_appcontainer_names_are_unique_and_well_formed() {
        let a = random_appcontainer_name();
        let b = random_appcontainer_name();
        assert_ne!(a, b);
        for name in [&a, &b] {
            assert!(name.starts_with("Goat2.Cell."), "{name}");
            assert_eq!(profile_owner(name), Some(ProfileOwner::current()));
        }
        let widest = ProfileOwner {
            pid: u32::MAX,
            started: u64::MAX,
        };
        let name = appcontainer_name_for(widest);
        assert!(name.len() <= 64, "{name}");
        assert_eq!(profile_owner(&name), Some(widest));
        assert_eq!(profile_owner(&name.to_lowercase()), Some(widest));
        for foreign in [
            "Microsoft.Windows.Photos",
            "Goat2.Cell.0123456789abcdef0123456789abcdef",
            "Goat2.Cell.12.0123456789abcdef",
            "Goat2.Cell.12.0123456789abcdef.0123456789abcdeg",
            "Goat2.Cell.x.0123456789abcdef.0123456789abcdef",
            "Goat2.Cell.12.0123456789abcdef.0123456789abcdef.extra",
        ] {
            assert_eq!(profile_owner(foreign), None, "{foreign}");
        }
    }

    #[test]
    fn sweep_takes_gone_hosts_profiles_and_own_idle_ones_and_retries_failures() {
        let owner = |pid, started| ProfileOwner { pid, started };
        let me = owner(100, 7);
        let crashed = appcontainer_name_for(owner(200, 5));
        let other_live_host = appcontainer_name_for(owner(300, 9));
        // The pid of a crashed host reused by an unrelated process started later.
        let reused_pid = appcontainer_name_for(owner(300, 1));
        let mine_live = appcontainer_name_for(me);
        let mine_idle = appcontainer_name_for(me);
        let live: std::collections::HashSet<String> = [mine_live.clone()].into();
        let crashed_folder = crashed.to_lowercase();
        let mine_live_folder = mine_live.to_lowercase();
        let names = [
            crashed.as_str(),
            crashed_folder.as_str(),
            other_live_host.as_str(),
            reused_pid.as_str(),
            mine_live_folder.as_str(),
            mine_idle.as_str(),
            "Microsoft.Windows.Photos",
        ];
        let alive = |o: ProfileOwner| o == owner(300, 9);
        assert_eq!(
            stale_profiles(names, me, &live, alive),
            vec![crashed.clone(), reused_pid.clone(), mine_idle.clone()]
        );

        // A delete that fails is reported, and the next sweep (the name is still registered)
        // retries it.
        let first = sweep_profiles(names, me, &live, alive, |name| {
            if name == crashed {
                Err("storage in use".to_owned())
            } else {
                Ok(())
            }
        });
        assert_eq!(first.deleted, vec![reused_pid.clone(), mine_idle.clone()]);
        assert_eq!(
            first.failed,
            vec![(crashed.clone(), "storage in use".to_owned())]
        );
        let left = [
            crashed.as_str(),
            other_live_host.as_str(),
            mine_live.as_str(),
        ];
        let second = sweep_profiles(left, me, &live, alive, |_| Ok(()));
        assert_eq!(second.deleted, vec![crashed]);
        assert!(second.failed.is_empty());
    }

    #[test]
    fn cell_env_block_holds_only_the_sorted_container_variables_double_nul_terminated() {
        let folder = r"C:\Users\u\AppData\Local\Packages\goat2.cell.ab\AC";
        let block = build_cell_env_block(r"C:\Windows", folder);
        assert!(block.ends_with(&[0, 0]));
        let decoded = String::from_utf16(&block[..block.len() - 2]).unwrap();
        let entries: Vec<&str> = decoded.split('\0').collect();
        assert_eq!(
            entries,
            [
                format!("LOCALAPPDATA={folder}").as_str(),
                r"SystemRoot=C:\Windows",
                format!(r"TEMP={folder}\Temp").as_str(),
                format!(r"TMP={folder}\Temp").as_str(),
            ]
        );
        let mut sorted = entries.clone();
        sorted.sort_by_key(|e| e.to_ascii_uppercase());
        assert_eq!(entries, sorted, "Windows wants the block sorted");

        let sanitized = build_cell_env_block("C:\\Windows\0\r\nEXTRA=1", r"C:\AC\");
        let decoded2 = String::from_utf16(&sanitized[..sanitized.len() - 2]).unwrap();
        assert_eq!(
            decoded2.split('\0').collect::<Vec<_>>(),
            [
                r"LOCALAPPDATA=C:\AC\",
                r"SystemRoot=C:\WindowsEXTRA=1",
                r"TEMP=C:\AC\Temp",
                r"TMP=C:\AC\Temp",
            ]
        );
    }

    #[test]
    fn mitigation_flags_encode_strict_and_edr_fallback_masks() {
        let strict = WinMitigationFlags::strict().to_dword64_pair();
        assert_eq!(strict[1], 0);
        for bit in [
            MITIGATION_HEAP_TERMINATE_ALWAYS_ON,
            MITIGATION_BOTTOM_UP_ASLR_ALWAYS_ON,
            MITIGATION_HIGH_ENTROPY_ASLR_ALWAYS_ON,
            MITIGATION_STRICT_HANDLE_CHECKS_ALWAYS_ON,
            MITIGATION_WIN32K_SYSTEM_CALL_DISABLE_ALWAYS_ON,
            MITIGATION_EXTENSION_POINT_DISABLE_ALWAYS_ON,
            MITIGATION_PROHIBIT_DYNAMIC_CODE_ALWAYS_ON,
            MITIGATION_FONT_DISABLE_NONSYSTEM_FONTS,
            MITIGATION_IMAGE_LOAD_NO_REMOTE_ALWAYS_ON,
            MITIGATION_IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON,
            MITIGATION_IMAGE_LOAD_PREFER_SYSTEM32_ALWAYS_ON,
        ] {
            assert_ne!(strict[0] & bit, 0, "missing mitigation bit 0x{bit:x}");
        }

        let edr = WinMitigationFlags::strict()
            .with_win32k_disable(false)
            .to_dword64_pair();
        assert_eq!(edr[0] & MITIGATION_WIN32K_SYSTEM_CALL_DISABLE_ALWAYS_ON, 0);
        assert_ne!(edr[0] & MITIGATION_PROHIBIT_DYNAMIC_CODE_ALWAYS_ON, 0);
    }

    /// Red on Windows before the per-spawn profile: `CreateProcessW` failed with os error 2 for a
    /// SID that only `DeriveAppContainerSidFromAppContainerName` produced, so no cell ever ran.
    #[cfg(windows)]
    #[tokio::test]
    async fn sandboxed_cell_spawns_and_evaluates_on_windows() {
        let helper = crate::screen::test_support::ensure_helper();
        let mut child = crate::screen::child::ScreenChild::spawn(&helper)
            .await
            .expect("the sandboxed goat2-screen-cell starts");
        let frame = child
            .run(crate::screen::child::CellRequest {
                run_id: "r1",
                turn_id: "t1",
                cell_id: "c1",
                code: "return 1 + 1;",
                reset: true,
                limits: serde_json::json!({}),
                wall_ms: 10_000,
                mode: crate::screen::goat_port::CellMode::Code,
                code_ctx: None,
                binding_hints: crate::screen::ScreenBindingHints::empty(),
                upload_roots: &[],
                brain_deadline: None,
            })
            .await
            .expect("the cell runs");
        assert_eq!(frame["status"], "completed", "{frame}");
        assert_eq!(frame["value"], serde_json::json!(2), "{frame}");
        child.kill().await;
    }

    /// The sandboxed child must reach its `hello` frame; when it dies first the test names its exit
    /// code (stderr goes to NUL inside the sandbox, so the code is the only evidence).
    #[cfg(windows)]
    #[tokio::test]
    async fn sandboxed_child_completes_the_handshake_on_windows() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let helper = crate::screen::test_support::ensure_helper();
        let mut child = platform::spawn_sandboxed(&helper).expect("sandboxed spawn");
        let mut out = tokio::io::BufReader::new(child.stdout);
        let exit_code = |process: windows_sys::Win32::Foundation::HANDLE| {
            // SAFETY: valid owned process handle and out pointer.
            unsafe {
                windows_sys::Win32::System::Threading::WaitForSingleObject(process, 5_000);
                let mut code = 0u32;
                windows_sys::Win32::System::Threading::GetExitCodeProcess(process, &mut code);
                code
            }
        };
        let mut hello = String::new();
        let read = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            out.read_line(&mut hello),
        )
        .await;
        assert!(
            hello.contains("hello"),
            "no hello frame (read: {read:?}, line: {hello:?}); child exit code 0x{:08x}",
            exit_code(child.process.raw())
        );
        child
            .stdin
            .write_all(b"{\"t\":\"boot\",\"version\":1}\n")
            .await
            .unwrap();
        child.stdin.flush().await.unwrap();
        let mut ready = String::new();
        let read = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            out.read_line(&mut ready),
        )
        .await;
        assert!(
            ready.contains("ready"),
            "no ready frame after boot (read: {read:?}, line: {ready:?}); child exit code 0x{:08x} \
             (1 = the cell's own isolation check refused its environment, token, job or mitigations)",
            exit_code(child.process.raw())
        );
    }

    /// Each spawn registers its own profile and deletes it with the child's job.
    #[cfg(windows)]
    #[test]
    fn sandboxed_spawn_deletes_its_profile_with_the_job() {
        use platform::AppContainerProfile;
        let helper = crate::screen::test_support::ensure_helper();
        let first = platform::spawn_sandboxed(&helper).expect("sandboxed spawn");
        let second = platform::spawn_sandboxed(&helper).expect("second sandboxed spawn");
        let name = first.job.profile_name().expect("first profile");
        let other = second.job.profile_name().expect("second profile");
        assert_ne!(name, other, "every spawn has its own profile");
        assert!(name.starts_with("Goat2.Cell."), "{name}");
        assert!(
            AppContainerProfile::create_named(&name).is_err(),
            "the profile is registered while the child lives"
        );
        drop(first);
        let again = AppContainerProfile::create_named(&name)
            .expect("the profile was deleted with the job, so the name is free again");
        drop(again);
        drop(second);
    }

    /// Spawn a stand-in host process that proves it started (its first output line) and then
    /// waits until it is killed; returns it with the owner its profiles would carry.
    #[cfg(windows)]
    fn stand_in_host() -> (std::process::Child, ProfileOwner) {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        let mut host = Command::new("cmd")
            .args(["/Q", "/C", "echo ready& ping -n 3600 127.0.0.1 >NUL"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start the stand-in host");
        let mut line = String::new();
        BufReader::new(host.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "ready");
        let started = platform::process_started(host.id()).expect("stand-in host start time");
        let owner = ProfileOwner {
            pid: host.id(),
            started,
        };
        (host, owner)
    }

    #[cfg(windows)]
    fn has(names: &[String], name: &str) -> bool {
        names.iter().any(|n| n.eq_ignore_ascii_case(name))
    }

    /// A host that crashed (killed before its profile guards ran) leaves its cell profiles and
    /// their storage; the next host start's sweep deletes them, and never touches the profiles
    /// of a host that still runs.
    #[cfg(windows)]
    #[test]
    fn windows_next_start_removes_the_profiles_of_a_crashed_host() {
        let _lists = profile_lists();
        let (mut host, owner) = stand_in_host();
        assert!(platform::owner_alive(owner));
        let crashed_host_profile = appcontainer_name_for(owner);
        platform::leak_profile_for_test(&crashed_host_profile).unwrap();
        let storage = platform::profile_storage_dir(&crashed_host_profile).unwrap();
        assert!(storage.exists(), "{}", storage.display());
        let found = platform::registered_profile_names().unwrap();
        assert!(has(&found, &crashed_host_profile), "{found:?}");

        // While that host runs, its profile stays.
        let report = platform::sweep_stale_profiles().unwrap();
        assert!(!has(&report.deleted, &crashed_host_profile), "{report:?}");
        assert!(platform::profile_exists_for_test(&crashed_host_profile));

        // The host crashes: hard kill, no cleanup. The next start's sweep removes the profile
        // and its storage.
        host.kill().unwrap();
        host.wait().unwrap();
        assert!(!platform::owner_alive(owner));
        let report = platform::sweep_stale_profiles().unwrap();
        assert!(has(&report.deleted, &crashed_host_profile), "{report:?}");
        assert!(!platform::profile_exists_for_test(&crashed_host_profile));
        assert!(!storage.exists(), "{}", storage.display());
    }

    /// A delete that fails (a file in the profile's storage is held open) is recorded: the
    /// profile is retried before the next profile is created, and by the next sweep.
    #[cfg(windows)]
    #[test]
    fn windows_failed_profile_delete_is_retried() {
        let _lists = profile_lists();
        use std::os::windows::fs::OpenOptionsExt;
        let hold = |name: &str| {
            let dir = platform::profile_storage_dir(name).unwrap();
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .share_mode(0)
                .open(dir.join("held.bin"))
                .unwrap()
        };

        // Dropping a profile whose storage cannot be removed puts it on the retry list.
        let profile = platform::AppContainerProfile::create().unwrap();
        let name = profile.name();
        let file = hold(&name);
        drop(profile);
        assert!(has(&platform::pending_deletes_for_test(), &name));
        assert!(platform::profile_storage_dir(&name).unwrap().exists());
        drop(file);
        // The next profile creation retries it.
        let next = platform::AppContainerProfile::create().unwrap();
        assert!(!has(&platform::pending_deletes_for_test(), &name));
        assert!(!platform::profile_storage_dir(&name).unwrap().exists());
        drop(next);

        // A stale profile the sweep cannot delete is reported and deleted by the next sweep.
        let idle = random_appcontainer_name();
        platform::leak_profile_for_test(&idle).unwrap();
        let file = hold(&idle);
        let report = platform::sweep_stale_profiles().unwrap();
        assert!(
            report
                .failed
                .iter()
                .any(|(n, _)| n.eq_ignore_ascii_case(&idle)),
            "{report:?}"
        );
        drop(file);
        let report = platform::sweep_stale_profiles().unwrap();
        assert!(has(&report.deleted, &idle), "{report:?}");
        assert!(!platform::profile_storage_dir(&idle).unwrap().exists());
        assert!(!platform::profile_exists_for_test(&idle));
    }

    /// A sweep while a cell runs keeps that cell's profile; the cell's end deletes it.
    #[cfg(windows)]
    #[test]
    fn windows_sweep_keeps_the_profile_of_a_running_cell() {
        let _lists = profile_lists();
        let helper = crate::screen::test_support::ensure_helper();
        let child = platform::spawn_sandboxed(&helper).expect("sandboxed spawn");
        let name = child.job.profile_name().expect("profile");
        let report = platform::sweep_stale_profiles().unwrap();
        assert!(!has(&report.deleted, &name), "{report:?}");
        assert!(platform::profile_exists_for_test(&name));
        drop(child);
        assert!(!platform::profile_exists_for_test(&name));
        assert!(!platform::profile_storage_dir(&name).unwrap().exists());
    }

    /// Windows tests that read or change this process's profile lists run one at a time.
    #[cfg(windows)]
    static PROFILE_LISTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[cfg(windows)]
    fn profile_lists() -> std::sync::MutexGuard<'static, ()> {
        PROFILE_LISTS.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A profile put off because its cell had not exited is deleted neither by the retry nor by
    /// a sweep while that cell runs, and is deleted once it exited.
    #[cfg(windows)]
    #[test]
    fn windows_deferred_profile_waits_for_its_cell_to_exit() {
        let _lists = profile_lists();
        let (mut cell, _) = stand_in_host();
        let name = random_appcontainer_name();
        platform::defer_profile_for_test(&name, cell.id()).unwrap();
        assert!(has(&platform::pending_deletes_for_test(), &name));

        platform::retry_pending_deletes();
        assert!(platform::profile_exists_for_test(&name));
        let report = platform::sweep_stale_profiles().unwrap();
        assert!(!has(&report.deleted, &name), "{report:?}");
        assert!(platform::profile_exists_for_test(&name));

        cell.kill().unwrap();
        cell.wait().unwrap();
        platform::retry_pending_deletes();
        assert!(!has(&platform::pending_deletes_for_test(), &name));
        assert!(!platform::profile_exists_for_test(&name));
    }

    /// The retry list is bounded; a profile past the bound is kept out of this process's
    /// sweeps (left for the next host start's sweep).
    #[cfg(windows)]
    #[test]
    fn windows_retry_list_is_bounded() {
        let _lists = profile_lists();
        platform::retry_pending_deletes();
        let start = platform::pending_deletes_for_test().len();
        let names: Vec<String> = (start..=platform::MAX_PENDING_DELETES)
            .map(|_| random_appcontainer_name())
            .collect();
        for name in &names {
            platform::record_pending_for_test(name);
        }
        assert_eq!(
            platform::pending_deletes_for_test().len(),
            platform::MAX_PENDING_DELETES
        );
        let overflow = names.last().unwrap();
        assert!(!has(&platform::pending_deletes_for_test(), overflow));
        assert!(platform::is_live_for_test(overflow));
        // Overflow tracking itself stays strictly bounded to MAX_OVERFLOW_PROFILES.
        let extra: Vec<String> = (0..(platform::MAX_OVERFLOW_PROFILES + 8))
            .map(|_| random_appcontainer_name())
            .collect();
        for name in &extra {
            platform::record_pending_for_test(name);
        }
        assert!(
            platform::overflow_count_for_test() <= platform::MAX_OVERFLOW_PROFILES,
            "overflow tracking must remain bounded"
        );
        // None of these names is registered, so the retry clears the list.
        platform::retry_pending_deletes();
        assert!(platform::pending_deletes_for_test().is_empty());
        platform::forget_live_for_test(overflow);
        for name in &extra {
            platform::forget_live_for_test(name);
        }
    }

    #[test]
    fn sandbox_tag_matches_current_platform() {
        #[cfg(target_os = "linux")]
        assert_eq!(sandbox_tag(), "linux-seccomp-v1");
        #[cfg(target_os = "macos")]
        assert_eq!(sandbox_tag(), "macos-seatbelt-v1");
        #[cfg(target_os = "windows")]
        assert_eq!(sandbox_tag(), "win-appcontainer-v1");
    }

    #[test]
    fn sandbox_probe_state_caches_and_fails_closed() {
        let state = SandboxProbeState::new();
        let mut runs = 0u32;
        let first = state.get_or_probe("sha_a", "22631", || {
            runs += 1;
            Err("socket connect unexpectedly succeeded".to_owned())
        });
        assert_eq!(
            first,
            SandboxProbeOutcome::Failed("socket connect unexpectedly succeeded".to_owned())
        );
        assert!(!first.is_ok());

        // Cached failure is returned immediately without re-running probe (fail-closed).
        let second = state.get_or_probe("sha_a", "22631", || {
            runs += 1;
            Ok(())
        });
        assert_eq!(second, first);
        assert_eq!(runs, 1);

        // New binary hash re-probes cleanly.
        let third = state.get_or_probe("sha_b", "22631", || {
            runs += 1;
            Ok(())
        });
        assert_eq!(third, SandboxProbeOutcome::Ok);
        assert_eq!(runs, 2);
    }

    fn counted(
        runs: std::sync::Arc<std::sync::atomic::AtomicU32>,
        result: Result<(), String>,
    ) -> impl FnOnce() -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send>> {
        move || {
            Box::pin(async move {
                runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                result
            })
        }
    }

    #[tokio::test]
    async fn probe_runs_once_per_host_start_and_keeps_its_outcome_in_memory_only() {
        use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
        let deadline = Duration::from_secs(60);
        let runs = std::sync::Arc::new(AtomicU32::new(0));

        let state = SandboxProbeState::new();
        let first = state
            .probe_once(deadline, counted(runs.clone(), Ok(())))
            .await;
        assert_eq!((first.outcome, first.ran), (SandboxProbeOutcome::Ok, true));
        assert_eq!(state.gate_reason(), None);
        // The same host start keeps its outcome: no second probe.
        let again = state
            .probe_once(deadline, counted(runs.clone(), Err("boom".into())))
            .await;
        assert_eq!((again.outcome, again.ran), (SandboxProbeOutcome::Ok, false));
        assert_eq!(runs.load(SeqCst), 1);

        // A new host start (fresh state) probes again; a failure stays for that start.
        let next_start = SandboxProbeState::new();
        let failed = next_start
            .probe_once(deadline, counted(runs.clone(), Err("boom".into())))
            .await;
        assert_eq!(failed.outcome, SandboxProbeOutcome::Failed("boom".into()));
        assert_eq!(next_start.gate_reason().as_deref(), Some("boom"));
        let retry = next_start
            .probe_once(deadline, counted(runs.clone(), Ok(())))
            .await;
        assert!(!retry.ran);
        assert_eq!(next_start.gate_reason().as_deref(), Some("boom"));
        assert_eq!(runs.load(SeqCst), 2);
    }

    /// A probe file in the old format (what an earlier build wrote, or a forgery) is never
    /// read: until this start's probe passes, code mode stays gated.
    #[tokio::test]
    async fn a_forged_probe_file_does_not_open_the_gate() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(LEGACY_PROBE_CACHE_FILE),
            format!(
                r#"{{"version":1,"sandbox":"{}","helperSha256":"x","osBuild":"y"}}"#,
                sandbox_tag()
            ),
        )
        .unwrap();
        let state = std::sync::Arc::new(SandboxProbeState::new());
        state.mark_pending();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn({
            let state = state.clone();
            async move {
                state
                    .probe_once(Duration::from_secs(3600), move || async move {
                        let _ = started_tx.send(());
                        let _ = release_rx.await;
                        Ok(())
                    })
                    .await
            }
        });
        started_rx.await.unwrap();
        assert_eq!(state.gate_reason().as_deref(), Some(PROBE_PENDING_REASON));
        release_tx.send(()).unwrap();
        assert!(task.await.unwrap().ran);
        assert_eq!(state.gate_reason(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn probe_says_pending_while_running_and_times_out_at_the_deadline() {
        let state = std::sync::Arc::new(SandboxProbeState::new());
        assert_eq!(state.gate_reason().as_deref(), unverified());
        state.mark_pending();
        assert_eq!(state.gate_reason().as_deref(), Some(PROBE_PENDING_REASON));

        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn({
            let state = state.clone();
            async move {
                state
                    .probe_once(Duration::from_secs(60), move || async move {
                        let _ = started_tx.send(());
                        std::future::pending::<Result<(), String>>().await
                    })
                    .await
            }
        });
        // The probe proves it started before the test looks at the pending state.
        started_rx.await.unwrap();
        assert!(state.is_pending());
        assert_eq!(state.gate_reason().as_deref(), Some(PROBE_PENDING_REASON));
        let waiter = tokio::spawn({
            let state = state.clone();
            async move { state.wait_settled().await }
        });

        // Paused time advances to the deadline once nothing else can run.
        let run = task.await.unwrap();
        assert!(run.ran);
        assert_eq!(
            run.outcome,
            SandboxProbeOutcome::Failed(PROBE_TIMED_OUT_REASON.to_owned())
        );
        waiter.await.unwrap();
        assert!(!state.is_pending());
        assert_eq!(state.gate_reason().as_deref(), Some(PROBE_TIMED_OUT_REASON));
    }

    /// A probe step that blocks its thread (a stuck file system or registry call) still ends in
    /// the timed-out reason at the deadline, never pending forever.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_probe_step_blocking_its_thread_still_times_out() {
        let state = std::sync::Arc::new(SandboxProbeState::new());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let probe_task = tokio::spawn({
            let state = state.clone();
            async move {
                state
                    .probe_once(Duration::from_millis(300), move || async move {
                        let _ = started_tx.send(());
                        // Blocks this worker thread outright (no await point) until released.
                        let _ = release_rx.recv();
                        Ok(())
                    })
                    .await
            }
        });
        // Prove the blocking step actually started BEFORE checking the deadline outcome.
        tokio::time::timeout(Duration::from_secs(10), started_rx)
            .await
            .expect("the blocking step started in time")
            .expect("started sender not dropped");
        let run = tokio::time::timeout(Duration::from_secs(60), probe_task)
            .await
            .expect("the deadline ends the probe even though its step blocks a thread")
            .expect("probe task did not panic");
        release_tx.send(()).ok();
        assert_eq!(
            run.outcome,
            SandboxProbeOutcome::Failed(PROBE_TIMED_OUT_REASON.to_owned())
        );
        assert!(!state.is_pending());
        assert_eq!(state.gate_reason().as_deref(), Some(PROBE_TIMED_OUT_REASON));
    }

    #[tokio::test]
    async fn a_dropped_probe_stops_saying_pending() {
        struct DropSignal(Option<tokio::sync::oneshot::Sender<()>>);
        impl Drop for DropSignal {
            fn drop(&mut self) {
                if let Some(tx) = self.0.take() {
                    let _ = tx.send(());
                }
            }
        }

        let state = std::sync::Arc::new(SandboxProbeState::new());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let (aborted_tx, aborted_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn({
            let state = state.clone();
            async move {
                state
                    .probe_once(Duration::from_secs(3600), move || async move {
                        let _drop_signal = DropSignal(Some(aborted_tx));
                        let _ = started_tx.send(());
                        std::future::pending::<Result<(), String>>().await
                    })
                    .await
            }
        });
        started_rx.await.unwrap();
        assert_eq!(state.gate_reason().as_deref(), Some(PROBE_PENDING_REASON));
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        // Cancelling the caller must abort the spawned probe task rather than leaving it detached.
        tokio::time::timeout(Duration::from_secs(2), aborted_rx)
            .await
            .expect("spawned probe task must be aborted on caller cancel")
            .expect("drop signal fires");
        state.wait_settled().await;
        assert_eq!(state.gate_reason().as_deref(), unverified());
    }

    fn unverified() -> Option<&'static str> {
        if cfg!(windows) {
            Some("windows_sandbox_probe_unverified")
        } else {
            None
        }
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn windows_first_run_probe_passes_with_the_built_helper() {
        let helper = crate::screen::test_support::ensure_helper();
        let state = SandboxProbeState::new();
        let result = platform::start_time_probe(&state, &helper, FIRST_RUN_PROBE_DEADLINE).await;
        assert_eq!(result, Ok(()));
        assert_eq!(state.gate_reason(), None);
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn windows_first_run_probe_fails_closed_for_a_broken_helper() {
        let dir = tempfile::tempdir().unwrap();
        let helper = dir.path().join("goat2-screen-cell.exe");
        std::fs::write(&helper, b"this is not a program").unwrap();
        let state = SandboxProbeState::new();
        let err = platform::run_first_run_probe(&state, &helper, FIRST_RUN_PROBE_DEADLINE)
            .await
            .unwrap_err();
        assert!(
            err.starts_with("sandbox_spawn_failed") || err.starts_with("cell_binary_ace_failed"),
            "{err}"
        );
        assert_eq!(state.gate_reason().as_deref(), Some(err.as_str()));
    }
}
