//! What a stray scan and a cleanup answer. None of it carries a raw command line.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Classification for why an orphaned server process is considered stray.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrayReason {
    HomeDeleted,
    TemporaryHome,
}

impl StrayReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HomeDeleted => "home_deleted",
            Self::TemporaryHome => "temporary_home",
        }
    }
}

/// Internal process-table row parsed from `ps`.
///
/// Intentionally does not implement `Serialize`, and its `Debug` representation masks `command`
/// so raw process arguments can never leak into logs or wire payloads.
#[derive(Clone, PartialEq, Eq)]
pub struct ProcessRow {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub started_at_ms: i64,
    pub command: String,
}

impl fmt::Debug for ProcessRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProcessRow")
            .field("pid", &self.pid)
            .field("ppid", &self.ppid)
            .field("uid", &self.uid)
            .field("started_at_ms", &self.started_at_ms)
            .field("command", &"<redacted>")
            .finish()
    }
}

/// Sanitized descriptor of one detected stray server process (never contains raw argv).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StrayProcess {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub started_at: String,
    pub started_at_ms: i64,
    pub base_dir: String,
    pub age_ms: u64,
    pub reason: StrayReason,
}

/// Result of a stray process scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StrayScanReport {
    pub scanned_at: String,
    pub supported: bool,
    pub self_pid: u32,
    pub strays: Vec<StrayProcess>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Per-process outcome of a stray cleanup attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrayCleanupOutcome {
    StoppedTerm,
    StoppedKill,
    AlreadyExited,
    DryRun,
    SkippedIdentityChanged,
    SkippedProtected,
    Failed,
}

impl StrayCleanupOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StoppedTerm => "stopped_term",
            Self::StoppedKill => "stopped_kill",
            Self::AlreadyExited => "already_exited",
            Self::DryRun => "dry_run",
            Self::SkippedIdentityChanged => "skipped_identity_changed",
            Self::SkippedProtected => "skipped_protected",
            Self::Failed => "failed",
        }
    }
}

/// Per-process record in a [`StrayCleanupResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StrayCleanupEntry {
    pub pid: u32,
    pub base_dir: String,
    pub reason: StrayReason,
    pub outcome: StrayCleanupOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Aggregate result of a stray cleanup run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StrayCleanupResult {
    pub cleaned_at: String,
    pub dry_run: bool,
    pub attempted: usize,
    pub stopped: usize,
    pub skipped: usize,
    pub failed: usize,
    pub entries: Vec<StrayCleanupEntry>,
}
