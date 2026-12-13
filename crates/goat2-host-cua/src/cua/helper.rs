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
#[cfg(test)]
use super::permissions::GOAT_DEVELOPER_ID_TEAM;
use super::permissions::{
    BundleTrustMode, CodeSignatureInfo, GatekeeperAssessment, GatekeeperPolicy,
    evaluate_goat_signature, is_valid_cdhash, mode_for_enclosing_app, required_goat_requirement,
};
#[cfg(any(target_os = "macos", test))]
use super::pin;

mod install;
mod installer_ops;
mod peer_lock;
mod probe;
mod resolution_cache;
mod resolve;
mod service_client;
mod service_manager;
mod upgrade_journal;
mod version_floor;

pub use self::install::*;
pub use self::installer_ops::*;
pub use self::peer_lock::*;
pub use self::probe::*;
pub use self::resolution_cache::*;
pub use self::resolve::*;
pub use self::service_client::*;
pub use self::service_manager::*;
pub use self::version_floor::*;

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

#[cfg(test)]
mod tests;
