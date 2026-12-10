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

use std::path::{Path, PathBuf};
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

/// The whole check (driver start, `check_permissions`, stop) gives up after this and answers
/// `driver_unavailable`; the driver is killed when its future is dropped.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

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

/// Ask the driver (`launch`, see [launch_for]) and the host's own identity, then answer. One check at a time per process, so
/// a burst of requests never starts a burst of drivers.
pub async fn read(launch: Option<DriverLaunch>) -> ComputerUsePermissions {
    read_with_meta(launch, true, None).await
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
/// the same probe.
pub async fn read_with_meta_and_input_monitoring(
    launch: Option<DriverLaunch>,
    enabled: bool,
    diagnostic_reason: Option<String>,
) -> StatusProbeResult {
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _turn = ONE_AT_A_TIME.lock().await;
    let host = host_tcc().await;
    let helper = launch.as_ref().and_then(|l| l.helper.clone());
    let driver_exe = launch.as_ref().map(|l| l.executable.clone());
    let host_app_path = std::env::current_exe()
        .ok()
        .and_then(|exe| super::driver::enclosing_bundle(&exe));
    let probe = match launch {
        None => Probe::NoDriver,
        Some(launch) => probe(&launch).await,
    };
    let driver_missing = matches!(probe, Probe::NoDriver)
        .then(|| super::driver_setup::DriverMissingCause::for_this_host(true));
    let input_monitoring = probed_input_monitoring(&probe, &host);
    let answered_status = match &probe {
        Probe::Answered(status) => Some(status.clone()),
        _ => None,
    };
    let platform_preflight = tokio::task::spawn_blocking(move || {
        let diag = super::permissions::probe_platform_preflight_with_status(
            driver_exe.as_deref(),
            answered_status.as_ref(),
        );
        (!diag.is_empty() || diag.secure_desktop || diag.linux_session.is_some()).then_some(diag)
    })
    .await
    .ok()
    .flatten();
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
async fn host_tcc() -> HostTcc {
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
    mut status: PermissionStatus,
    helper: Option<super::driver::HelperHello>,
    has_helper: bool,
    os: &str,
    automation_probe: impl FnOnce() -> super::permissions::AutomationDiagnostics + Send + 'static,
) -> PermissionStatus {
    status.helper = helper;
    if should_probe_host_automation_tcc(has_helper, status.automation.is_some(), os) {
        status.automation = tokio::task::spawn_blocking(automation_probe).await.ok();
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
    // Stopped here, inside the caller's one-at-a-time turn, also after a late answer, so the next
    // check never starts a driver on this state dir while this one is still shutting down.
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

/// The answer for one probe (pure, so every state is tested without a driver).
pub fn answer(probe: &Probe, host: &HostTcc, checked_at: u64) -> ComputerUsePermissions {
    answer_with_meta(probe, host, checked_at, &StatusMeta::default())
}

/// Like [answer], populating additive helper and toggle fields from `meta`.
pub fn answer_with_meta(
    probe: &Probe,
    host: &HostTcc,
    checked_at: u64,
    meta: &StatusMeta,
) -> ComputerUsePermissions {
    answer_with_meta_for_os(probe, host, checked_at, meta, std::env::consts::OS)
}

/// Like [answer_with_meta], parameterized by target OS (`"macos"` / `"windows"` / `"linux"`) for
/// deterministic cross-OS status tests (`WL-303`).
pub fn answer_with_meta_for_os(
    probe: &Probe,
    host: &HostTcc,
    checked_at: u64,
    meta: &StatusMeta,
    os: &str,
) -> ComputerUsePermissions {
    use ComputerUseGrant::{Granted, Missing, Undetermined};
    // Through the helper the grants, and so the name a person looks for, are the helper's.
    let app = match probe {
        Probe::Answered(PermissionStatus {
            helper: Some(helper),
            ..
        }) => super::driver::helper_display_name(&helper.bundle_id),
        _ => meta
            .helper
            .as_ref()
            .map(|h| h.display_name())
            .unwrap_or_else(|| app_name(host)),
    };
    let grant_for = |status: &PermissionStatus, explicit: Option<bool>, value: bool| match explicit
    {
        Some(true) => Granted,
        Some(false) => Missing,
        None if status.is_non_macos_platform() => Undetermined,
        None => {
            if value {
                Granted
            } else {
                Missing
            }
        }
    };
    let (mut state, accessibility, screen_recording, mut next_step) = match probe {
        Probe::NoDriver
            if meta.driver_missing
                == Some(super::driver_setup::DriverMissingCause::NotInstalled) =>
        {
            (
                ComputerUseReadiness::DriverUnavailable,
                Undetermined,
                Undetermined,
                Some(DRIVER_NOT_INSTALLED_NEXT_STEP.to_owned()),
            )
        }
        Probe::NoDriver => (
            ComputerUseReadiness::DriverUnavailable,
            Undetermined,
            Undetermined,
            Some(format!(
                "This build of {app} has no computer use driver. Install a build of {app} that includes computer use, then check again."
            )),
        ),
        Probe::HelperUnreachable(_) => (
            ComputerUseReadiness::HelperUnreachable,
            Undetermined,
            Undetermined,
            Some(format!(
                "Helper did not answer. Quit and reopen {app}, then check again."
            )),
        ),
        Probe::Failed => (
            ComputerUseReadiness::DriverUnavailable,
            Undetermined,
            Undetermined,
            Some(format!(
                "The computer use driver in {app} did not answer. Quit and reopen {app}, then check again."
            )),
        ),
        Probe::Answered(_) if matches!(host, HostTcc::UnlinkedBundle { .. }) => (
            ComputerUseReadiness::IdentityUnverified,
            Undetermined,
            Undetermined,
            Some(format!(
                "{app} was updated or moved on disk while running. Quit and reopen {app} to restore Computer Use permissions."
            )),
        ),
        Probe::Answered(status)
            if *host != HostTcc::NotApplicable && !status.host_attributed(host) =>
        {
            (
                ComputerUseReadiness::IdentityUnverified,
                Undetermined,
                Undetermined,
                Some(format!(
                    "Computer use is not running under {app}, so its permissions cannot be checked. Open {app} itself (not from a terminal or another app), then check again."
                )),
            )
        }
        Probe::Answered(status) => {
            let missing = status.missing();
            let state = if missing.is_empty() {
                ComputerUseReadiness::Ready
            } else {
                ComputerUseReadiness::PermissionMissing
            };
            let next_step = (!missing.is_empty()).then(|| {
                let mut steps = grant_steps_for_os(&missing, app, os);
                // Through the helper no restart is needed: every check starts a fresh helper and
                // the host restarts the driver once the grants arrive (G36).
                if status.helper.is_some() {
                    steps.retain(|step| !step.starts_with("Quit and reopen"));
                }
                steps.push("Then check again.".into());
                steps.join(" ")
            });
            (
                state,
                grant_for(status, status.accessibility_grant, status.accessibility),
                grant_for(
                    status,
                    status.screen_recording_grant,
                    status.screen_recording,
                ),
                next_step,
            )
        }
    };
    let secure_desktop = meta.secure_desktop
        || meta
            .platform_preflight
            .as_ref()
            .is_some_and(|preflight| preflight.secure_desktop);
    if let Some(preflight) = meta.platform_preflight.as_ref()
        && preflight.has_blocking()
        && state == ComputerUseReadiness::Ready
    {
        state = ComputerUseReadiness::DriverUnavailable;
        if let Some(step) = preflight.next_step.clone() {
            next_step = Some(step);
        }
    } else if secure_desktop && state == ComputerUseReadiness::Ready {
        state = ComputerUseReadiness::DriverUnavailable;
        if next_step.is_none() {
            next_step = Some(
                "Unlock the Windows screen or dismiss the Windows security prompt, then check again."
                    .to_owned(),
            );
        }
    }
    let uses_helper = meta.helper.is_some()
        || matches!(
            probe,
            Probe::Answered(PermissionStatus {
                helper: Some(_),
                ..
            })
        );
    let helper_source = meta.helper.as_ref().map(|h| h.source.to_contract());
    let helper_path = meta
        .helper
        .as_ref()
        .and_then(|h| clean_wire_line(&h.app.to_string_lossy(), 4096));
    let show_in_finder_path = helper_path.clone().or_else(|| {
        meta.host_app_path
            .as_ref()
            .and_then(|p| clean_wire_line(&p.to_string_lossy(), 4096))
    });
    // WL-108 / WL-210: Screen Recording restart requirement is strictly macOS TCC behavior.
    let needs_restart = if meta.enabled.is_some() || meta.helper.is_some() {
        Some(
            os == "macos"
                && !uses_helper
                && matches!(
                    probe,
                    Probe::Answered(status)
                        if (*host == HostTcc::NotApplicable || status.host_attributed(host))
                            && !status.is_non_macos_platform()
                            && !status.screen_recording
                ),
        )
    } else {
        None
    };
    let probe_diagnostic = match probe {
        Probe::HelperUnreachable(reason) => Some(reason.clone()),
        Probe::Answered(status)
            if os == "macos"
                && (*host == HostTcc::NotApplicable || status.host_attributed(host))
                && status.input_monitoring == Some(false) =>
        {
            Some(super::permissions::input_monitoring_warning(app))
        }
        _ => None,
    };
    let combined_diagnostic = match (
        meta.diagnostic_reason.as_deref(),
        probe_diagnostic.as_deref(),
    ) {
        (Some(meta_note), Some(probe_note)) => Some(format!("{meta_note}; {probe_note}")),
        (Some(meta_note), None) => Some(meta_note.to_owned()),
        (None, Some(probe_note)) => Some(probe_note.to_owned()),
        (None, None) => None,
    };
    let auto_note = if os == "macos" {
        match probe {
            Probe::Answered(status) => status
                .automation
                .as_ref()
                .and_then(|a| a.diagnostic_note(app)),
            _ => None,
        }
    } else {
        None
    };
    let combined_diagnostic = match (combined_diagnostic, auto_note) {
        (Some(a), Some(b)) => Some(format!("{a}; {b}")),
        (a, b) => a.or(b),
    };
    let platform_note = meta
        .platform_preflight
        .as_ref()
        .and_then(super::permissions::PlatformPreflightDiagnostics::diagnostic_note)
        .or_else(|| {
            secure_desktop.then(|| {
                "Windows secure desktop / lock screen active; computer use is paused until Default desktop returns."
                    .to_owned()
            })
        });
    let combined_diagnostic = match (combined_diagnostic, platform_note) {
        (Some(a), Some(b)) => Some(format!("{a}; {b}")),
        (a, b) => a.or(b),
    };
    let diagnostic_reason = combined_diagnostic
        .as_deref()
        .and_then(|s| clean_wire_line(s, 1024));

    ComputerUsePermissions {
        grantee: grantee(probe, host, meta.helper.as_ref()),
        platform: platform_for_os(os),
        state,
        accessibility,
        screen_recording,
        next_step,
        panes: panes_for_os(os),
        checked_at,
        enabled: meta.enabled,
        helper_source,
        helper_path,
        show_in_finder_path,
        needs_restart,
        diagnostic_reason,
        driver_state: Some(driver_state(probe, meta.driver_missing)),
        linux_session: (os == "linux")
            .then(|| {
                meta.platform_preflight
                    .as_ref()
                    .and_then(|p| p.linux_session.clone())
            })
            .flatten(),
    }
}

/// The next step of a host with no driver yet that can install the pinned one itself.
pub const DRIVER_NOT_INSTALLED_NEXT_STEP: &str = "The computer use driver is not installed on this host yet. Select Install driver in Settings > Computer use (or run `goat2 computer-use install-driver` on this host), then check again. Installing it does not turn computer use on.";

/// `driverState`: any probe that reached a driver or helper means one is installed; with none,
/// only a [super::driver_setup::DriverMissingCause::NotInstalled] host can install it here.
fn driver_state(
    probe: &Probe,
    missing: Option<super::driver_setup::DriverMissingCause>,
) -> goat2_contracts::ComputerUseDriverState {
    use goat2_contracts::ComputerUseDriverState as S;
    match probe {
        Probe::NoDriver
            if missing == Some(super::driver_setup::DriverMissingCause::NotInstalled) =>
        {
            S::NotInstalled
        }
        Probe::NoDriver => S::Missing,
        Probe::HelperUnreachable(_) | Probe::Failed | Probe::Answered(_) => S::Installed,
    }
}

/// The app whose grants the answer reports (C5-44 `grantee`): through the helper the helper
/// (G36, `DF-507`), else the GOAT app the host runs in; absent when the host cannot name it.
fn grantee(
    probe: &Probe,
    host: &HostTcc,
    meta_helper: Option<&HelperApp>,
) -> Option<goat2_contracts::computer_use_permissions::ComputerUseGrantee> {
    if matches!(probe, Probe::Answered(_))
        && *host != HostTcc::NotApplicable
        && !status_attributed(probe, host)
    {
        return None;
    }
    match probe {
        // Named only for a host that is a GOAT app itself (grantee light check P3): from a
        // terminal the answer is identity_unverified and names no app.
        Probe::Answered(PermissionStatus {
            helper: Some(helper),
            ..
        }) if host.is_goat_app() && status_attributed(probe, host) => Some(
            goat2_contracts::computer_use_permissions::ComputerUseGrantee {
                bundle_id: helper.bundle_id.clone(),
                name: super::driver::helper_display_name(&helper.bundle_id).to_owned(),
            },
        ),
        Probe::NoDriver | Probe::HelperUnreachable(_) | Probe::Failed
            if host.is_goat_app()
                && meta_helper.is_some_and(|h| {
                    super::driver::HELPER_BUNDLE_IDS.contains(&h.bundle_id.as_str())
                }) =>
        {
            let helper = meta_helper?;
            Some(
                goat2_contracts::computer_use_permissions::ComputerUseGrantee {
                    bundle_id: helper.bundle_id.clone(),
                    name: helper.display_name().to_owned(),
                },
            )
        }
        _ => match host {
            HostTcc::Responsible {
                bundle_id: Some(id),
                ..
            } if host.is_goat_app() => Some(
                goat2_contracts::computer_use_permissions::ComputerUseGrantee {
                    bundle_id: id.clone(),
                    name: app_name(host).to_owned(),
                },
            ),
            _ => None,
        },
    }
}

/// Whether the probe's grants are provably the reported app's (H3b review P3-2: an
/// identity_unverified answer names no grantee).
fn status_attributed(probe: &Probe, host: &HostTcc) -> bool {
    matches!(probe, Probe::Answered(status) if status.host_attributed(host))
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
            let pane = |permission: Permission| {
                ComputerUsePane {
                url: match permission {
                    Permission::Accessibility => {
                        "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
                    }
                    Permission::ScreenRecording => {
                        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
                    }
                }
                .into(),
                name: match permission {
                    Permission::Accessibility => "Accessibility",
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
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn goat(bundle: &str) -> HostTcc {
        let team_id = if super::super::permissions::is_release_or_nightly_goat_bundle_id(bundle) {
            Some(super::super::permissions::GOAT_DEVELOPER_ID_TEAM.into())
        } else {
            None
        };
        HostTcc::Responsible {
            pid: 500,
            bundle_id: Some(bundle.into()),
            team_id,
        }
    }

    #[test]
    fn dev_and_nightly_apps_have_their_own_names() {
        assert_eq!(app_name(&goat("si.goat.goat2.dev")), "GOAT 2 (Dev)");
        assert_eq!(app_name(&goat("si.goat.goat2.nightly")), "GOAT 2 (Nightly)");
        assert_eq!(app_name(&goat("si.goat.goat2")), "GOAT 2");
    }

    /// The physical Esc tap lives in the helper, so a probe through the helper takes the Input
    /// Monitoring permission from the helper's hello; the driver's check_permissions answer may
    /// not report it. This is the permission only: the engine never reads it as a running tap.
    #[test]
    fn a_probe_through_the_helper_takes_input_monitoring_permission_from_its_hello() {
        let with_hello = |input_monitoring: Option<bool>| {
            let mut through = status(true, true, 4242);
            through.helper = Some(super::super::driver::HelperHello {
                pid: 4242,
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                features: Vec::new(),
                input_monitoring,
            });
            Probe::Answered(through)
        };
        let host = goat("si.goat.goat2.dev");
        assert_eq!(
            probed_input_monitoring(&with_hello(Some(true)), &host),
            Some(true)
        );
        assert_eq!(
            probed_input_monitoring(&with_hello(Some(false)), &host),
            Some(false)
        );
        // The hello is the helper's own word: it counts even when the driver's answer is not
        // attributed to this host.
        assert_eq!(
            probed_input_monitoring(&with_hello(Some(true)), &HostTcc::Unknown),
            Some(true)
        );
        // An older helper that does not say keeps the attributed driver answer (none here).
        assert_eq!(probed_input_monitoring(&with_hello(None), &host), None);
        // Without a helper an unattributed driver answer still proves nothing.
        let mut direct = status(true, true, 4242);
        direct.input_monitoring = Some(true);
        assert_eq!(
            probed_input_monitoring(&Probe::Answered(direct), &HostTcc::Unknown),
            None
        );
        assert_eq!(probed_input_monitoring(&Probe::NoDriver, &host), None);
    }

    fn status(
        accessibility: bool,
        screen_recording: bool,
        responsible_pid: u64,
    ) -> PermissionStatus {
        serde_json::from_value(json!({
            "accessibility": accessibility,
            "screen_recording": screen_recording,
            "source": {"embedded": true, "attribution": "host", "pid": 900, "responsible_pid": responsible_pid}
        }))
        .unwrap()
    }

    /// Every answer goes through the contract's own write and read checks.
    fn wire(p: &ComputerUsePermissions) -> Value {
        let value = serde_json::to_value(p).expect("contract accepts the answer");
        let back: ComputerUsePermissions = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(&back, p);
        value
    }

    #[test]
    fn automation_denial_is_diagnostic_and_does_not_change_ready() {
        use super::super::permissions::{
            AutomationDiagnostics, AutomationGrantStatus, AutomationTargetStatus,
        };
        let mut s = status(true, true, 500);
        s.automation = Some(AutomationDiagnostics::from_targets(vec![
            AutomationTargetStatus {
                bundle_id: "com.example.target".into(),
                status: AutomationGrantStatus::Denied,
            },
        ]));
        let meta = StatusMeta {
            diagnostic_reason: Some("existing".into()),
            ..Default::default()
        };
        let v = wire(&answer_with_meta_for_os(
            &Probe::Answered(s),
            &goat("si.goat.goat2.dev"),
            1,
            &meta,
            "macos",
        ));
        assert_eq!(v["state"], "ready");
        let note = v["diagnosticReason"].as_str().unwrap();
        assert!(
            note.contains("existing; ")
                && note.contains("com.example.target")
                && note.contains("Automation")
        );
    }

    #[test]
    fn granted_in_a_goat_app_is_ready_with_no_next_step() {
        let p = answer_with_meta_for_os(
            &Probe::Answered(status(true, true, 500)),
            &goat("si.goat.goat2.dev"),
            7,
            &StatusMeta::default(),
            "macos",
        );
        let v = wire(&p);
        assert_eq!(v["platform"], "macos");
        assert_eq!(v["state"], "ready");
        assert_eq!(v["accessibility"], "granted");
        assert_eq!(v["screenRecording"], "granted");
        assert_eq!(v["nextStep"], Value::Null);
        assert_eq!(v["checkedAt"], 7);
        assert_eq!(
            v["panes"]["accessibility"]["url"],
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        );
        assert_eq!(
            v["panes"]["screenRecording"]["url"],
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        );
        assert_eq!(v["panes"]["screenRecording"]["name"], "Screen Recording");
    }

    #[test]
    fn a_missing_grant_names_the_pane_the_app_and_the_restart() {
        let p = answer_with_meta_for_os(
            &Probe::Answered(status(true, false, 500)),
            &goat("si.goat.goat2.dev"),
            1,
            &StatusMeta::default(),
            "macos",
        );
        let v = wire(&p);
        assert_eq!(v["state"], "permission_missing");
        assert_eq!(v["accessibility"], "granted");
        assert_eq!(v["screenRecording"], "missing");
        let next = v["nextStep"].as_str().unwrap();
        assert!(
            next.contains("Screen & System Audio Recording and turn on GOAT 2 (Dev)."),
            "{next}"
        );
        assert!(next.contains("Quit and reopen GOAT 2 (Dev)"), "{next}");
        assert!(next.ends_with("Then check again."), "{next}");
        assert!(!next.contains("Accessibility"), "{next}");
    }

    #[test]
    fn grants_of_another_responsible_process_are_never_shown() {
        // The driver reports grants, but they are not provably a GOAT app's: another responsible
        // pid, a host that could not read its own, or a responsible app that is not GOAT. Both
        // read unknown, never granted.
        let terminal = HostTcc::Responsible {
            pid: 500,
            bundle_id: Some("com.apple.Terminal".into()),
            team_id: None,
        };
        let ad_hoc_prod = HostTcc::Responsible {
            pid: 500,
            bundle_id: Some("si.goat.goat2".into()),
            team_id: None,
        };
        let wrong_team_dev = HostTcc::Responsible {
            pid: 500,
            bundle_id: Some("si.goat.goat2.dev".into()),
            team_id: Some("EVIL123456".into()),
        };
        for (host, responsible) in [
            (goat("si.goat.goat2"), 77),
            (HostTcc::Unknown, 500),
            (terminal, 500),
            (ad_hoc_prod, 500),
            (wrong_team_dev, 500),
        ] {
            let v = wire(&answer(
                &Probe::Answered(status(true, true, responsible)),
                &host,
                1,
            ));
            assert_eq!(v["state"], "identity_unverified", "{host:?}");
            assert_eq!(v["accessibility"], "unknown");
            assert_eq!(v["screenRecording"], "unknown");
            assert!(
                v["nextStep"]
                    .as_str()
                    .unwrap()
                    .contains("not from a terminal")
            );
        }
    }

    /// G36: through the helper the answer names the helper as the grantee and asks for no
    /// restart; for the host app it names the app.
    #[test]
    fn through_the_helper_the_grantee_is_the_helper() {
        let mut through = status(true, false, 4242);
        through.helper = Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            features: Vec::new(),
            input_monitoring: None,
        });
        let v = wire(&answer_with_meta_for_os(
            &Probe::Answered(through),
            &goat("si.goat.goat2.dev"),
            1,
            &StatusMeta::default(),
            "macos",
        ));
        assert_eq!(v["state"], "permission_missing");
        assert_eq!(v["grantee"]["bundleId"], "si.goat.goat2.dev.computer-use");
        assert_eq!(v["grantee"]["name"], "GOAT 2 Computer Use (Dev)");
        let next = v["nextStep"].as_str().unwrap();
        assert!(next.contains("turn on GOAT 2 Computer Use (Dev)"), "{next}");
        assert!(!next.contains("Quit and reopen"), "{next}");
        let direct = wire(&answer(
            &Probe::Answered(status(true, true, 500)),
            &goat("si.goat.goat2.dev"),
            1,
        ));
        assert_eq!(direct["grantee"]["bundleId"], "si.goat.goat2.dev");
        assert_eq!(direct["grantee"]["name"], "GOAT 2 (Dev)");
        let unknown = wire(&answer(&Probe::NoDriver, &HostTcc::Unknown, 1));
        assert!(unknown.get("grantee").is_none());
        // Through the helper but from a terminal: identity_unverified, no grantee.
        let mut from_terminal = status(true, true, 4242);
        from_terminal.helper = Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            features: Vec::new(),
            input_monitoring: None,
        });
        let terminal = wire(&answer(
            &Probe::Answered(from_terminal),
            &goat("com.apple.Terminal"),
            1,
        ));
        assert_eq!(terminal["state"], "identity_unverified");
        assert!(terminal.get("grantee").is_none());
    }

    #[test]
    fn no_driver_or_a_failed_driver_is_driver_unavailable() {
        for probe in [Probe::NoDriver, Probe::Failed] {
            let v = wire(&answer(&probe, &goat("si.goat.goat2"), 1));
            assert_eq!(v["state"], "driver_unavailable");
            assert_eq!(v["accessibility"], "unknown");
            assert_eq!(v["screenRecording"], "unknown");
            assert!(v["nextStep"].as_str().unwrap().contains("GOAT 2"));
        }
    }

    #[test]
    fn helper_unreachable_is_distinct_from_missing_permissions() {
        let helper_app = HelperApp {
            app: PathBuf::from("/Applications/GOAT 2.app/Contents/Helpers/GOAT Computer Use.app"),
            executable: PathBuf::from(
                "/Applications/GOAT 2.app/Contents/Helpers/GOAT Computer Use.app/Contents/MacOS/GOAT Computer Use",
            ),
            bundle_id: "si.goat.goat2.computer-use".into(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let meta = StatusMeta {
            enabled: Some(true),
            helper: Some(helper_app),
            host_app_path: Some(PathBuf::from("/Applications/GOAT 2.app")),
            diagnostic_reason: None,
            platform_preflight: None,
            secure_desktop: false,
            driver_missing: None,
        };
        let p = answer_with_meta(
            &Probe::HelperUnreachable("helper exited before answering hello".into()),
            &goat("si.goat.goat2"),
            99,
            &meta,
        );
        let v = wire(&p);
        assert_eq!(v["state"], "helper_unreachable");
        assert_eq!(v["accessibility"], "unknown");
        assert_eq!(v["screenRecording"], "unknown");
        assert_eq!(v["needsRestart"], false);
        let next = v["nextStep"].as_str().unwrap();
        assert!(next.starts_with("Helper did not answer."), "{next}");
        assert!(
            !next.contains("Accessibility")
                && !next.contains("Screen Recording")
                && !next.contains("System Settings"),
            "helper unreachable must never tell the user to re-grant permissions: {next}"
        );
        assert_eq!(
            v["diagnosticReason"],
            "helper exited before answering hello"
        );
        // DF-507: meta.helper must populate grantee even when the helper is unreachable.
        assert_eq!(v["grantee"]["bundleId"], "si.goat.goat2.computer-use");
        assert_eq!(v["grantee"]["name"], "GOAT 2 Computer Use");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn broken_helper_process_reports_helper_unreachable_not_missing_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("broken-helper");
        std::fs::write(&exe, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let helper_app = HelperApp {
            app: dir.path().join("Broken.app"),
            executable: exe,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper_app, dir.path().join("probe"));
        let perms = read_with_meta(Some(launch), true, None).await;
        assert_eq!(perms.state, ComputerUseReadiness::HelperUnreachable);
        assert_eq!(perms.accessibility, ComputerUseGrant::Undetermined);
        assert_eq!(perms.screen_recording, ComputerUseGrant::Undetermined);
        assert!(
            perms
                .next_step
                .as_deref()
                .is_some_and(|s| s.starts_with("Helper did not answer.")),
            "{:?}",
            perms.next_step
        );
        assert!(perms.diagnostic_reason.is_some());
        wire(&perms);
    }

    #[test]
    fn the_probe_manifest_allows_check_permissions_only() {
        let text = manifest::capability_manifest(&[], Some(PROBE_TOOLS));
        assert!(manifest::manifest_allows_tool(&text, "check_permissions"));
        for tool in [
            "click",
            "type_text",
            "launch_app",
            "get_window_state",
            "screenshot",
        ] {
            assert!(!manifest::manifest_allows_tool(&text, tool), "{tool}");
        }
        assert_eq!(
            manifest::manifest_applications(&text).unwrap(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn status_meta_populates_helper_source_path_toggle_restart_and_diagnostics() {
        let mut through = status(true, false, 4242);
        through.helper = Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.goat2.nightly.computer-use".into(),
            features: Vec::new(),
            input_monitoring: None,
        });
        let helper_app = HelperApp {
            app: PathBuf::from(
                "/Users/me/.goat2-nightly/computer-use-helper/GOAT Computer Use.app",
            ),
            executable: PathBuf::from(
                "/Users/me/.goat2-nightly/computer-use-helper/GOAT Computer Use.app/Contents/MacOS/GOAT Computer Use",
            ),
            bundle_id: "si.goat.goat2.nightly.computer-use".into(),
            source: super::super::helper::HelperSource::Installed,
        };
        let meta = StatusMeta {
            enabled: Some(true),
            helper: Some(helper_app.clone()),
            host_app_path: Some(PathBuf::from("/Applications/GOAT 2 (Dev).app")),
            diagnostic_reason: Some("installed goat2 helper\nwith clean line".into()),
            platform_preflight: None,
            secure_desktop: false,
            driver_missing: None,
        };
        let v = wire(&answer_with_meta(
            &Probe::Answered(through),
            &goat("si.goat.goat2.dev"),
            42,
            &meta,
        ));
        assert_eq!(v["enabled"], true);
        assert_eq!(v["helperSource"], helper_app.source.to_contract().as_str());
        assert_eq!(
            v["helperPath"],
            "/Users/me/.goat2-nightly/computer-use-helper/GOAT Computer Use.app"
        );
        assert_eq!(v["showInFinderPath"], v["helperPath"]);
        assert_eq!(v["needsRestart"], false);
        assert_eq!(
            v["grantee"]["bundleId"],
            "si.goat.goat2.nightly.computer-use"
        );
        assert_eq!(v["grantee"]["name"], "GOAT 2 Computer Use (Nightly)");
        assert_eq!(
            v["diagnosticReason"],
            "installed goat2 helper with clean line"
        );

        // Legacy v1 helper bundle IDs are refused as identity_unverified (zero legacy fallback).
        let mut legacy = status(true, true, 4242);
        legacy.helper = Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.desktop.nightly.computer-use".into(),
            features: Vec::new(),
            input_monitoring: None,
        });
        let lv = wire(&answer(
            &Probe::Answered(legacy),
            &goat("si.goat.goat2.dev"),
            42,
        ));
        assert_eq!(lv["state"], "identity_unverified");
        assert!(lv.get("grantee").is_none());

        // Direct app mode without helper + missing Screen Recording sets needsRestart=true and
        // showInFinderPath to the enclosing GOAT app bundle.
        let direct_meta = StatusMeta {
            enabled: Some(false),
            helper: None,
            host_app_path: Some(PathBuf::from("/Applications/GOAT 2 (Dev).app")),
            diagnostic_reason: None,
            platform_preflight: None,
            secure_desktop: false,
            driver_missing: None,
        };
        let dv = wire(&answer_with_meta_for_os(
            &Probe::Answered(status(true, false, 500)),
            &goat("si.goat.goat2.dev"),
            43,
            &direct_meta,
            "macos",
        ));
        assert_eq!(dv["enabled"], false);
        assert!(dv.get("helperSource").is_none());
        assert!(dv.get("helperPath").is_none());
        assert_eq!(dv["showInFinderPath"], "/Applications/GOAT 2 (Dev).app");
        assert_eq!(dv["needsRestart"], true);
    }

    #[test]
    fn windows_and_linux_preflight_diagnostics_surface_in_status_answer() {
        use super::super::permissions::{
            LinuxPreflightSnapshot, WindowsPreflightSnapshot, evaluate_linux_preflight,
            evaluate_windows_preflight,
        };

        // Blocking Windows preflight (missing cua-driver-uia.exe) downgrades Ready -> DriverUnavailable.
        let win_blocking = evaluate_windows_preflight(&WindowsPreflightSnapshot {
            interactive_session: Some(true),
            session_name: Some("Console".into()),
            uipi_elevation_mismatch: true,
            uia_helper_present: Some(false),
            uia_helper_path: Some(PathBuf::from("/win/cua-driver-uia.exe")),
            ..Default::default()
        });
        let win_v = wire(&answer_with_meta(
            &Probe::Answered(status(true, true, 500)),
            &HostTcc::NotApplicable,
            100,
            &StatusMeta {
                enabled: Some(true),
                platform_preflight: Some(win_blocking),
                ..Default::default()
            },
        ));
        assert_eq!(win_v["state"], "driver_unavailable");
        assert!(
            win_v["nextStep"]
                .as_str()
                .unwrap()
                .contains("cua-driver-uia.exe")
        );
        let win_diag = win_v["diagnosticReason"].as_str().unwrap();
        assert!(win_diag.contains("cua-driver-uia.exe"), "{win_diag}");
        assert!(win_diag.contains("UIPI elevation mismatch"), "{win_diag}");

        // Non-blocking Linux GNOME Wayland extension advisory keeps Ready and surfaces install.sh guidance.
        let linux_advisory = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            xdg_session_type: Some("wayland".into()),
            wayland_display: Some("wayland-0".into()),
            display: None,
            xdg_runtime_dir: Some(PathBuf::from("/run/user/1000")),
            xdg_runtime_dir_issue: None,
            xdg_current_desktop: Some("GNOME".into()),
            gnome_winrects_installed: Some(false),
            wayland_install_script: Some(PathBuf::from("/opt/goat2/wayland-helper/install.sh")),
            ..Default::default()
        });
        let linux_v = wire(&answer_with_meta(
            &Probe::Answered(status(true, true, 500)),
            &HostTcc::NotApplicable,
            101,
            &StatusMeta {
                enabled: Some(true),
                platform_preflight: Some(linux_advisory),
                ..Default::default()
            },
        ));
        assert_eq!(linux_v["state"], "ready");
        let linux_diag = linux_v["diagnosticReason"].as_str().unwrap();
        assert!(
            linux_diag.contains("winrects@cua/metadata.json"),
            "{linux_diag}"
        );
        assert!(
            linux_diag.contains("/opt/goat2/wayland-helper/install.sh"),
            "{linux_diag}"
        );
    }

    #[tokio::test]
    async fn without_a_driver_the_host_answers_driver_unavailable() {
        let p = read(None).await;
        assert_eq!(p.state, ComputerUseReadiness::DriverUnavailable);
        assert!(p.checked_at > 0);
        wire(&p);
    }

    #[test]
    fn missing_input_monitoring_is_non_blocking_and_surfaces_diagnostic_warning() {
        let mut s = status(true, true, 500);
        s.input_monitoring = Some(false);
        assert!(
            s.missing().is_empty(),
            "missing Input Monitoring must remain non-blocking"
        );
        let p = answer_with_meta_for_os(
            &Probe::Answered(s),
            &goat("si.goat.goat2.dev"),
            77,
            &StatusMeta::default(),
            "macos",
        );
        let v = wire(&p);
        assert_eq!(v["state"], "ready");
        assert_eq!(v["accessibility"], "granted");
        assert_eq!(v["screenRecording"], "granted");
        let diag = v["diagnosticReason"]
            .as_str()
            .expect("Input Monitoring warning surfaced in diagnosticReason");
        assert_eq!(
            diag,
            super::super::permissions::input_monitoring_warning("GOAT 2 (Dev)")
        );
    }

    #[tokio::test]
    async fn helper_probe_skips_host_automation_tcc_probe() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        // DF-702: when launch.helper.is_some(), host-side probe_automation_tcc MUST NEVER run.
        assert!(!should_probe_host_automation_tcc(true, false, "macos"));
        assert!(!should_probe_host_automation_tcc(false, true, "macos"));
        assert!(!should_probe_host_automation_tcc(false, false, "linux"));
        assert!(!should_probe_host_automation_tcc(false, false, "windows"));
        assert!(should_probe_host_automation_tcc(false, false, "macos"));

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_helper = Arc::clone(&calls);
        let helper_hello = super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            features: vec!["sessions".into(), "overlayAck".into()],
            input_monitoring: None,
        };
        let finalized_helper = finalize_probe_status(
            status(true, true, 4242),
            Some(helper_hello),
            true,
            "macos",
            move || {
                calls_for_helper.fetch_add(1, Ordering::SeqCst);
                super::super::permissions::AutomationDiagnostics::default()
            },
        )
        .await;
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "host-side Automation TCC probe must not run when helper is present"
        );
        assert!(finalized_helper.automation.is_none());

        // Direct mode (no helper) on macOS still runs the host-side Automation TCC probe.
        let calls_for_direct = Arc::clone(&calls);
        let finalized_direct =
            finalize_probe_status(status(true, true, 500), None, false, "macos", move || {
                calls_for_direct.fetch_add(1, Ordering::SeqCst);
                super::super::permissions::AutomationDiagnostics::default()
            })
            .await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(finalized_direct.automation.is_some());
    }

    #[test]
    fn cross_os_serves_and_panes_avoid_macos_urls_on_windows_and_linux() {
        assert!(serves_for_os("macos"));
        assert!(serves_for_os("windows"));
        assert!(serves_for_os("linux"));
        assert!(!serves_for_os("freebsd"));

        let mac_panes = panes_for_os("macos");
        assert!(
            mac_panes
                .accessibility
                .url
                .starts_with("x-apple.systempreferences:")
        );
        assert!(
            mac_panes
                .screen_recording
                .url
                .starts_with("x-apple.systempreferences:")
        );

        let win_panes = panes_for_os("windows");
        assert!(
            !win_panes
                .accessibility
                .url
                .contains("x-apple.systempreferences")
        );
        assert!(
            !win_panes
                .screen_recording
                .url
                .contains("x-apple.systempreferences")
        );
        assert!(win_panes.accessibility.url.starts_with("ms-settings:"));
        assert!(win_panes.screen_recording.url.starts_with("ms-settings:"));

        let linux_panes = panes_for_os("linux");
        assert!(
            !linux_panes
                .accessibility
                .url
                .contains("x-apple.systempreferences")
        );
        assert!(
            !linux_panes
                .screen_recording
                .url
                .contains("x-apple.systempreferences")
        );

        // Full wire roundtrip with Windows & Linux PermissionStatus payloads.
        let win_status: PermissionStatus = serde_json::from_value(json!({
            "elevated": false,
            "integrity_level": "Medium",
            "integrity_level_rid": 8192,
            "uia": true,
            "post_message": true
        }))
        .unwrap();
        let win_answer = answer_with_meta_for_os(
            &Probe::Answered(win_status),
            &HostTcc::NotApplicable,
            123,
            &StatusMeta {
                enabled: Some(true),
                ..Default::default()
            },
            "windows",
        );
        let win_wire = wire(&win_answer);
        assert_eq!(win_wire["platform"], "windows");
        assert_eq!(win_wire["state"], "ready");
        assert_eq!(win_wire["accessibility"], "unknown");
        assert_eq!(win_wire["screenRecording"], "unknown");
        assert_eq!(win_wire["needsRestart"], false);
        assert!(
            !win_wire["panes"]["accessibility"]["url"]
                .as_str()
                .unwrap()
                .contains("x-apple")
        );

        let linux_status: PermissionStatus = serde_json::from_value(json!({
            "x11": true,
            "wayland": true,
            "wayland_enabled": true,
            "atspi": true,
            "portal_capture": true
        }))
        .unwrap();
        let linux_answer = answer_with_meta_for_os(
            &Probe::Answered(linux_status),
            &HostTcc::NotApplicable,
            124,
            &StatusMeta {
                enabled: Some(true),
                ..Default::default()
            },
            "linux",
        );
        let linux_wire = wire(&linux_answer);
        assert_eq!(linux_wire["platform"], "linux");
        assert_eq!(linux_wire["state"], "ready");
        assert_eq!(linux_wire["accessibility"], "unknown");
        assert_eq!(linux_wire["screenRecording"], "unknown");
        assert_eq!(linux_wire["needsRestart"], false);
        assert!(
            !linux_wire["panes"]["accessibility"]["url"]
                .as_str()
                .unwrap()
                .contains("x-apple")
        );
    }

    #[test]
    fn windows_secure_desktop_and_non_macos_needs_restart_and_copy_isolation() {
        let win_status: PermissionStatus = serde_json::from_value(json!({
            "elevated": false,
            "uia": true,
            "inputDesktop": "Winlogon",
            "connectState": "active"
        }))
        .unwrap();
        let preflight = super::super::permissions::probe_windows_preflight_with_status(
            None,
            None,
            win_status.windows.as_deref(),
        );
        assert!(preflight.secure_desktop);
        let answer = answer_with_meta_for_os(
            &Probe::Answered(win_status),
            &HostTcc::NotApplicable,
            500,
            &StatusMeta {
                enabled: Some(true),
                secure_desktop: preflight.secure_desktop,
                platform_preflight: Some(preflight),
                ..Default::default()
            },
            "windows",
        );
        let serialized = serde_json::to_string(&wire(&answer)).unwrap();
        assert_eq!(answer.state, ComputerUseReadiness::DriverUnavailable);
        assert_eq!(answer.needs_restart, Some(false));
        assert!(
            !serialized.contains("macOS")
                && !serialized.contains("System Settings")
                && !serialized.contains("x-apple.systempreferences"),
            "Windows answer leaked macOS copy: {serialized}"
        );
        assert!(
            answer
                .diagnostic_reason
                .as_deref()
                .unwrap_or("")
                .contains("Winlogon")
        );

        // Even with a macOS-shaped missing ScreenRecording status evaluated under Windows/Linux,
        // `needs_restart` stays false and copy stays non-macOS.
        for os in ["windows", "linux"] {
            let mut missing_sr = status(true, false, 500);
            missing_sr.input_monitoring = Some(false);
            let ans = answer_with_meta_for_os(
                &Probe::Answered(missing_sr),
                &HostTcc::NotApplicable,
                501,
                &StatusMeta {
                    enabled: Some(true),
                    ..Default::default()
                },
                os,
            );
            assert_eq!(ans.needs_restart, Some(false));
            let s = serde_json::to_string(&wire(&ans)).unwrap();
            assert!(!s.contains("macOS"), "{os}: {s}");
            assert!(!s.contains("System Settings"), "{os}: {s}");
            assert!(!s.contains("x-apple.systempreferences"), "{os}: {s}");
        }
    }

    /// The real driver answers the probe (its manifest allows check_permissions alone). From a
    /// terminal or an agent shell the host is not a GOAT app, so the state is identity_unverified;
    /// inside GOAT 2 (Dev) it is ready or permission_missing.
    #[tokio::test]
    #[ignore = "real macOS driver: needs GOAT2_CUA_DRIVER (scripts/fetch-cua-driver.sh)"]
    async fn the_real_driver_answers_the_probe() {
        let dir = tempfile::tempdir().unwrap();
        let launch = launch_for(dir.path()).expect("set GOAT2_CUA_DRIVER");
        let p = read(Some(launch)).await;
        eprintln!("{}", serde_json::to_string(&p).unwrap());
        assert_ne!(p.state, ComputerUseReadiness::DriverUnavailable);
        wire(&p);
    }

    #[tokio::test]
    async fn host_tcc_cache_never_pins_unlinked_bundle_and_rechecks_positive_path() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let cache = HostTccCache::new();
        let probes = Arc::new(AtomicUsize::new(0));

        // 1. UnlinkedBundle is never cached permanently.
        let p1 = Arc::clone(&probes);
        let first = cache
            .get_or_probe(
                move || {
                    p1.fetch_add(1, Ordering::SeqCst);
                    (
                        HostTcc::UnlinkedBundle {
                            pid: 77,
                            last_errno: 2,
                        },
                        None,
                    )
                },
                |_| Some((1, 100)),
            )
            .await;
        assert_eq!(
            first,
            HostTcc::UnlinkedBundle {
                pid: 77,
                last_errno: 2
            }
        );

        let p2 = Arc::clone(&probes);
        let second = cache
            .get_or_probe(
                move || {
                    p2.fetch_add(1, Ordering::SeqCst);
                    (
                        HostTcc::Responsible {
                            pid: 77,
                            bundle_id: Some("si.goat.goat2".into()),
                            team_id: Some("U9ATA49N28".into()),
                        },
                        Some(ExeIdentity {
                            path: std::path::PathBuf::from(
                                "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2",
                            ),
                            dev_ino: Some((1, 100)),
                        }),
                    )
                },
                |_| Some((1, 100)),
            )
            .await;
        assert_eq!(probes.load(Ordering::SeqCst), 2);
        assert!(matches!(
            second,
            HostTcc::Responsible {
                bundle_id: Some(_),
                ..
            }
        ));

        // 2. While path still matches (dev, ino) on disk, positive Responsible answer is reused without re-probing.
        let p3 = Arc::clone(&probes);
        let third = cache
            .get_or_probe(
                move || {
                    p3.fetch_add(1, Ordering::SeqCst);
                    (HostTcc::Unknown, None)
                },
                |_| Some((1, 100)),
            )
            .await;
        assert_eq!(probes.load(Ordering::SeqCst), 2);
        assert_eq!(third, second);

        // 3. Atomic bundle swap (same pathname, NEW inode (1, 200)) invalidates cache and re-probes!
        let p4 = Arc::clone(&probes);
        let swapped = cache
            .get_or_probe(
                move || {
                    p4.fetch_add(1, Ordering::SeqCst);
                    (
                        HostTcc::UnlinkedBundle {
                            pid: 77,
                            last_errno: 2,
                        },
                        None,
                    )
                },
                |_| Some((1, 200)),
            )
            .await;
        assert_eq!(probes.load(Ordering::SeqCst), 3);
        assert_eq!(
            swapped,
            HostTcc::UnlinkedBundle {
                pid: 77,
                last_errno: 2
            }
        );

        // 4. Unlinked executable (None / ENOENT) also re-probes cleanly.
        let p5 = Arc::clone(&probes);
        let fourth = cache
            .get_or_probe(
                move || {
                    p5.fetch_add(1, Ordering::SeqCst);
                    (
                        HostTcc::UnlinkedBundle {
                            pid: 77,
                            last_errno: 2,
                        },
                        None,
                    )
                },
                |_| None,
            )
            .await;
        assert_eq!(probes.load(Ordering::SeqCst), 4);
        assert_eq!(
            fourth,
            HostTcc::UnlinkedBundle {
                pid: 77,
                last_errno: 2
            }
        );

        // 4. answer_with_meta_for_os emits honest update-restart guidance, never terminal copy.
        let perm_status: PermissionStatus = serde_json::from_value(json!({
            "accessibility": true,
            "screen_recording": true,
            "source": { "attribution": "host", "embedded": true, "pid": 88, "responsible_pid": 77 }
        }))
        .unwrap();
        let ans = answer_with_meta_for_os(
            &Probe::Answered(perm_status),
            &fourth,
            100,
            &StatusMeta::default(),
            "macos",
        );
        assert_eq!(ans.state, ComputerUseReadiness::IdentityUnverified);
        let step = ans.next_step.expect("next_step present");
        assert!(step.contains("updated or moved on disk"));
        assert!(step.contains("Quit and reopen"));
        assert!(!step.contains("terminal"));
    }
}

#[cfg(test)]
#[path = "status_driver_tests.rs"]
mod driver_tests;
