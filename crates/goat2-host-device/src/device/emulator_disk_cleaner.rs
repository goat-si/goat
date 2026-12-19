//! Opt-in cleaner for iOS Simulators and Android emulators (AVDs) nobody has used for 30 days.
//!
//! Off by default. When a person turns it on, a run is a dry run unless they ask for deletion with
//! `dry_run: false`, and every run reports each device it saw with what it did (or would do) and why.
//!
//! Safety rules (fail closed: anything unknown keeps the device):
//! - Names starting with `GOAT Dev` and the shared AVD `goat-dev` are never touched.
//! - A Simulator is eligible only in state `Shutdown` with a parseable RFC 3339 `lastBootedAt` at
//!   least [UNUSED_DEVICE_THRESHOLD] before the injected clock. No timestamp means keep.
//! - An AVD is eligible only when adb names every running emulator and none of them is this AVD,
//!   its folder holds no `*.lock` entry, and the newest modification time among the files in its
//!   folder is at least the threshold old. When adb discovery fails or any running emulator's AVD
//!   name cannot be read, the whole Android platform is skipped: the existing device listing falls
//!   back to the adb serial for an unreadable name, so it cannot prove an AVD is stopped.
//! - A failed or incomplete discovery means no deletion on that platform.
//! - Right before each delete the platform is listed again and every rule is applied again; if
//!   anything changed the device is skipped. A refused or failed delete is reported, never retried.
//!
//! Residual race: a device started by another program (or another GOAT action) after the final
//! re-check and before the platform tool deletes it is not caught here. For Simulators the cleaner
//! relies on the Simulator tool refusing to delete a device that is not shut down; the AVD tool has
//! no such guard, so an emulator launched inside that short window can lose its AVD while it starts.
//!
//! Reachability: nothing in the product calls [DeviceService::clean_unused_devices] yet; only its
//! service-level test does, so no person (and no agent) can run the cleaner today. Making it
//! reachable needs, in a later slice with its own contract review:
//! 1. A person-only host route next to `/api/device/erase` in `device/proxy.rs` (for example
//!    `POST /api/device/cleanup-unused`) whose request and report types live in
//!    `packages/contracts/src/hubDeviceRoutes.ts`. A request without an explicit `dryRun: false`
//!    is a dry run.
//! 2. No agent path: no entry in `packages/contracts/src/agentSurface/entries/device.ts` and no
//!    case in the MCP device dispatch, and no background or scheduled run.
//! 3. A persisted opt-in, off by default, on the Devices Settings page
//!    (`apps/web/src/settings/DevicesSettingsPage.tsx`): turning it on shows a preview (dry run)
//!    with each device's action and reason, and deletion runs only after the person confirms that
//!    list. Its strings go into every `settings.devices` translation.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;
#[cfg(test)]
use std::time::UNIX_EPOCH;
use std::time::{Duration, SystemTime};

use tokio::sync::Mutex as AsyncMutex;

#[path = "emulator_disk_cleaner_probe.rs"]
mod probe;

#[cfg(test)]
use self::probe::RefusingToolRunner;
#[cfg(test)]
use self::probe::inspect_avd_folder;
use self::probe::{
    AvdRow, ExactTimestamp, SimulatorRow, parse_adb_serials_strict, parse_avd_list,
    parse_emu_avd_name, parse_rfc3339, parse_rfc3339_exact, parse_simulator_list, valid_avd_name,
};
pub use self::probe::{SystemAvdFolderView, SystemCleanupToolRunner};
use super::DeviceService;
use super::operations::{is_android_emulator_serial, validate_simulator_uuid};

/// A device counts as unused once its last use is at least this old (inclusive).
pub const UNUSED_DEVICE_THRESHOLD: Duration = Duration::from_secs(30 * SECS_PER_DAY);
/// Shared Simulators (`GOAT Dev iPhone`, `GOAT Dev iPad`) start with this prefix.
pub const PROTECTED_NAME_PREFIX: &str = "GOAT Dev";
/// The one shared Android AVD.
pub const SHARED_AVD_NAME: &str = "goat-dev";

