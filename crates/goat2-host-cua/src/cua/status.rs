//! The answer to `computer_use_permissions` (C5-38): Settings > Permissions asks the host
//! whether computer use can run, and the host asks the driver every time (a read, never cached:
//! a grant turned on in System Settings shows on the next check).
//!
//! The host starts a short-lived driver whose capability manifest allows `check_permissions` and
//! nothing else, in its own private state dir (the computer use engine's driver keeps its own),
//! asks it, and stops it. The answer is the same judgement computer use itself makes
//! ([PermissionStatus::not_ready]): grants count only when the driver runs inside a verified
//! GOAT app's responsibility chain ([HostTcc]); otherwise the state is `identity_unverified` and
//! both grants read `unknown` (what the driver saw belongs to another process). Pane URLs and
//! titles target the macOS Privacy & Security System Settings panes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use goat2_contracts::{
    ComputerUseGrant, ComputerUsePane, ComputerUsePanes, ComputerUsePermissions,
    ComputerUsePlatform, ComputerUseReadiness,
};
use serde_json::json;

use super::driver::HelperApp;
use super::permissions::{
    ExeIdentity, exe_identity_matches, grant_steps_for_os, read_path_dev_ino,
};
use super::{CuaDriver, DriverLaunch, HostTcc, Permission, PermissionStatus, manifest};

mod answer;
#[allow(unused_imports, reason = "the parent re-exports what answer defines")]
pub use answer::*;

mod bounded;
#[cfg(all(test, windows))]
mod restart_tests;
use bounded::{Bounded, Deadlines, ProbeSlot};

#[cfg(test)]
mod tests;

/// The whole check (driver start, `check_permissions`, stop) gives up after this and answers
/// `driver_unavailable`; the driver is killed when its future is dropped.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// The Settings answer waits this long for the check (driver start and its `check_permissions`
/// answer, which through the helper includes the Accessibility and Screen Recording reads), then
/// answers that the check is still running ([Probe::Pending]) while it goes on.
pub const PROBE_SOFT_DEADLINE: Duration = Duration::from_secs(8);

/// The check's own [PROBE_TIMEOUT] plus time to stop its driver: past this it answers timed out.
const PROBE_HARD_DEADLINE: Duration = Duration::from_secs(PROBE_TIMEOUT.as_secs() + 5);

/// A check that answered after every caller stopped waiting is the next check's answer for this
/// long; older, the next check reads again.
const LATE_RESULT_TTL: Duration = Duration::from_secs(30);

const PROBE_DEADLINES: Deadlines = Deadlines {
    soft: PROBE_SOFT_DEADLINE,
    hard: PROBE_HARD_DEADLINE,
    late_result_ttl: LATE_RESULT_TTL,
};

/// The host's own Automation check (direct mode on macOS) is one OS call that normally answers at
/// once; it can block while the target app is busy and cannot be cancelled.
const AUTOMATION_DEADLINES: Deadlines = Deadlines {
    soft: Duration::from_secs(2),
    hard: Duration::from_secs(10),
    late_result_ttl: LATE_RESULT_TTL,
};

/// The driver's state dir under the host's data dir, apart from the engine's.
pub const PROBE_DIR: &str = "cua-permissions";

/// The tools the probe's manifest allows.
const PROBE_TOOLS: &[&str] = &["check_permissions"];

/// True where this host answers `computer_use_permissions` (`host_status.computerUsePermissions`):
/// macOS, Windows, and Linux (every OS where GOAT ships a pinned `cua-driver`).
pub fn serves() -> bool {
    serves_for_os(std::env::consts::OS)
}

/// Pure OS dispatch check for [serves] (testable across macOS, Windows, and Linux).
pub fn serves_for_os(os: &str) -> bool {
    matches!(os, "macos" | "windows" | "linux")
}

/// What asking the driver gave.
#[allow(clippy::large_enum_variant)] // Answered carries PermissionStatus; keep flat Probe API.
#[derive(Debug, Clone)]
pub enum Probe {
    /// No driver is configured on this host ([super::driver::DRIVER_ENV] unset).
    NoDriver,
    /// A configured helper failed to start, timed out, closed early, or failed its greeting/probe.
    /// Kept strictly distinct from missing OS permissions so users are never asked to re-grant
    /// already-granted permissions when the helper itself did not answer.
    HelperUnreachable(String),
    /// The direct driver did not start, did not answer in time, or answered something unreadable.
    Failed,
    /// The check is still running after the caller's soft deadline: nothing was read yet, so
    /// every grant reads `unknown`. `through_helper` says which process is being waited on.
    Pending {
        reason: String,
        through_helper: bool,
    },
    /// The driver's `check_permissions` answer.
    Answered(PermissionStatus),
}

