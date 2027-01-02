//! Read-only host maintenance health snapshots exposed through [`crate::HostDiagnosticsSnapshot`].
//!
//! Captures lock-free event-loop stall watchdog metrics and the latest policy-driven
//! worktree/build-artifact disk GC summary without pulling service orchestration into diagnostics.

use serde::{Deserialize, Serialize};

/// One recorded event-loop wakeup stall sample from the bounded watchdog ring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventLoopStallSample {
    pub observed_at_unix_ms: u64,
    pub lag_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,
}

/// Read-only snapshot of the Tokio event-loop stall watchdog counters and recent stalls.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventLoopWatchdogHealth {
    pub interval_ms: u64,
    pub threshold_ms: u64,
    pub probe_ticks: u64,
    pub stall_count: u64,
    pub max_stall_ms: u64,
    pub last_stall_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_stalls: Vec<EventLoopStallSample>,
}

/// Read-only summary of the most recent worktree/build-artifact disk GC pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskGcHealth {
    pub scanned_at: String,
    pub dry_run: bool,
    pub low_disk_triggered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_bytes_before: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_bytes_after: Option<u64>,
    pub scanned_roots: usize,
    pub scanned_worktrees: usize,
    pub reclaimable_bytes: u64,
    pub reclaimed_bytes: u64,
    pub removed_entries: usize,
    pub skipped_entries: usize,
    pub refused_entries: usize,
}

/// Combined read-only host maintenance health reported in [`crate::HostDiagnosticsSnapshot`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceHealthSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_loop_watchdog: Option<EventLoopWatchdogHealth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_gc: Option<DiskGcHealth>,
}

impl MaintenanceHealthSnapshot {
    pub fn is_empty(&self) -> bool {
        self.event_loop_watchdog.is_none() && self.disk_gc.is_none()
    }
}
