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
pub mod platform;

#[cfg(test)]
mod tests;