/// Extra helper, toggle, and cross-OS preflight metadata reported alongside live grants in
/// `ComputerUsePermissions`.
#[derive(Debug, Clone, Default)]
pub struct StatusMeta {
    pub enabled: Option<bool>,
    pub helper: Option<HelperApp>,
    pub host_app_path: Option<PathBuf>,
    pub diagnostic_reason: Option<String>,
    pub platform_preflight: Option<super::permissions::PlatformPreflightDiagnostics>,
    /// True when Windows reports a secure desktop / lock screen / UAC prompt (`WL-108`).
    pub secure_desktop: bool,
    /// Why no driver resolved, when none did ([super::driver_setup::DriverMissingCause]): a
    /// `NotInstalled` host can install the pinned driver itself, so it never reads as a build
    /// without computer use.
    pub driver_missing: Option<super::driver_setup::DriverMissingCause>,
}

/// The probe driver configured for a host whose data dir is `data_dir` (None: no driver).
pub fn launch_for(data_dir: &Path) -> Option<DriverLaunch> {
    DriverLaunch::for_host(data_dir.join(PROBE_DIR))
}

/// Full async helper resolution for a permissions probe (GOAT 2 managed atomic helper install ->
/// bundled GOAT 2 helper, with zero legacy fallback).
pub async fn resolve_launch_for(
    data_dir: &Path,
    busy: bool,
) -> (Option<DriverLaunch>, Option<String>) {
    DriverLaunch::resolve_for_host(data_dir, data_dir.join(PROBE_DIR), busy).await
}

/// Ask the driver (`launch`, see [launch_for]) and the host's own identity, then answer. At most
/// one check runs per driver launch ([ProbeSlot]), so a burst of requests never starts a burst of
/// drivers.
pub async fn read(launch: Option<DriverLaunch>) -> ComputerUsePermissions {
    read_with_meta(launch, true, None).await
}

/// How long a caller waits for the permission check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeWait {
    /// Not at all: takes an answer already there (a late result), else starts or joins the
    /// check and answers that it is still running ([Probe::Pending]). The availability beside a
    /// finished `screen.run` cell and in Settings.
    Peek,
    /// Up to [PROBE_SOFT_DEADLINE], then answer that the check is still running (Settings).
    Soft,
    /// Until the check answers or reaches its hard deadline (computer use readiness). Never takes
    /// a late result: the answer is read after the caller asked ([ProbeSlot::run_fresh]).
    Full,
}

/// Live permissions answer paired with the probed Input Monitoring status (when attributed) and
/// Windows secure-desktop flag, so callers like `CuaAppEngine::readiness` reuse the single probe
/// without spawning a second helper.
#[derive(Debug, Clone)]
pub struct StatusProbeResult {
    pub permissions: ComputerUsePermissions,
    pub input_monitoring: Option<bool>,
    /// True when Windows reported a lock screen or UAC secure desktop (`WL-105` / `WL-108`).
    pub secure_desktop: bool,
    /// Typed code of the platform preflight's first blocking issue, when it has one
    /// ([super::permissions::PlatformPreflightDiagnostics::blocking_code]).
    pub preflight_block: Option<&'static str>,
    /// True when the check was still running at the caller's soft deadline ([Probe::Pending]):
    /// nothing was read, so callers keep what they knew instead of treating it as an answer.
    pub check_pending: bool,
}

/// Like [read], attaching the persisted `computerUseEnabled` toggle and helper discovery metadata
/// (`helperSource`, `helperPath`, `showInFinderPath`, `needsRestart`, `diagnosticReason`).
pub async fn read_with_meta(
    launch: Option<DriverLaunch>,
    enabled: bool,
    diagnostic_reason: Option<String>,
) -> ComputerUsePermissions {
    read_with_meta_and_input_monitoring(launch, enabled, diagnostic_reason)
        .await
        .permissions
}

/// Like [read_with_meta], also returning the attributed `input_monitoring` grant status read by
/// the same probe. Waits for the whole check ([ProbeWait::Full]).
pub async fn read_with_meta_and_input_monitoring(
    launch: Option<DriverLaunch>,
    enabled: bool,
    diagnostic_reason: Option<String>,
) -> StatusProbeResult {
    read_waiting(launch, enabled, diagnostic_reason, ProbeWait::Full).await
}

