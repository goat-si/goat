//! Host health, diagnostics, stray process cleanup, structured `host.jsonl` logging,
//! and storage usage/compaction consent guard (CORE-P6-H1).

pub mod host_log;
pub mod storage;
pub mod strays;

#[cfg(test)]
mod tests;

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{HostAdmission, HostDiskPressure, HostPressure};
use serde::{Deserialize, Serialize};

use crate::stall::StallRecorder;
use crate::util::now_rfc3339;

pub use host_log::{
    DEFAULT_RING_CAPACITY, HOST_LOG_MAX_BYTES, HOST_LOG_MAX_FILES, HostLogEntry, HostLogLayer,
    HostLogLevel, HostLogStats, HostLogWriter, rotated_log_path,
};
pub use storage::{
    CONSENT_TICKETS_FILENAME, DEFAULT_TICKET_TTL_SECS, StorageCleanItemResult,
    StorageCleanSelection, StorageCompactionOutcome, StorageConsentGuard, StorageConsentTicket,
    StorageItemKind, StorageItemState, StorageUsageItem, StorageUsageReport,
};
pub use strays::{
    ProcessInspector, ProcessRow, STRAY_TEMPORARY_HOME_MIN_AGE_MS, StrayCleanupEntry,
    StrayCleanupOutcome, StrayCleanupResult, StrayProcess, StrayProcessMonitor, StrayReason,
    StrayScanReport, SystemProcessInspector, orphaned_server, orphaned_server_in_table,
    parse_ps_rows, serve_base_dir, stray_reason,
};

const STALL_SUMMARY_WINDOW: Duration = Duration::from_secs(5 * 60);

/// Summary of recent runtime stalls for a diagnostics snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StallSummary {
    pub stalled_ms_last_5m: u64,
    pub longest_event_loop_stall_ms_last_5m: u64,
    pub log_path: String,
}

/// Options controlling what [`HostDiagnostics::collect_snapshot`] includes and rescans.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostDiagnosticsOptions {
    pub include_logs: bool,
    pub log_limit: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_log_level: Option<HostLogLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_category: Option<String>,
    pub rescan_strays: bool,
    pub rescan_storage: bool,
}

impl Default for HostDiagnosticsOptions {
    fn default() -> Self {
        Self {
            include_logs: true,
            log_limit: 100,
            min_log_level: None,
            log_category: None,
            rescan_strays: false,
            rescan_storage: false,
        }
    }
}

/// Unified host health and diagnostics snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostDiagnosticsSnapshot {
    pub collected_at: String,
    pub host_pid: u32,
    pub uptime_secs: u64,
    pub server_version: String,
    pub platform: String,
    pub arch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pressure: Option<HostPressure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<HostDiskPressure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<HostAdmission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stalls: Option<StallSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strays: Option<StrayScanReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<StorageUsageReport>,
    pub host_log: HostLogStats,
    pub recent_logs: Vec<HostLogEntry>,
}

struct Inner {
    started_at: Instant,
    host_log: HostLogWriter,
    strays: StrayProcessMonitor,
    storage: StorageConsentGuard,
}

/// Unified host diagnostics service bundling structured logs, stray monitoring, and storage guard.
#[derive(Clone)]
pub struct HostDiagnostics {
    inner: Arc<Inner>,
}

impl HostDiagnostics {
    /// Open host diagnostics rooted at `data_dir` for `environment_id`.
    pub fn open(data_dir: PathBuf, environment_id: String) -> io::Result<Self> {
        let host_log = HostLogWriter::shared_or_open(&data_dir)?;
        let strays = StrayProcessMonitor::new(data_dir.clone());
        let storage = StorageConsentGuard::new(data_dir, environment_id);
        Ok(Self::with_components(host_log, strays, storage))
    }

    /// Construct a diagnostics service from explicit components (useful for tests).
    pub fn with_components(
        host_log: HostLogWriter,
        strays: StrayProcessMonitor,
        storage: StorageConsentGuard,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                started_at: Instant::now(),
                host_log,
                strays,
                storage,
            }),
        }
    }

    pub fn host_log(&self) -> &HostLogWriter {
        &self.inner.host_log
    }

    pub fn strays(&self) -> &StrayProcessMonitor {
        &self.inner.strays
    }

    pub fn storage(&self) -> &StorageConsentGuard {
        &self.inner.storage
    }

    pub fn uptime_secs(&self) -> u64 {
        self.inner.started_at.elapsed().as_secs()
    }

    /// Run stray process detection and cleanup on Tokio's blocking pool, recording structured
    /// audit entries in `host.jsonl`.
    pub async fn run_stray_cleanup(&self, dry_run: bool) -> StrayCleanupResult {
        let monitor = self.inner.strays.clone();
        let host_log = self.inner.host_log.clone();
        tokio::task::spawn_blocking(move || monitor.cleanup(dry_run, Some(&host_log)))
            .await
            .unwrap_or_else(|_| StrayCleanupResult {
                cleaned_at: now_rfc3339(),
                dry_run,
                attempted: 0,
                stopped: 0,
                skipped: 0,
                failed: 0,
                entries: Vec::new(),
            })
    }

    /// Collect a complete host diagnostics snapshot, offloading any requested disk/process rescans
    /// onto Tokio's blocking pool so the async runtime is never blocked.
    pub async fn collect_snapshot(
        &self,
        opts: HostDiagnosticsOptions,
        pressure: Option<HostPressure>,
        disk: Option<HostDiskPressure>,
        admission: Option<HostAdmission>,
        stalls: Option<&StallRecorder>,
    ) -> HostDiagnosticsSnapshot {
        let strays_fut = async {
            if opts.rescan_strays {
                let monitor = self.inner.strays.clone();
                tokio::task::spawn_blocking(move || monitor.scan())
                    .await
                    .ok()
            } else {
                self.inner.strays.latest()
            }
        };

        let storage_fut = async {
            if opts.rescan_storage {
                let guard = self.inner.storage.clone();
                tokio::task::spawn_blocking(move || guard.scan()).await.ok()
            } else {
                self.inner.storage.latest_report()
            }
        };

        let (strays, storage) = tokio::join!(strays_fut, storage_fut);

        let stall_summary = stalls.map(|recorder| {
            let since = Instant::now()
                .checked_sub(STALL_SUMMARY_WINDOW)
                .unwrap_or(self.inner.started_at);
            StallSummary {
                stalled_ms_last_5m: recorder.stalled_ms_since(since),
                longest_event_loop_stall_ms_last_5m: recorder
                    .longest_event_loop_stall_ms_since(since),
                log_path: recorder.path().display().to_string(),
            }
        });

        let host_log_stats = self.inner.host_log.stats();
        let recent_logs = if opts.include_logs {
            self.inner.host_log.recent(
                opts.log_limit,
                opts.min_log_level,
                opts.log_category.as_deref(),
            )
        } else {
            Vec::new()
        };

        HostDiagnosticsSnapshot {
            collected_at: now_rfc3339(),
            host_pid: std::process::id(),
            uptime_secs: self.uptime_secs(),
            server_version: crate::server::version(),
            platform: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            pressure,
            disk,
            admission,
            stalls: stall_summary,
            strays,
            storage,
            host_log: host_log_stats,
            recent_logs,
        }
    }
}