const SECS_PER_DAY: u64 = 24 * 60 * 60;
const TOOL_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_AVD_FOLDER_ENTRIES: usize = 200_000;
const MAX_DETAIL_CHARS: usize = 400;

/// Whether a device name is one of the shared development devices the cleaner never removes.
pub fn is_protected_device_name(name: &str) -> bool {
    name.starts_with(PROTECTED_NAME_PREFIX) || name == SHARED_AVD_NAME
}

/// What a person asked for. [Default] is the opt-in off and, once on, a dry run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnusedDeviceCleanupRequest {
    /// The person's opt-in. A disabled request runs no tool at all.
    pub enabled: bool,
    /// Report only. Deletion needs `dry_run: false`.
    pub dry_run: bool,
}

impl Default for UnusedDeviceCleanupRequest {
    fn default() -> Self {
        Self {
            enabled: false,
            dry_run: true,
        }
    }
}

impl UnusedDeviceCleanupRequest {
    /// Opted in, report only.
    pub const fn preview() -> Self {
        Self {
            enabled: true,
            dry_run: true,
        }
    }

    /// Opted in and explicitly asking for deletion.
    pub const fn delete_unused() -> Self {
        Self {
            enabled: true,
            dry_run: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CleanupPlatform {
    IosSimulator,
    AndroidEmulator,
}

/// The platform tools the cleaner runs, always without a shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CleanupTool {
    /// `xcrun simctl <args>`
    Simctl,
    /// `adb <args>`
    Adb,
    /// The Android SDK's `avdmanager <args>`
    AvdManager,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ToolOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs the platform tools; tests inject a fake.
#[async_trait::async_trait]
pub trait CleanupToolRunner: Send + Sync {
    /// `Err` when the tool could not start or did not finish in time.
    async fn run(&self, tool: CleanupTool, args: &[&str]) -> Result<ToolOutput, String>;
}

/// What the cleaner needs to know about one AVD folder.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AvdFolderSnapshot {
    /// Newest modification time among the files in the folder; `None` when it holds no file.
    pub newest_modified: Option<SystemTime>,
    /// Folder-relative paths of entries named `*.lock` (an emulator holds these while it runs).
    pub lock_entries: Vec<String>,
}

/// Reads AVD folders; tests inject a fake.
pub trait AvdFolderView: Send + Sync {
    fn inspect(&self, folder: &Path) -> Result<AvdFolderSnapshot, String>;
}

pub type CleanupClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupAction {
    /// Dry run: this device would be deleted.
    WouldRemove,
    Removed,
    Kept,
    /// Eligible at first, but the check right before deletion did not confirm it.
    Skipped,
    /// The platform tool refused or failed the delete (not retried).
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupReason {
    UnusedFor { days: u64 },
    ProtectedName,
    InvalidIdentifier,
    NotShutDown { state: String },
    RunningEmulator { serial: String },
    LockFilePresent { entries: Vec<String> },
    UnknownLastUse,
    RecentlyUsed { days: u64 },
    AvdNotLoadable,
    FolderUnreadable { detail: String },
    ChangedBeforeDelete { detail: String },
    RecheckFailed { detail: String },
    DeleteFailed { detail: String },
}

impl fmt::Display for CleanupReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnusedFor { days } => write!(f, "unused for {days} days"),
            Self::ProtectedName => f.write_str("shared development device"),
            Self::InvalidIdentifier => f.write_str("identifier is not a single device"),
            Self::NotShutDown { state } => write!(f, "not shut down (state {state})"),
            Self::RunningEmulator { serial } => write!(f, "running as {serial}"),
            Self::LockFilePresent { entries } => {
                write!(f, "lock file present ({})", entries.join(", "))
            }
            Self::UnknownLastUse => f.write_str("last use unknown"),
            Self::RecentlyUsed { days } => write!(f, "used {days} days ago"),
            Self::AvdNotLoadable => f.write_str("the AVD tool could not load it"),
            Self::FolderUnreadable { detail } => write!(f, "folder unreadable: {detail}"),
            Self::ChangedBeforeDelete { detail } => write!(f, "changed before delete: {detail}"),
            Self::RecheckFailed { detail } => write!(f, "re-check failed: {detail}"),
            Self::DeleteFailed { detail } => write!(f, "delete failed: {detail}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCleanupEntry {
    pub platform: CleanupPlatform,
    /// Simulator UDID or AVD name: the identifier the delete command takes.
    pub id: String,
    pub name: String,
    pub last_used: Option<SystemTime>,
    pub action: CleanupAction,
    pub reason: CleanupReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformSkipReason {
    DiscoveryFailed { step: &'static str, detail: String },
    UnresolvedRunningEmulator { serial: String, detail: String },
}

impl fmt::Display for PlatformSkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DiscoveryFailed { step, detail } => write!(f, "{step} failed: {detail}"),
            Self::UnresolvedRunningEmulator { serial, detail } => write!(
                f,
                "cannot tell which AVD the running emulator {serial} uses ({detail})"
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformCleanupReport {
    pub platform: CleanupPlatform,
    /// `Some` when nothing on this platform was considered for deletion.
    pub skipped: Option<PlatformSkipReason>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnusedDeviceCleanupReport {
    pub enabled: bool,
    pub dry_run: bool,
    pub threshold: Duration,
    pub platforms: Vec<PlatformCleanupReport>,
    pub devices: Vec<DeviceCleanupEntry>,
}

impl UnusedDeviceCleanupReport {
    fn new(request: UnusedDeviceCleanupRequest) -> Self {
        Self {
            enabled: request.enabled,
            dry_run: request.dry_run,
            threshold: UNUSED_DEVICE_THRESHOLD,
            platforms: Vec::new(),
            devices: Vec::new(),
        }
    }

    pub fn entry(&self, platform: CleanupPlatform, id: &str) -> Option<&DeviceCleanupEntry> {
        self.devices
            .iter()
            .find(|d| d.platform == platform && d.id == id)
    }

    pub fn platform(&self, platform: CleanupPlatform) -> Option<&PlatformCleanupReport> {
        self.platforms.iter().find(|p| p.platform == platform)
    }

    /// Identifiers with `action`, in report order.
    pub fn ids_with(&self, action: CleanupAction) -> Vec<&str> {
        self.devices
            .iter()
            .filter(|d| d.action == action)
            .map(|d| d.id.as_str())
            .collect()
    }
}

/// The cleaner: platform tools, AVD folders and the clock are injected so tests use fakes only.
pub struct UnusedDeviceCleaner {
    runner: Arc<dyn CleanupToolRunner>,
    folders: Arc<dyn AvdFolderView>,
    clock: CleanupClock,
    /// One run at a time, so two runs never race each other's deletes.
    run_lock: AsyncMutex<()>,
}

/// Outcome of judging one device against the rules.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    Eligible { days: u64 },
    Keep(CleanupReason),
}

/// Outcome of the check right before a delete.
enum Recheck {
    Unchanged,
    Changed(String),
    Failed(String),
}

struct AndroidView {
    avds: Vec<AvdRow>,
    /// AVD name -> adb serial of every running emulator.
    running: BTreeMap<String, String>,
}

impl UnusedDeviceCleaner {
    pub fn new(
        runner: Arc<dyn CleanupToolRunner>,
        folders: Arc<dyn AvdFolderView>,
        clock: CleanupClock,
    ) -> Self {
        Self {
            runner,
            folders,
            clock,
            run_lock: AsyncMutex::new(()),
        }
    }

    /// The real platform tools, folders and clock.
    pub fn system() -> Self {
        Self::new(
            Arc::new(SystemCleanupToolRunner),
            Arc::new(SystemAvdFolderView),
            Arc::new(SystemTime::now),
        )
    }

    /// Unit-test default for [DeviceService]: every tool call fails, so a test that forgets to
    /// inject a fake can never reach a real Simulator or AVD.
    #[cfg(test)]
    pub(crate) fn refusing_tools() -> Self {
        Self::new(
            Arc::new(RefusingToolRunner),
            Arc::new(RefusingToolRunner),
            Arc::new(|| UNIX_EPOCH),
        )
    }

    pub async fn run(&self, request: UnusedDeviceCleanupRequest) -> UnusedDeviceCleanupReport {
        let mut report = UnusedDeviceCleanupReport::new(request);
        if !request.enabled {
            return report;
        }
        let _one_run = self.run_lock.lock().await;
        let now = (self.clock)();
        self.clean_simulators(request.dry_run, now, &mut report)
            .await;
        self.clean_emulators(request.dry_run, now, &mut report)
            .await;
        report
    }

    async fn run_checked(
        &self,
        tool: CleanupTool,
        args: &[&str],
        step: &'static str,
    ) -> Result<String, PlatformSkipReason> {
        let failed = |detail| PlatformSkipReason::DiscoveryFailed { step, detail };
        let out = self.runner.run(tool, args).await.map_err(failed)?;
        if !out.success {
            return Err(failed(failure_text(&out)));
        }
        Ok(out.stdout)
    }

    async fn delete(&self, tool: CleanupTool, args: &[&str]) -> Result<(), String> {
        let out = self.runner.run(tool, args).await?;
        if out.success {
            Ok(())
        } else {
            Err(failure_text(&out))
        }
    }

    // ---- iOS Simulators ----

    async fn list_simulators(&self) -> Result<Vec<SimulatorRow>, PlatformSkipReason> {
        let step = "listing Simulators";
        let stdout = self
            .run_checked(CleanupTool::Simctl, &["list", "devices", "--json"], step)
            .await?;
        parse_simulator_list(&stdout)
            .map_err(|detail| PlatformSkipReason::DiscoveryFailed { step, detail })
    }

    async fn clean_simulators(
        &self,
        dry_run: bool,
        now: SystemTime,
        report: &mut UnusedDeviceCleanupReport,
    ) {
        let platform = CleanupPlatform::IosSimulator;
        let rows = match self.list_simulators().await {
            Ok(rows) => rows,
            Err(skip) => {
                report.platforms.push(PlatformCleanupReport {
                    platform,
                    skipped: Some(skip),
                });
                return;
            }
        };
        report.platforms.push(PlatformCleanupReport {
            platform,
            skipped: None,
        });
        let mut halted: Option<String> = None;
        for row in rows {
            let (action, reason) = match judge_simulator(&row, now) {
                Verdict::Keep(reason) => (CleanupAction::Kept, reason),
                Verdict::Eligible { days } if dry_run => (
                    CleanupAction::WouldRemove,
                    CleanupReason::UnusedFor { days },
                ),
                Verdict::Eligible { days } => match &halted {
                    Some(detail) => (
                        CleanupAction::Skipped,
                        CleanupReason::RecheckFailed {
                            detail: detail.clone(),
                        },
                    ),
                    None => match self.recheck_simulator(&row, now).await {
                        Recheck::Unchanged => {
                            match self
                                .delete(CleanupTool::Simctl, &["delete", &row.udid])
                                .await
                            {
                                Ok(()) => {
                                    (CleanupAction::Removed, CleanupReason::UnusedFor { days })
                                }
                                Err(detail) => (
                                    CleanupAction::Failed,
                                    CleanupReason::DeleteFailed { detail },
                                ),
                            }
                        }
                        Recheck::Changed(detail) => (
                            CleanupAction::Skipped,
                            CleanupReason::ChangedBeforeDelete { detail },
                        ),
                        Recheck::Failed(detail) => {
                            // Discovery no longer works: delete nothing more on this platform.
                            halted = Some(detail.clone());
                            (
                                CleanupAction::Skipped,
                                CleanupReason::RecheckFailed { detail },
                            )
                        }
                    },
                },
            };
            report.devices.push(DeviceCleanupEntry {
                platform,
                last_used: row.last_booted_at.as_deref().and_then(parse_rfc3339),
                id: row.udid,
                name: row.name,
                action,
                reason,
            });
        }
    }

    async fn recheck_simulator(&self, row: &SimulatorRow, now: SystemTime) -> Recheck {
        let rows = match self.list_simulators().await {
            Ok(rows) => rows,
            Err(skip) => return Recheck::Failed(skip.to_string()),
        };
        let Some(current) = rows.iter().find(|r| r.udid == row.udid) else {
            return Recheck::Changed("no longer listed".to_owned());
        };
        if current.state != row.state {
            return Recheck::Changed(format!("state is now {}", current.state));
        }
        if current != row {
            return Recheck::Changed("name or last boot time changed".to_owned());
        }
        match judge_simulator(current, now) {
            Verdict::Eligible { .. } => Recheck::Unchanged,
            Verdict::Keep(reason) => Recheck::Changed(reason.to_string()),
        }
    }

    // ---- Android emulators (AVDs) ----

    async fn discover_android(&self) -> Result<AndroidView, PlatformSkipReason> {
        let step = "listing AVDs";
        let stdout = self
            .run_checked(CleanupTool::AvdManager, &["list", "avd"], step)
            .await?;
        let avds = parse_avd_list(&stdout)
            .map_err(|detail| PlatformSkipReason::DiscoveryFailed { step, detail })?;
        let running = self.running_emulators().await?;
        Ok(AndroidView { avds, running })
    }

    /// Every running emulator adb knows, by AVD name. A listing that is not read in full (missing
    /// header, truncated or unknown line) or any emulator whose AVD name cannot be read fails the
    /// whole discovery: an unknown emulator could be running any AVD.
    async fn running_emulators(&self) -> Result<BTreeMap<String, String>, PlatformSkipReason> {
        let step = "listing running emulators";
        let stdout = self
            .run_checked(CleanupTool::Adb, &["devices"], step)
            .await?;
        let serials = parse_adb_serials_strict(&stdout)
            .map_err(|detail| PlatformSkipReason::DiscoveryFailed { step, detail })?;
        let mut running = BTreeMap::new();
        for serial in serials.into_iter().filter(|s| may_be_emulator(s)) {
            let name = self.running_avd_name(&serial).await.map_err(|detail| {
                PlatformSkipReason::UnresolvedRunningEmulator {
                    serial: serial.clone(),
                    detail,
                }
            })?;
            running.insert(name, serial);
        }
        Ok(running)
    }

    async fn running_avd_name(&self, serial: &str) -> Result<String, String> {
        let out = self
            .runner
            .run(CleanupTool::Adb, &["-s", serial, "emu", "avd", "name"])
            .await?;
        if !out.success {
            return Err(failure_text(&out));
        }
        parse_emu_avd_name(&out.stdout)
    }

    async fn clean_emulators(
        &self,
        dry_run: bool,
        now: SystemTime,
        report: &mut UnusedDeviceCleanupReport,
    ) {
        let platform = CleanupPlatform::AndroidEmulator;
        let view = match self.discover_android().await {
            Ok(view) => view,
            Err(skip) => {
                report.platforms.push(PlatformCleanupReport {
                    platform,
                    skipped: Some(skip),
                });
                return;
            }
        };
        report.platforms.push(PlatformCleanupReport {
            platform,
            skipped: None,
        });
        let mut halted: Option<String> = None;
        for row in &view.avds {
            let (snapshot, verdict) = self.judge_avd(row, &view.running, now);
            let last_used = snapshot.as_ref().and_then(|s| s.newest_modified);
            let (action, reason) = match (verdict, snapshot) {
                (Verdict::Keep(reason), _) => (CleanupAction::Kept, reason),
                (Verdict::Eligible { days }, _) if dry_run => (
                    CleanupAction::WouldRemove,
                    CleanupReason::UnusedFor { days },
                ),
                (Verdict::Eligible { days }, snapshot) => match (&halted, snapshot) {
                    (Some(detail), _) => (
                        CleanupAction::Skipped,
                        CleanupReason::RecheckFailed {
                            detail: detail.clone(),
                        },
                    ),
                    (None, None) => (CleanupAction::Kept, CleanupReason::UnknownLastUse),
                    (None, Some(snapshot)) => match self.recheck_avd(row, &snapshot, now).await {
                        Recheck::Unchanged => match self
                            .delete(CleanupTool::AvdManager, &["delete", "avd", "-n", &row.name])
                            .await
                        {
                            Ok(()) => (CleanupAction::Removed, CleanupReason::UnusedFor { days }),
                            Err(detail) => (
                                CleanupAction::Failed,
                                CleanupReason::DeleteFailed { detail },
                            ),
                        },
                        Recheck::Changed(detail) => (
                            CleanupAction::Skipped,
                            CleanupReason::ChangedBeforeDelete { detail },
                        ),
                        Recheck::Failed(detail) => {
                            halted = Some(detail.clone());
                            (
                                CleanupAction::Skipped,
                                CleanupReason::RecheckFailed { detail },
                            )
                        }
                    },
                },
            };
            report.devices.push(DeviceCleanupEntry {
                platform,
                id: row.name.clone(),
                name: row.name.clone(),
                last_used,
                action,
                reason,
            });
        }
    }

    /// Applies every AVD rule. The folder is read only when the cheaper rules have not decided.
    fn judge_avd(
        &self,
        row: &AvdRow,
        running: &BTreeMap<String, String>,
        now: SystemTime,
    ) -> (Option<AvdFolderSnapshot>, Verdict) {
        let keep = |reason| (None, Verdict::Keep(reason));
        if is_protected_device_name(&row.name) {
            return keep(CleanupReason::ProtectedName);
        }
        if !valid_avd_name(&row.name) {
            return keep(CleanupReason::InvalidIdentifier);
        }
        if !row.loadable {
            return keep(CleanupReason::AvdNotLoadable);
        }
        if let Some(serial) = running.get(&row.name) {
            return keep(CleanupReason::RunningEmulator {
                serial: serial.clone(),
            });
        }
        let snapshot = match self.folders.inspect(&row.folder) {
            Ok(snapshot) => snapshot,
            Err(detail) => return keep(CleanupReason::FolderUnreadable { detail }),
        };
        if !snapshot.lock_entries.is_empty() {
            let entries = snapshot.lock_entries.clone();
            return (
                Some(snapshot),
                Verdict::Keep(CleanupReason::LockFilePresent { entries }),
            );
        }
        let verdict = judge_age(snapshot.newest_modified, now);
        (Some(snapshot), verdict)
    }

    async fn recheck_avd(
        &self,
        row: &AvdRow,
        snapshot: &AvdFolderSnapshot,
        now: SystemTime,
    ) -> Recheck {
        let view = match self.discover_android().await {
            Ok(view) => view,
            Err(skip) => return Recheck::Failed(skip.to_string()),
        };
        let Some(current) = view.avds.iter().find(|r| r.name == row.name) else {
            return Recheck::Changed("no longer listed".to_owned());
        };
        if current != row {
            return Recheck::Changed("its folder or load state changed".to_owned());
        }
        match self.judge_avd(current, &view.running, now) {
            (Some(current), Verdict::Eligible { .. }) if &current == snapshot => Recheck::Unchanged,
            (Some(_), Verdict::Eligible { .. }) => {
                Recheck::Changed("files in its folder changed".to_owned())
            }
            (_, Verdict::Keep(reason)) => Recheck::Changed(reason.to_string()),
            (None, Verdict::Eligible { .. }) => Recheck::Changed("folder not read".to_owned()),
        }
    }
}

fn judge_simulator(row: &SimulatorRow, now: SystemTime) -> Verdict {
    if is_protected_device_name(&row.name) {
        return Verdict::Keep(CleanupReason::ProtectedName);
    }
    if validate_simulator_uuid(&row.udid).is_err() {
        return Verdict::Keep(CleanupReason::InvalidIdentifier);
    }
    if row.state != "Shutdown" {
        return Verdict::Keep(CleanupReason::NotShutDown {
            state: row.state.clone(),
        });
    }
    judge_exact_age(
        row.last_booted_at.as_deref().and_then(parse_rfc3339_exact),
        ExactTimestamp::from_system_time(now),
    )
}

/// Unknown last use keeps the device; a last use in the future counts as used just now.
fn judge_age(last_used: Option<SystemTime>, now: SystemTime) -> Verdict {
    judge_exact_age(
        last_used.map(ExactTimestamp::from_system_time),
        ExactTimestamp::from_system_time(now),
    )
}

/// Platform-independent nanosecond age comparison so sub-100 ns timestamps are never truncated
/// earlier on Windows (`FILETIME` 100 ns `SystemTime` resolution).
fn judge_exact_age(last_used: Option<ExactTimestamp>, now: ExactTimestamp) -> Verdict {
    let Some(last_used) = last_used else {
        return Verdict::Keep(CleanupReason::UnknownLastUse);
    };
    let Some(age_nanos) = now.as_nanos().checked_sub(last_used.as_nanos()) else {
        return Verdict::Keep(CleanupReason::RecentlyUsed { days: 0 });
    };
    if age_nanos < 0 {
        return Verdict::Keep(CleanupReason::RecentlyUsed { days: 0 });
    }
    let threshold_nanos = i128::from(UNUSED_DEVICE_THRESHOLD.as_secs()) * 1_000_000_000
        + i128::from(UNUSED_DEVICE_THRESHOLD.subsec_nanos());
    let days =
        u64::try_from(age_nanos / 1_000_000_000 / i128::from(SECS_PER_DAY)).unwrap_or(u64::MAX);
    if age_nanos >= threshold_nanos {
        Verdict::Eligible { days }
    } else {
        Verdict::Keep(CleanupReason::RecentlyUsed { days })
    }
}

fn may_be_emulator(serial: &str) -> bool {
    // An emulator attached over loopback TCP is treated as an emulator too: if its AVD name cannot
    // be read, Android is skipped rather than guessing that it is a phone.
    is_android_emulator_serial(serial)
        || serial.starts_with("127.0.0.1:")
        || serial.starts_with("localhost:")
}

fn failure_text(out: &ToolOutput) -> String {
    let text = [out.stderr.trim(), out.stdout.trim()]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or("exited with a failure status");
    text.chars().take(MAX_DETAIL_CHARS).collect()
}

impl DeviceService {
    /// Runs the opt-in unused Simulator and emulator cleaner. A request with `enabled: false` (the
    /// default) runs no tool; an enabled request is a dry run unless `dry_run` is false.
    pub async fn clean_unused_devices(
        &self,
        request: UnusedDeviceCleanupRequest,
    ) -> UnusedDeviceCleanupReport {
        let cleaner = self
            .unused_device_cleaner
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        cleaner.run(request).await
    }

    /// Replace the cleaner's platform tools, folders and clock (tests: fakes).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_unused_device_cleaner_for_test(&self, cleaner: UnusedDeviceCleaner) {
        *self
            .unused_device_cleaner
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Arc::new(cleaner);
    }
}

#[cfg(test)]
#[path = "emulator_disk_cleaner_tests.rs"]
mod tests;