/// Like [read_with_meta_and_input_monitoring], but waits at most [PROBE_SOFT_DEADLINE] for the
/// check: the Settings answer never blocks on a stuck permission read.
pub async fn read_for_settings(
    launch: Option<DriverLaunch>,
    enabled: bool,
    diagnostic_reason: Option<String>,
) -> StatusProbeResult {
    read_waiting(launch, enabled, diagnostic_reason, ProbeWait::Soft).await
}

fn completed_preflight(
    os: &str,
    result: Result<
        Option<super::permissions::PlatformPreflightDiagnostics>,
        tokio::task::JoinError,
    >,
) -> Option<super::permissions::PlatformPreflightDiagnostics> {
    match result {
        Ok(diag) => diag,
        // A failed task leaves the Windows session and elevation checks unverified.
        Err(_) if os == "windows" => {
            let code = "windows_preflight_failed";
            Some(super::permissions::PlatformPreflightDiagnostics {
                blocking_issues: vec!["Windows desktop preflight did not finish.".into()],
                blocking_code: Some(code),
                next_step: super::permissions::windows_preflight_next_step(code).map(str::to_owned),
                ..Default::default()
            })
        }
        Err(_) => None,
    }
}

/// The check for `launch`, waited on as `wait` says.
pub async fn read_waiting(
    launch: Option<DriverLaunch>,
    enabled: bool,
    diagnostic_reason: Option<String>,
    wait: ProbeWait,
) -> StatusProbeResult {
    let host = host_tcc().await;
    let helper = launch.as_ref().and_then(|l| l.helper.clone());
    let driver_exe = launch.as_ref().map(|l| l.executable.clone());
    let host_app_path = std::env::current_exe()
        .ok()
        .and_then(|exe| super::driver::enclosing_bundle(&exe));
    #[cfg(target_os = "linux")]
    let desktop = match super::driver::LinuxDesktop::current() {
        Some(d) => Some(d),
        None if launch.is_some() => {
            tokio::task::spawn_blocking(super::permissions::probe_linux_session_gate)
                .await
                .ok()
                .and_then(Result::ok)
        }
        None => None,
    };
    let probe = match launch {
        None => Probe::NoDriver,
        Some(launch) => {
            let slot = launch_slot(&launch);
            let through_helper = launch.helper.is_some();
            // ProbeSlot spawns its owner in a new task. Bind the launch and any
            // joining caller to their own snapshot for comparison on delivery.
            #[cfg(target_os = "linux")]
            let owner = desktop.clone();
            let check = driver_check(&slot, wait, through_helper, move || async move {
                #[cfg(target_os = "linux")]
                {
                    let answer = match &owner {
                        Some(d) => d.clone().scope(Box::pin(probe(&launch))).await,
                        None => probe(&launch).await,
                    };
                    LaunchProbe {
                        answer,
                        desktop: owner,
                    }
                }
                #[cfg(not(target_os = "linux"))]
                probe(&launch).await
            });
            #[cfg(target_os = "linux")]
            match &desktop {
                Some(d) => d.clone().scope(Box::pin(check)).await,
                None => check.await,
            }
            #[cfg(not(target_os = "linux"))]
            check.await
        }
    };
    let driver_missing = matches!(probe, Probe::NoDriver)
        .then(|| super::driver_setup::DriverMissingCause::for_this_host(true));
    let input_monitoring = probed_input_monitoring(&probe, &host);
    let check_pending = matches!(probe, Probe::Pending { .. });
    let answered_status = match &probe {
        Probe::Answered(status) => Some(status.clone()),
        _ => None,
    };
    let platform_preflight = tokio::task::spawn_blocking(move || {
        let preflight = || {
            super::permissions::probe_platform_preflight_with_status(
                driver_exe.as_deref(),
                answered_status.as_ref(),
            )
        };
        #[cfg(not(target_os = "linux"))]
        let diag = preflight();
        #[cfg(target_os = "linux")]
        let diag = match desktop {
            Some(d) => super::permissions::linux_preflight_for_session(
                &d.env,
                driver_exe.as_deref(),
                answered_status.as_ref().and_then(|s| s.source.as_ref()),
                answered_status.as_ref().and_then(|s| s.linux.as_deref()),
            ),
            None => preflight(),
        };
        (!diag.is_empty() || diag.secure_desktop || diag.linux_session.is_some()).then_some(diag)
    })
    .await;
    let platform_preflight = completed_preflight(std::env::consts::OS, platform_preflight);
    let secure_desktop = platform_preflight
        .as_ref()
        .is_some_and(|diag| diag.secure_desktop);
    let preflight_block = platform_preflight
        .as_ref()
        .filter(|diag| diag.has_blocking())
        .and_then(|diag| diag.blocking_code);
    let meta = StatusMeta {
        enabled: Some(enabled),
        helper,
        host_app_path,
        diagnostic_reason,
        platform_preflight,
        secure_desktop,
        driver_missing,
    };
    StatusProbeResult {
        permissions: answer_with_meta(&probe, &host, now_ms(), &meta),
        input_monitoring,
        secure_desktop,
        preflight_block,
        check_pending,
    }
}

