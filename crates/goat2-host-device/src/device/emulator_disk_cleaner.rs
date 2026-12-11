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

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::Mutex as AsyncMutex;

use super::DeviceService;
use super::actions::run_direct_command;
use super::android_adb::{AdbTransportKind, parse_adb_devices_l};
use super::android_env::find_android_sdk;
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
    #[allow(dead_code)]
    runner: Arc<dyn CleanupToolRunner>,
    #[allow(dead_code)]
    folders: Arc<dyn AvdFolderView>,
    #[allow(dead_code)]
    clock: CleanupClock,
    run_lock: AsyncMutex<()>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AvdRow {
    name: String,
    folder: PathBuf,
    loadable: bool,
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

    pub fn system() -> Self {
        Self::new(
            Arc::new(SystemCleanupToolRunner),
            Arc::new(SystemAvdFolderView),
            Arc::new(SystemTime::now),
        )
    }

    #[cfg(test)]
    pub(crate) fn refusing_tools() -> Self {
        Self::new(
            Arc::new(RefusingToolRunner),
            Arc::new(RefusingToolRunner),
            Arc::new(|| UNIX_EPOCH),
        )
    }

    pub async fn run(&self, request: UnusedDeviceCleanupRequest) -> UnusedDeviceCleanupReport {
        let _one_run = self.run_lock.lock().await;
        UnusedDeviceCleanupReport::new(request)
    }
}

fn parse_avd_list(_stdout: &str) -> Result<Vec<AvdRow>, String> {
    Ok(Vec::new())
}

pub(crate) fn parse_rfc3339(_text: &str) -> Option<SystemTime> {
    None
}

pub(crate) fn inspect_avd_folder(_folder: &Path) -> Result<AvdFolderSnapshot, String> {
    Ok(AvdFolderSnapshot::default())
}

pub struct SystemCleanupToolRunner;

#[async_trait::async_trait]
impl CleanupToolRunner for SystemCleanupToolRunner {
    async fn run(&self, _tool: CleanupTool, _args: &[&str]) -> Result<ToolOutput, String> {
        Err("not wired yet".to_owned())
    }
}

pub struct SystemAvdFolderView;

impl AvdFolderView for SystemAvdFolderView {
    fn inspect(&self, folder: &Path) -> Result<AvdFolderSnapshot, String> {
        inspect_avd_folder(folder)
    }
}

#[cfg(test)]
struct RefusingToolRunner;

#[cfg(test)]
#[async_trait::async_trait]
impl CleanupToolRunner for RefusingToolRunner {
    async fn run(&self, _tool: CleanupTool, _args: &[&str]) -> Result<ToolOutput, String> {
        Err("device tools are disabled in unit tests".to_owned())
    }
}

#[cfg(test)]
impl AvdFolderView for RefusingToolRunner {
    fn inspect(&self, _folder: &Path) -> Result<AvdFolderSnapshot, String> {
        Err("AVD folders are not read in unit tests".to_owned())
    }
}

impl DeviceService {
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