#[cfg(not(target_os = "linux"))]
type LaunchProbe = Probe;

#[cfg(target_os = "linux")]
#[derive(Clone)]
struct LaunchProbe {
    answer: Probe,
    desktop: Option<std::sync::Arc<super::driver::LinuxDesktop>>,
}

#[cfg(target_os = "linux")]
impl From<LaunchProbe> for Probe {
    fn from(result: LaunchProbe) -> Self {
        // Never transfer an answer across a display restart, including a join while
        // the previous probe driver is shutting down or a late Settings answer.
        if let Some(expected) = super::driver::LinuxDesktop::current()
            && result.desktop.as_ref() != Some(&expected)
        {
            return Probe::Failed;
        }
        if result
            .desktop
            .is_some_and(|desktop| !desktop.still_current())
        {
            return Probe::Failed;
        }
        result.answer
    }
}

/// The check slots by driver launch (executable, state dir).
type LaunchSlots = HashMap<(PathBuf, PathBuf), ProbeSlot<LaunchProbe>>;

/// Test seam: occupies `launch`'s check slot with a check that has started (proved before this
/// returns, with no clock advanced) and answers only when the returned sender fires. Keep the
/// sender to hold the check stuck.
#[cfg(all(test, target_os = "macos"))]
pub(crate) async fn hold_driver_check(launch: &DriverLaunch) -> tokio::sync::oneshot::Sender<()> {
    let slot = launch_slot(launch);
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let first = bounded_driver_probe(
        &slot,
        PROBE_DEADLINES,
        Duration::ZERO,
        launch.helper.is_some(),
        move || async move {
            let _ = started_tx.send(());
            let _ = release_rx.await;
            Probe::Failed
        },
    )
    .await;
    assert!(matches!(first, Probe::Pending { .. }), "{first:?}");
    started_rx.await.expect("the held check started");
    release_tx
}

/// Test seam: returns once `launch`'s running check (if any) has returned and recorded its
/// answer, without moving the clock.
#[cfg(all(test, target_os = "macos"))]
pub(crate) async fn settle_driver_check(launch: &DriverLaunch) {
    launch_slot(launch).settled().await;
}

/// The one check slot per driver launch (its executable and state dir): checks on the same
/// launch share one driver, and a check never starts a driver on a state dir another check's
/// driver still uses.
fn launch_slot(launch: &DriverLaunch) -> ProbeSlot<LaunchProbe> {
    static SLOTS: LazyLock<Mutex<LaunchSlots>> = LazyLock::new(Default::default);
    SLOTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry((launch.executable.clone(), launch.state_dir.clone()))
        .or_default()
        .clone()
}

/// Runs (or joins) the driver check in `slot`, waiting on it as `wait` says. Only
/// [ProbeWait::Peek] and [ProbeWait::Soft] (status answers) take a late result.
async fn driver_check<F, Fut, T>(
    slot: &ProbeSlot<T>,
    wait: ProbeWait,
    through_helper: bool,
    start: F,
) -> Probe
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = T> + Send + 'static,
    T: Clone + Send + Sync + Into<Probe> + 'static,
{
    let answer = match wait {
        ProbeWait::Peek => slot.run(PROBE_DEADLINES, Duration::ZERO, start).await,
        ProbeWait::Soft => slot.run(PROBE_DEADLINES, PROBE_DEADLINES.soft, start).await,
        ProbeWait::Full => {
            slot.run_fresh(PROBE_DEADLINES, PROBE_DEADLINES.hard, start)
                .await
        }
    };
    typed_probe(answer, PROBE_DEADLINES, through_helper)
}

/// Runs (or joins) the check in `slot` with an explicit wait (tests and the hold seam; the host
/// goes through [driver_check]) and turns a check that has not answered into a typed [Probe]:
/// [Probe::Pending] before the hard deadline, a failed check past it. Neither reads as a grant.
#[cfg(test)]
async fn bounded_driver_probe<F, Fut>(
    slot: &ProbeSlot<LaunchProbe>,
    deadlines: Deadlines,
    wait: Duration,
    through_helper: bool,
    start: F,
) -> Probe
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Probe> + Send + 'static,
{
    #[cfg(target_os = "linux")]
    let start = move || {
        let work = start();
        async move {
            LaunchProbe {
                answer: work.await,
                desktop: None,
            }
        }
    };
    typed_probe(
        slot.run(deadlines, wait, start).await,
        deadlines,
        through_helper,
    )
}

/// A slot answer as a [Probe] (see [bounded_driver_probe]).
fn typed_probe(
    answer: Bounded<impl Into<Probe>>,
    deadlines: Deadlines,
    through_helper: bool,
) -> Probe {
    match answer {
        Bounded::Ready(probe) => probe.into(),
        Bounded::Pending { waited } => {
            tracing::info!(target: "goat2_host::cua::status", "permissions check: still running after {}s", waited.as_secs());
            Probe::Pending {
                reason: format!("permission check still running after {}s", waited.as_secs()),
                through_helper,
            }
        }
        Bounded::TimedOut { after } => {
            tracing::warn!(target: "goat2_host::cua::status", "permissions check: no answer after {}s", after.as_secs());
            if through_helper {
                Probe::HelperUnreachable(format!(
                    "permission check did not answer within {}s",
                    deadlines.hard.as_secs()
                ))
            } else {
                Probe::Failed
            }
        }
    }
}

/// The Input Monitoring permission a probe proves for the process that would catch a physical
/// Esc. Through a helper that is the helper's own hello (a `CGPreflightListenEventAccess`
/// preflight); otherwise the driver's answer, when it is attributed to this host. A permission is
/// no running tap: through a helper only its overlay channel's `escapeTap` frame says the tap runs
/// (`CuaAppEngine::helper_escape_tap_reporter`), and the engine takes this value as permission.
fn probed_input_monitoring(probe: &Probe, host: &HostTcc) -> Option<bool> {
    if let Probe::Answered(status) = probe
        && let Some(said) = status.helper.as_ref().and_then(|h| h.input_monitoring)
    {
        return Some(said);
    }
    match probe {
        Probe::Answered(status)
            if *host == HostTcc::NotApplicable || status.host_attributed(host) =>
        {
            status.input_monitoring
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
struct CachedHostTcc {
    tcc: HostTcc,
    exe_identity: Option<ExeIdentity>,
}

/// Non-sticky cache for [HostTcc]: caches only verified positive `HostTcc::Responsible { bundle_id: Some(_), .. }`
/// (or `HostTcc::NotApplicable`) and cheaply re-checks `symlink_metadata` `(dev, ino)` on the cached executable
/// path so BOTH bundle unlinking (`ENOENT`) and atomic in-place bundle replacement (`renameatx_np` at the same
/// pathname with a new inode) invalidate the cache immediately instead of staying stale.
/// `HostTcc::UnlinkedBundle` and `HostTcc::Unknown` are NEVER permanently cached.
#[derive(Default)]
pub(crate) struct HostTccCache {
    slot: tokio::sync::RwLock<Option<CachedHostTcc>>,
}

impl HostTccCache {
    pub(crate) const fn new() -> Self {
        Self {
            slot: tokio::sync::RwLock::const_new(None),
        }
    }

    pub(crate) async fn get_or_probe<F, P>(&self, probe: F, read_dev_ino: P) -> HostTcc
    where
        F: FnOnce() -> (HostTcc, Option<ExeIdentity>) + Send + 'static,
        P: Fn(&std::path::Path) -> Option<(u64, u64)>,
    {
        let cached = { self.slot.read().await.clone() };
        if let Some(cached) = cached {
            let still_valid = match &cached.exe_identity {
                Some(id) => exe_identity_matches(id, read_dev_ino(&id.path)),
                None => true,
            };
            if still_valid {
                return cached.tcc;
            }
            // Executable vanished or was atomically swapped (new dev/ino) after boot: invalidate and re-probe.
            *self.slot.write().await = None;
        }
        let (tcc, exe_identity) = tokio::task::spawn_blocking(probe)
            .await
            .unwrap_or((HostTcc::Unknown, None));
        let should_cache = matches!(
            &tcc,
            HostTcc::NotApplicable
                | HostTcc::Responsible {
                    bundle_id: Some(_),
                    ..
                }
        );
        if should_cache {
            *self.slot.write().await = Some(CachedHostTcc {
                tcc: tcc.clone(),
                exe_identity,
            });
        }
        tcc
    }
}

/// The host's responsible process and its verified bundle id (codesign and plutil run off the
/// async workers; negative/unlinked results are never pinned permanently).
pub(super) async fn host_tcc() -> HostTcc {
    static HOST: HostTccCache = HostTccCache::new();
    HOST.get_or_probe(HostTcc::current_with_path, read_path_dev_ino)
        .await
}

/// True only when host-side macOS Automation TCC probing is valid: macOS direct mode without a
/// signed helper (`DF-702`: when `launch.helper.is_some()`, Automation TCC belongs to the signed
/// helper bundle, never to `goat2-host`).
pub(crate) fn should_probe_host_automation_tcc(
    has_helper: bool,
    has_automation: bool,
    os: &str,
) -> bool {
    os == "macos" && !has_helper && !has_automation
}

async fn finalize_probe_status(
    status: PermissionStatus,
    helper: Option<super::driver::HelperHello>,
    has_helper: bool,
    os: &str,
    automation_probe: impl FnOnce() -> super::permissions::AutomationDiagnostics + Send + 'static,
) -> PermissionStatus {
    static AUTOMATION: LazyLock<ProbeSlot<super::permissions::AutomationDiagnostics>> =
        LazyLock::new(ProbeSlot::new);
    finalize_probe_status_in(
        &AUTOMATION,
        AUTOMATION_DEADLINES,
        status,
        helper,
        has_helper,
        os,
        automation_probe,
    )
    .await
}

/// Reconciles child `cua-driver` `check_permissions` false negatives on macOS with the
/// disclaimed helper bundle's own preflight reported in its `hello` greeting (`#5637`).
///
/// Only applies when the driver's `source` proves it ran as an embedded child of this exact
/// accepted GOAT helper bundle (`responsible_pid == helper.pid`, `responsible_pid != pid`,
/// `responsible_bundle_id` agrees when present). Host attribution (`host_attributed`) is still
/// enforced independently before any grant is treated as valid.
fn reconcile_helper_grants(status: &mut PermissionStatus) {
    let Some(helper) = status.helper.as_ref() else {
        return;
    };
    if helper.pid == 0 || !super::driver::HELPER_BUNDLE_IDS.contains(&helper.bundle_id.as_str()) {
        return;
    }
    let attributed_to_helper = status.source_attributed_to(helper.pid, &helper.bundle_id);
    if !attributed_to_helper
        || !status.screen_recording
        || helper.screen_recording != Some(status.screen_recording)
        || helper.accessibility != Some(status.accessibility)
    {
        // Never log the source object, executable paths or arbitrary strings from the driver.
        let source = status.source.as_ref().unwrap_or(&serde_json::Value::Null);
        let responsible_bundle_id = match source.get("responsible_bundle_id") {
            None | Some(serde_json::Value::Null) => "absent",
            Some(serde_json::Value::String(id))
                if super::driver::HELPER_BUNDLE_IDS.contains(&id.as_str())
                    || super::permissions::GOAT_APP_BUNDLE_IDS.contains(&id.as_str()) =>
            {
                id
            }
            _ => "other",
        };
        let attribution = match source
            .get("attribution")
            .and_then(serde_json::Value::as_str)
        {
            Some("host") => "host",
            Some(_) => "other",
            None => "absent",
        };
        tracing::info!(
            target: "goat2_host::cua::status",
            bundle_id = %helper.bundle_id, helper_pid = helper.pid,
            driver_pid = ?source["pid"].as_u64(),
            responsible_pid = ?source["responsible_pid"].as_u64(),
            embedded = ?source["embedded"].as_bool(),
            responsible_bundle_id, attribution, attributed_to_helper,
            helper_accessibility = ?helper.accessibility,
            helper_screen_recording = ?helper.screen_recording,
            driver_accessibility = ?status.accessibility_grant,
            driver_screen_recording = ?status.screen_recording_grant,
            "helper and driver permission preflights before reconciliation"
        );
    }
    if !attributed_to_helper {
        return;
    }
    if !status.accessibility && helper.accessibility == Some(true) {
        tracing::info!(
            target: "goat2_host::cua::status",
            bundle_id = %helper.bundle_id,
            "reconciled false-negative driver accessibility=false using disclaimed helper preflight=true"
        );
        status.accessibility = true;
        status.accessibility_grant = Some(true);
    }
    if !status.screen_recording && helper.screen_recording == Some(true) {
        tracing::info!(
            target: "goat2_host::cua::status",
            bundle_id = %helper.bundle_id,
            "reconciled false-negative driver screen_recording=false using disclaimed helper preflight=true"
        );
        status.screen_recording = true;
        status.screen_recording_grant = Some(true);
    }
}

/// [finalize_probe_status] on a given Automation check slot: the check answers within the soft
/// deadline or reads as pending (past the hard deadline: timed out), never as granted.
async fn finalize_probe_status_in(
    slot: &ProbeSlot<super::permissions::AutomationDiagnostics>,
    deadlines: Deadlines,
    mut status: PermissionStatus,
    helper: Option<super::driver::HelperHello>,
    has_helper: bool,
    os: &str,
    automation_probe: impl FnOnce() -> super::permissions::AutomationDiagnostics + Send + 'static,
) -> PermissionStatus {
    status.helper = helper;
    if os == "macos" {
        reconcile_helper_grants(&mut status);
    }
    if should_probe_host_automation_tcc(has_helper, status.automation.is_some(), os) {
        use super::permissions::AutomationDiagnostics;
        let answer = slot
            .run(deadlines, deadlines.soft, move || async move {
                tokio::task::spawn_blocking(automation_probe)
                    .await
                    .unwrap_or_default()
            })
            .await;
        status.automation = Some(match answer {
            Bounded::Ready(diagnostics) => diagnostics,
            Bounded::Pending { waited } => AutomationDiagnostics::pending(waited),
            Bounded::TimedOut { after } => {
                tracing::warn!(target: "goat2_host::cua::status", "automation check: no answer after {}s", after.as_secs());
                AutomationDiagnostics::timed_out(after)
            }
        });
    }
    // DF-704: Never spawn a redundant 2nd `probe_grants` helper process here; when running
    // without a helper on macOS, read Input Monitoring in-process with zero spawns.
    if status.input_monitoring.is_none() && !has_helper && os == "macos" {
        status.input_monitoring = Some(super::permissions::input_monitoring_granted());
    }
    status
}

async fn probe(launch: &DriverLaunch) -> Probe {
    let text = manifest::capability_manifest(&[], Some(PROBE_TOOLS));
    let deadline = tokio::time::Instant::now() + PROBE_TIMEOUT;
    let has_helper = launch.helper.is_some();
    let fail_probe = |reason: String| {
        if has_helper {
            Probe::HelperUnreachable(reason)
        } else {
            Probe::Failed
        }
    };
    let late = || {
        tracing::warn!(target: "goat2_host::cua::status", "permissions check: no answer within {}s", PROBE_TIMEOUT.as_secs());
        fail_probe(format!(
            "helper did not answer within {}s",
            PROBE_TIMEOUT.as_secs()
        ))
    };
    let driver = match tokio::time::timeout_at(deadline, CuaDriver::start(launch, &text)).await {
        Ok(Ok(driver)) => driver,
        Ok(Err(error)) => {
            tracing::warn!(target: "goat2_host::cua::status", "permissions check: {error}");
            return fail_probe(error.to_string());
        }
        Err(_) => return late(),
    };
    let helper = driver.helper().cloned();
    let reply =
        tokio::time::timeout_at(deadline, driver.call_raw("check_permissions", json!({}))).await;
    // Stopped here, inside the slot's running check, also after a late answer, so the next check
    // never starts a driver on this state dir while this one is still shutting down.
    driver.shutdown().await;
    let Ok(reply) = reply else {
        return late();
    };
    match reply.map(|r| r.structured) {
        Ok(Some(value)) => match serde_json::from_value::<PermissionStatus>(value) {
            Ok(status) => {
                #[cfg(target_os = "macos")]
                let finalized =
                    finalize_probe_status(status, helper, has_helper, std::env::consts::OS, || {
                        super::permissions::AutomationDiagnostics::from_targets(vec![
                            super::permissions::AutomationTargetStatus {
                                bundle_id: "com.apple.systemevents".into(),
                                status: super::permissions::probe_automation_tcc(
                                    "com.apple.systemevents",
                                ),
                            },
                        ])
                    })
                    .await;
                #[cfg(not(target_os = "macos"))]
                let finalized = finalize_probe_status(
                    status,
                    helper,
                    has_helper,
                    std::env::consts::OS,
                    super::permissions::AutomationDiagnostics::default,
                )
                .await;
                Probe::Answered(finalized)
            }
            Err(error) => {
                tracing::warn!(target: "goat2_host::cua::status", "permissions check: unreadable answer: {error}");
                fail_probe(format!("unreadable permissions answer: {error}"))
            }
        },
        Ok(None) => {
            tracing::warn!(target: "goat2_host::cua::status", "permissions check: no structured answer");
            fail_probe("helper returned no structured permissions answer".into())
        }
        Err(error) => {
            tracing::warn!(target: "goat2_host::cua::status", "permissions check: {error}");
            fail_probe(error.to_string())
        }
    }
}

/// The app a person grants: the Dev and Nightly builds have their own names and grants.
pub fn app_name(host: &HostTcc) -> &'static str {
    match host {
        HostTcc::Responsible {
            bundle_id: Some(id),
            ..
        } if id == "si.goat.goat2.dev" => "GOAT 2 (Dev)",
        HostTcc::Responsible {
            bundle_id: Some(id),
            ..
        } if id == "si.goat.goat2.nightly" => "GOAT 2 (Nightly)",
        _ => "GOAT 2",
    }
}

/// Sanitizes a single-line string for wire contract compliance (strips control chars / line
/// breaks, trims, bounds length). Returns None when empty.
fn clean_wire_line(raw: &str, max_chars: usize) -> Option<String> {
    let cleaned: String = raw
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
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(max_chars).collect())
}

fn platform_for_os(os: &str) -> ComputerUsePlatform {
    match os {
        "windows" => ComputerUsePlatform::Windows,
        "linux" => ComputerUsePlatform::Linux,
        _ => ComputerUsePlatform::Macos,
    }
}

/// Platform-appropriate system settings panes (`WL-303`): macOS emits Privacy & Security System
/// Settings deep links; Windows emits `ms-settings:` URIs; Linux emits neutral non-macOS panes
/// satisfying the wire contract without ever leaking `x-apple.systempreferences:`.
pub fn panes() -> ComputerUsePanes {
    panes_for_os(std::env::consts::OS)
}

/// Pure OS-dispatch version of [panes] for cross-OS verification (`WL-303`).
pub fn panes_for_os(os: &str) -> ComputerUsePanes {
    match os {
        "macos" => {
            let control = crate::cua::permissions::MacosTccPaneKind::current();
            let pane = |permission: Permission| {
                ComputerUsePane {
                url: match permission {
                    Permission::Accessibility => control.settings_url(),
                    Permission::ScreenRecording => {
                        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
                    }
                }
                .into(),
                name: match permission {
                    Permission::Accessibility => control.display_name(),
                    Permission::ScreenRecording => "Screen Recording",
                }
                .into(),
            }
            };
            ComputerUsePanes {
                accessibility: pane(Permission::Accessibility),
                screen_recording: pane(Permission::ScreenRecording),
            }
        }
        "windows" => ComputerUsePanes {
            accessibility: ComputerUsePane {
                url: "ms-settings:easeofaccess".into(),
                name: "Accessibility".into(),
            },
            screen_recording: ComputerUsePane {
                url: "ms-settings:privacy".into(),
                name: "Privacy & security".into(),
            },
        },
        _ => ComputerUsePanes {
            accessibility: ComputerUsePane {
                url: "about:blank".into(),
                name: "Desktop Accessibility".into(),
            },
            screen_recording: ComputerUsePane {
                url: "about:blank".into(),
                name: "Screen Capture".into(),
            },
        },
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "status_driver_tests.rs"]
mod driver_tests;

#[cfg(all(test, target_os = "linux"))]
#[tokio::test]
async fn linux_display_a_joiner_never_inherits_another_displays_answer() {
    use super::driver::LinuxDesktop;
    use std::sync::Arc;

    let desktop = |display: &str| {
        Arc::new(LinuxDesktop {
            display: None,
            env: vec![("DISPLAY".into(), display.to_owned())],
        })
    };
    let first = desktop("localhost:10");
    let second = desktop("localhost:11");
    let slot = ProbeSlot::new();
    let (release, held) = tokio::sync::oneshot::channel();
    let peek = driver_check(&slot, ProbeWait::Peek, false, move || async move {
        let answer = Probe::Answered(serde_json::from_value(json!({"x11": true})).unwrap());
        held.await.unwrap();
        LaunchProbe {
            answer,
            desktop: Some(first),
        }
    })
    .await;
    assert!(matches!(peek, Probe::Pending { .. }));
    let join = second
        .clone()
        .scope(driver_check(&slot, ProbeWait::Full, false, || async {
            panic!("the same launch slot must stay single-owner")
        }));
    tokio::pin!(join);
    assert!(futures_util::poll!(&mut join).is_pending());
    release.send(()).unwrap();
    assert!(matches!(join.await, Probe::Failed));
    assert_eq!(slot.started_probes(), 1);

    // A later independent probe can succeed on the new display.
    let answer = second
        .clone()
        .scope(driver_check(
            &slot,
            ProbeWait::Full,
            false,
            move || async move {
                LaunchProbe {
                    answer: Probe::Answered(serde_json::from_value(json!({"x11": true})).unwrap()),
                    desktop: Some(second),
                }
            },
        ))
        .await;
    assert!(matches!(answer, Probe::Answered(_)));
}
