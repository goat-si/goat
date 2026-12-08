//! `HostDiagnostics`: the host's health and diagnostics service bundling structured logs, stray
//! process monitoring and the storage consent guard, and its snapshot. Moved out of goat2-host's
//! `diagnostics/mod.rs` (PART_HOT Wave 2 W2-boot); its snapshot stamps the version through
//! goat2-host-kit's build info. goat2-host re-exports it at `goat2_host::diagnostics` and keeps
//! the test that needs a whole `Host`.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use goat2_contracts::{HostAdmission, HostDiskPressure, HostPressure};
use serde::{Deserialize, Serialize};

use crate::{
    HostLogEntry, HostLogLevel, HostLogStats, HostLogWriter, StorageConsentGuard,
    StorageUsageReport, StrayCleanupResult, StrayProcessMonitor, StrayScanReport,
};

use crate::stall::StallRecorder;
use crate::util::now_rfc3339;

const STALL_SUMMARY_WINDOW: Duration = Duration::from_secs(5 * 60);

/// This machine's Pen node runs behind the goat2-pen the host ships (an app or runtime update replaced the binary
/// without restarting the node). Such a node has no `service.dial`, so every service stream costs a
/// `goat2-pen pipe` process. Shown in every snapshot while it lasts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PenNodeProblem {
    /// "older" (its version is older) or "no_service_dial" (no version to compare and no service.dial).
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_version: Option<String>,
    pub bundled_version: String,
    /// What the host did about it, or why it left the node alone.
    pub action: String,
}

/// The data folder is on a volume the thread store cannot trust (Windows: not a local NTFS or
/// ReFS drive, see goat2-thread-store `data_dir_volume_problem`): thread writes there are refused.
/// Computed once at host start and shown in every snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataDirVolumeProblem {
    /// The volume in words, e.g. "an exFAT volume", "a network share".
    pub kind: String,
    /// What the person should do (names GOAT2_DATA_DIR / --data-dir).
    pub message: String,
}

/// Summary of recent runtime stalls for a diagnostics snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StallSummary {
    pub stalled_ms_last_5m: u64,
    pub longest_event_loop_stall_ms_last_5m: u64,
    pub log_path: String,
}

/// P0-01.8 (GOAT 1 #3973): live engine sessions whose GOAT memory withdrawal (after memory was
/// turned off or a thread's memory ceiling changed) is still in flight, or failed or timed out
/// (that session was stopped; counted until its thread's next session replaces it).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryWithdrawalCounts {
    pub pending: usize,
    pub failed: usize,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_dir_volume: Option<DataDirVolumeProblem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pen_node: Option<PenNodeProblem>,
    /// Workspace folders whose disk checks do not answer (the host's bounded folder probes), with
    /// the host's hint (on macOS: the privacy prompt or Full Disk Access); empty when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders_not_responding: Vec<goat2_contracts::HostFolderNotResponding>,
    /// Filled by the host after [HostDiagnostics::collect_snapshot] (it owns the sessions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_withdrawals: Option<MemoryWithdrawalCounts>,
    pub host_log: HostLogStats,
    pub recent_logs: Vec<HostLogEntry>,
    /// Per-server MCP telemetry (PERF-P0-09). The host fills it; [HostDiagnostics::collect_snapshot]
    /// leaves it None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<crate::McpTelemetrySnapshot>,
    /// Per-agent memory limits (PERF-P1-07).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_memory_limit: Option<AgentMemoryLimitReport>,
    /// Each forge credential's quota and pauses as the forge helper last reported them. The host
    /// fills it; [HostDiagnostics::collect_snapshot] leaves it empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forge_quota: Vec<ForgeQuotaDiagnostics>,
}

/// One forge credential's quota and pauses (no secret, no token fingerprint).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeQuotaDiagnostics {
    pub provider: String,
    pub origin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// `settings` (a token saved in Settings), `github-app` (GOAT's GitHub App sign-in) or
    /// `cli` (`GH_TOKEN` / `GITHUB_TOKEN`, else the gh CLI login).
    pub source: String,
    /// GitHub's balance per bucket (`core`, `graphql`, `search`, `code_search`) as of `observed_at`.
    pub buckets: Vec<ForgeQuotaBucket>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    /// Active pauses: background reads are refused until `until`.
    pub pauses: Vec<ForgeQuotaPause>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refusals: Vec<ForgeQuotaRefusal>,
    /// GitHub only: what the forge helper counted this credential spending (RL-C1). Absent for
    /// other forges; `status: "unavailable"` when the helper is stopped or too old to say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend: Option<ForgeSpendDiagnostics>,
}

/// One credential's GitHub spend in the previous and the current clock hour (oldest first).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeSpendDiagnostics {
    /// `available` or `unavailable`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<ForgeSpendWindow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeSpendWindow {
    pub start: String,
    pub end: String,
    /// GraphQL points GitHub named (`rateLimit.cost`).
    pub graphql_points: u64,
    /// GraphQL requests without a named cost, one point each (an estimate).
    pub estimated_points: u64,
    /// REST requests that spent the REST bucket; 304 revalidations are free.
    pub rest_calls: u64,
    pub not_modified: u64,
    pub refused: u64,
    pub held: u64,
    /// Highest spenders first.
    pub operations: Vec<ForgeSpendOperation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeSpendOperation {
    pub operation: String,
    pub calls: u64,
    pub graphql_calls: u64,
    pub graphql_points: u64,
    pub estimated_calls: u64,
    pub estimated_points: u64,
    pub rest_calls: u64,
    pub not_modified: u64,
    pub refused: u64,
    pub held: u64,
    pub unanswered: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<ForgeSpendRoute>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeSpendRoute {
    pub route: String,
    pub calls: u64,
    pub not_modified: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeQuotaBucket {
    pub resource: String,
    pub limit: u64,
    pub remaining: u64,
    pub reset_at: String,
    /// Restored from the host after a helper restart, not yet seen on GitHub.
    pub restored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeQuotaPause {
    /// Host-wide backoff, legacy aggregate reserve, or resource-specific primary/reserve pause.
    pub mechanism: String,
    pub until: String,
}

/// A value-free GitHub rate-limit refusal retained by the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeQuotaRefusal {
    pub operation: String,
    pub status: u16,
    pub resource: String,
    pub has_retry_after: bool,
    pub has_reset: bool,
    pub kind: String,
    pub attempt: u32,
    pub until: String,
}

/// Per-agent memory limits (PERF-P1-07): whether agent sessions run in memory-limited scopes on
/// this host, with what limits, and why not when they do not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMemoryLimitReport {
    /// `available`, `disabled`, `unavailable` or `unsupported`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_max: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_high: Option<String>,
    /// The host's service unit the scopes stop after.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Agent processes placed in a scope since the host started.
    pub confined: u64,
    /// Of those, agents some of whose early processes stayed outside their scope.
    #[serde(default)]
    pub partial: u64,
    /// Agent processes that asked for a limit and run without one.
    pub fell_back: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fallback: Option<String>,
}

impl From<goat2_engine_api::agent_memory_limit::LimitStatus> for AgentMemoryLimitReport {
    fn from(status: goat2_engine_api::agent_memory_limit::LimitStatus) -> Self {
        Self {
            state: status.state.as_str().to_owned(),
            memory_max: status.memory_max,
            memory_high: status.memory_high,
            bound_to: status.bound_to,
            reason: status.reason,
            confined: status.confined,
            partial: status.partial,
            fell_back: status.fell_back,
            last_fallback: status.last_fallback,
        }
    }
}

struct Inner {
    started_at: Instant,
    host_log: HostLogWriter,
    strays: StrayProcessMonitor,
    storage: StorageConsentGuard,
    data_dir_volume: OnceLock<DataDirVolumeProblem>,
    pen_node: Mutex<Option<PenNodeProblem>>,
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
                data_dir_volume: OnceLock::new(),
                pen_node: Mutex::new(None),
            }),
        }
    }

    /// Record that the data folder is on a volume the thread store cannot trust: one host log
    /// error the first time, and the problem in every later snapshot. Later calls change nothing.
    pub fn report_data_dir_volume(&self, problem: DataDirVolumeProblem) {
        let message = format!(
            "thread writes are refused (data folder on {}): {}",
            problem.kind, problem.message
        );
        if self.inner.data_dir_volume.set(problem.clone()).is_ok() {
            self.inner.host_log.record(
                HostLogLevel::Error,
                "data_dir_volume",
                message,
                Some(serde_json::json!({ "kind": problem.kind })),
            );
        }
    }

    pub fn host_log(&self) -> &HostLogWriter {
        &self.inner.host_log
    }

    /// Check per-agent memory limits (PERF-P1-07) on the blocking pool, so the first agent start
    /// does not wait for it, and log the answer once: info when agents are limited or the limit is
    /// turned off, a warning with the reason when this Linux machine cannot do it. Nothing is
    /// logged off Linux. Needs a tokio runtime; without one the first agent start checks instead.
    pub fn check_agent_memory_limit(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let host_log = self.inner.host_log.clone();
        runtime.spawn_blocking(move || {
            let report =
                AgentMemoryLimitReport::from(goat2_engine_api::agent_memory_limit::status());
            let (level, message) = match report.state.as_str() {
                "available" => (
                    HostLogLevel::Info,
                    "agent sessions run in memory-limited scopes",
                ),
                "disabled" => (HostLogLevel::Info, "per-agent memory limits are off"),
                "unavailable" => (
                    HostLogLevel::Warn,
                    "per-agent memory limits are unavailable; agents start without them",
                ),
                _ => return,
            };
            host_log.record(
                level,
                "agent_memory_limit",
                message,
                serde_json::to_value(&report).ok(),
            );
        });
    }

    /// Record the Pen node's state against the bundled goat2-pen (None: in step). The host log gets one warning per
    /// new problem, never one per check; every snapshot shows the latest.
    pub fn report_pen_node(&self, problem: Option<PenNodeProblem>) {
        let mut slot = self
            .inner
            .pen_node
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *slot == problem {
            return;
        }
        if let Some(p) = &problem {
            self.inner.host_log.record(
                HostLogLevel::Warn,
                "pen_node",
                format!(
                    "the Pen node runs {} while this host ships goat2-pen {}; without service.dial every peer stream runs a goat2-pen pipe process ({})",
                    p.running_version.as_deref().unwrap_or("an unversioned build"),
                    p.bundled_version,
                    p.action
                ),
                Some(serde_json::json!({ "kind": p.kind })),
            );
        }
        *slot = problem;
    }

    fn pen_node(&self) -> Option<PenNodeProblem> {
        self.inner
            .pen_node
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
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

        // The first call checks the machine (bounded, blocking); later calls read the kept answer.
        let memory_limit_fut = async {
            tokio::task::spawn_blocking(goat2_engine_api::agent_memory_limit::status)
                .await
                .ok()
                .map(AgentMemoryLimitReport::from)
        };

        let (strays, storage, agent_memory_limit) =
            tokio::join!(strays_fut, storage_fut, memory_limit_fut);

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
            server_version: goat2_host_kit::build_info::version(),
            platform: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            pressure,
            disk,
            admission,
            stalls: stall_summary,
            strays,
            storage,
            data_dir_volume: self.inner.data_dir_volume.get().cloned(),
            pen_node: self.pen_node(),
            folders_not_responding: Vec::new(),
            memory_withdrawals: None,
            host_log: host_log_stats,
            recent_logs,
            mcp_servers: None,
            agent_memory_limit,
            forge_quota: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::time::Duration;

    use crate::test_support::{FakeBehavior, MockInspector, seed_data_dir};
    use goat2_contracts::{
        HostAdmission, HostDiskPressure, HostPressure, HostPressureLevel, HostPressureReason,
        HostPressureReasonLevel, HostPressureSignal,
    };
    use serde_json::{Value, json};

    use super::*;
    use crate::stall::StallRecorder;
    use crate::util::now_rfc3339;
    use crate::*;

    #[tokio::test]
    async fn collect_snapshot_aggregates_all_diagnostics_and_rescans_via_blocking_pool() {
        let dir = tempfile::tempdir().unwrap();
        seed_data_dir(dir.path());

        let host_log = HostLogWriter::open(dir.path()).unwrap();
        host_log.record(HostLogLevel::Info, "boot", "host started", None);
        host_log.record(
            HostLogLevel::Warn,
            "health",
            "elevated pressure detected",
            Some(json!({ "signal": "load" })),
        );

        let inspector = Arc::new(MockInspector::new(501, Vec::new()));
        let strays = StrayProcessMonitor::with_inspector(
            dir.path().to_path_buf(),
            inspector,
            std::process::id(),
            Duration::from_millis(20),
            Duration::from_millis(5),
        );
        let storage = StorageConsentGuard::new(dir.path().to_path_buf(), "env-snap".to_owned());
        let diagnostics = HostDiagnostics::with_components(host_log, strays, storage);

        let stall_recorder = StallRecorder::open(dir.path()).unwrap();
        stall_recorder.record("event_loop", 240, json!({}));
        stall_recorder.record("actor", 120, json!({}));

        let pressure = HostPressure {
            level: HostPressureLevel::Elevated,
            hard_hold: None,
            since: now_rfc3339(),
            reasons: vec![HostPressureReason {
                signal: HostPressureSignal::Load,
                level: HostPressureReasonLevel::Elevated,
                message: "load above threshold".to_owned(),
            }],
            load_per_core: Some(1.75),
            event_loop_delay_ms: Some(240),
        };
        let disk = HostDiskPressure {
            level: HostPressureLevel::Ok,
            since: now_rfc3339(),
            available_bytes: 100_000_000_000,
            total_bytes: 500_000_000_000,
        };
        let admission = HostAdmission {
            running: 2,
            waiting: 0,
            waiting_thread_ids: Vec::new(),
            max_runs: None,
        };

        // First snapshot without rescanning: strays & storage are None (no cached scans yet).
        let cached_snap = diagnostics
            .collect_snapshot(
                HostDiagnosticsOptions {
                    include_logs: false,
                    ..HostDiagnosticsOptions::default()
                },
                Some(pressure.clone()),
                Some(disk.clone()),
                Some(admission.clone()),
                Some(&stall_recorder),
            )
            .await;
        assert!(cached_snap.strays.is_none());
        assert!(cached_snap.storage.is_none());
        assert!(cached_snap.recent_logs.is_empty());
        assert_eq!(cached_snap.host_log.ring_len, 2);
        let stalls = cached_snap.stalls.as_ref().unwrap();
        assert_eq!(stalls.stalled_ms_last_5m, 360);
        assert_eq!(stalls.longest_event_loop_stall_ms_last_5m, 240);

        // Second snapshot with rescans enabled and log filter.
        let full_snap = diagnostics
            .collect_snapshot(
                HostDiagnosticsOptions {
                    include_logs: true,
                    log_limit: 50,
                    min_log_level: Some(HostLogLevel::Warn),
                    log_category: Some("health".to_owned()),
                    rescan_strays: true,
                    rescan_storage: true,
                },
                Some(pressure),
                Some(disk),
                Some(admission),
                Some(&stall_recorder),
            )
            .await;

        assert!(full_snap.strays.is_some());
        assert!(full_snap.storage.is_some());
        assert_eq!(full_snap.recent_logs.len(), 1);
        assert_eq!(full_snap.recent_logs[0].category, "health");

        // Verify camelCase JSON structure.
        let json_val: Value = serde_json::to_value(&full_snap).unwrap();
        assert!(json_val.get("collectedAt").is_some());
        assert!(json_val.get("hostPid").is_some());
        assert!(json_val.get("uptimeSecs").is_some());
        assert!(json_val.get("serverVersion").is_some());
        assert!(json_val.get("hostLog").is_some());
        assert!(json_val.get("recentLogs").is_some());
        assert!(json_val["stalls"].get("stalledMsLast5m").is_some());
        assert!(
            json_val["stalls"]
                .get("longestEventLoopStallMsLast5m")
                .is_some()
        );
    }

    #[tokio::test]
    async fn stray_monitor_detects_non_init_strays_and_protects_active_goat_processes() {
        let root = tempfile::tempdir().unwrap();
        let self_data_dir = root.path().join("self-home");
        fs::create_dir_all(&self_data_dir).unwrap();

        let fake_tmp_root = root.path().join("fake-tmp");
        fs::create_dir_all(&fake_tmp_root).unwrap();
        let old_temp_home = fake_tmp_root.join("old-temp");
        fs::create_dir_all(&old_temp_home).unwrap();
        let live_real_home = root.path().join("live-real-home");
        fs::create_dir_all(&live_real_home).unwrap();

        let missing_systemd = root.path().join("missing-systemd");
        let missing_dead_parent = root.path().join("missing-dead-parent");
        let missing_shell_old = root.path().join("missing-shell-old");
        let missing_shell_fresh = root.path().join("missing-shell-fresh");
        let missing_self_child = root.path().join("missing-self-child");
        let missing_other_goat_child = root.path().join("missing-other-goat-child");

        let now_ms = 2_000_000_000_000i64;
        let old_ms = now_ms - (STRAY_TEMPORARY_HOME_MIN_AGE_MS as i64) - 5_000;
        let fresh_ms = now_ms - 5_000;

        let self_pid = 900u32;
        let rows = vec![
            // Systemd user subreaper (non-PID-1!)
            (
                ProcessRow {
                    pid: 50,
                    ppid: 1,
                    uid: 501,
                    started_at_ms: old_ms,
                    command: "/lib/systemd/systemd --user".to_owned(),
                },
                FakeBehavior::IgnoreTerm,
            ),
            // Active parent shell
            (
                ProcessRow {
                    pid: 60,
                    ppid: 50,
                    uid: 501,
                    started_at_ms: old_ms,
                    command: "/bin/zsh -l".to_owned(),
                },
                FakeBehavior::IgnoreTerm,
            ),
            // Active ancestor of self
            (
                ProcessRow {
                    pid: 800,
                    ppid: 50,
                    uid: 501,
                    started_at_ms: old_ms,
                    command: "/Applications/GOAT.app/Contents/MacOS/electron".to_owned(),
                },
                FakeBehavior::IgnoreTerm,
            ),
            // Self host process
            (
                ProcessRow {
                    pid: self_pid,
                    ppid: 800,
                    uid: 501,
                    started_at_ms: old_ms,
                    command: format!("goat2-host serve --data-dir {}", self_data_dir.display()),
                },
                FakeBehavior::IgnoreTerm,
            ),
            // Another live GOAT host with a real home
            (
                ProcessRow {
                    pid: 700,
                    ppid: 50,
                    uid: 501,
                    started_at_ms: old_ms,
                    command: format!("goat2-host serve --data-dir {}", live_real_home.display()),
                },
                FakeBehavior::IgnoreTerm,
            ),
            // STRAY 1: reparented to `systemd --user` (ppid 50 != 1) with deleted home
            (
                ProcessRow {
                    pid: 301,
                    ppid: 50,
                    uid: 501,
                    started_at_ms: fresh_ms,
                    command: format!("goat2-host serve --data-dir {}", missing_systemd.display()),
                },
                FakeBehavior::ExitOnTerm,
            ),
            // STRAY 2: reparented to `systemd --user` (ppid 50 != 1) with aged temp home
            (
                ProcessRow {
                    pid: 302,
                    ppid: 50,
                    uid: 501,
                    started_at_ms: old_ms,
                    command: format!("goat2-host serve --data-dir {}", old_temp_home.display()),
                },
                FakeBehavior::ExitOnTerm,
            ),
            // STRAY 3: dead/missing parent (ppid 9999 not in table) with deleted home
            (
                ProcessRow {
                    pid: 303,
                    ppid: 9999,
                    uid: 501,
                    started_at_ms: fresh_ms,
                    command: format!(
                        "goat2-host serve --data-dir {}",
                        missing_dead_parent.display()
                    ),
                },
                FakeBehavior::ExitOnTerm,
            ),
            // PROTECTED 0: server whose launcher shell is still alive (even if old or missing home)
            // must NEVER be classified as a stray or killed.
            (
                ProcessRow {
                    pid: 304,
                    ppid: 60,
                    uid: 501,
                    started_at_ms: old_ms,
                    command: format!(
                        "goat2-host serve --data-dir {}",
                        missing_shell_old.display()
                    ),
                },
                FakeBehavior::IgnoreTerm,
            ),
            // PROTECTED 1: freshly started under shell (age < 60s -> startup race protection)
            (
                ProcessRow {
                    pid: 401,
                    ppid: 60,
                    uid: 501,
                    started_at_ms: fresh_ms,
                    command: format!(
                        "goat2-host serve --data-dir {}",
                        missing_shell_fresh.display()
                    ),
                },
                FakeBehavior::IgnoreTerm,
            ),
            // PROTECTED 2: descendant of self_pid (even with missing dir)
            (
                ProcessRow {
                    pid: 402,
                    ppid: self_pid,
                    uid: 501,
                    started_at_ms: old_ms,
                    command: format!(
                        "goat2-host serve --data-dir {}",
                        missing_self_child.display()
                    ),
                },
                FakeBehavior::IgnoreTerm,
            ),
            // PROTECTED 3: child of another active live GOAT host
            (
                ProcessRow {
                    pid: 403,
                    ppid: 700,
                    uid: 501,
                    started_at_ms: old_ms,
                    command: format!(
                        "goat2-host serve --data-dir {}",
                        missing_other_goat_child.display()
                    ),
                },
                FakeBehavior::IgnoreTerm,
            ),
            // PROTECTED 4: unrelated process under systemd --user
            (
                ProcessRow {
                    pid: 404,
                    ppid: 50,
                    uid: 501,
                    started_at_ms: old_ms,
                    command: "/usr/bin/python3 -m http.server 8000".to_owned(),
                },
                FakeBehavior::IgnoreTerm,
            ),
        ];

        let inspector = Arc::new(MockInspector::new(501, rows));
        let monitor = StrayProcessMonitor::with_inspector_and_clock(
            self_data_dir.clone(),
            inspector.clone(),
            self_pid,
            Duration::from_millis(30),
            Duration::from_millis(5),
            Arc::new(move || now_ms),
            Some(vec![fake_tmp_root]),
        );
        let host_log = HostLogWriter::open(&self_data_dir).unwrap();
        let storage = StorageConsentGuard::new(self_data_dir.clone(), "env-stray".to_owned());
        let diag = HostDiagnostics::with_components(host_log, monitor, storage);

        let report = diag.strays().scan();
        let detected_pids: Vec<u32> = report.strays.iter().map(|s| s.pid).collect();
        assert_eq!(detected_pids, vec![302, 301, 303], "{report:?}");

        let cleanup = diag.run_stray_cleanup(false).await;
        assert_eq!(cleanup.attempted, 3, "{cleanup:?}");
        assert_eq!(cleanup.stopped, 3, "{cleanup:?}");
        assert_eq!(cleanup.failed, 0, "{cleanup:?}");

        let termed = inspector.term_calls();
        for pid in [301, 302, 303] {
            assert!(termed.contains(&pid), "expected stray {pid} to be signaled");
        }
        for protected in [50, 60, 304, 700, 800, self_pid, 401, 402, 403, 404] {
            assert!(
                !termed.contains(&protected),
                "protected process {protected} must NEVER be signaled"
            );
        }
    }

    /// Coordinator rule (goat2_win_store_identity): a data folder on a volume the thread store
    /// cannot trust is reported once at start (one host log error) and shown in every snapshot.
    #[tokio::test]
    async fn a_data_dir_volume_problem_is_logged_once_and_shown_in_every_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let diagnostics = HostDiagnostics::open(dir.path().to_path_buf(), "env".into()).unwrap();
        let snap = diagnostics
            .collect_snapshot(HostDiagnosticsOptions::default(), None, None, None, None)
            .await;
        assert!(snap.data_dir_volume.is_none());
        // PERF-P1-07: every snapshot says whether agents get memory limits here.
        let limit = snap
            .agent_memory_limit
            .as_ref()
            .expect("agent memory limit status");
        if cfg!(target_os = "linux") {
            assert!(
                ["available", "disabled", "unavailable"].contains(&limit.state.as_str()),
                "{limit:?}"
            );
            assert_eq!(
                limit.reason.is_none(),
                limit.state == "available",
                "{limit:?}"
            );
        } else {
            assert_eq!(limit.state, "unsupported");
        }
        assert_eq!(
            serde_json::to_value(&snap).unwrap()["agentMemoryLimit"]["state"],
            serde_json::json!(limit.state)
        );
        assert!(
            serde_json::to_value(&snap)
                .unwrap()
                .get("dataDirVolume")
                .is_none()
        );
        let problem = DataDirVolumeProblem {
            kind: "an exFAT volume".into(),
            message: "move the data folder to an NTFS or ReFS drive".into(),
        };
        diagnostics.report_data_dir_volume(problem.clone());
        diagnostics.report_data_dir_volume(problem.clone());
        let snap = diagnostics
            .collect_snapshot(HostDiagnosticsOptions::default(), None, None, None, None)
            .await;
        assert_eq!(snap.data_dir_volume.as_ref(), Some(&problem));
        let logged: Vec<_> = snap
            .recent_logs
            .iter()
            .filter(|e| e.category == "data_dir_volume")
            .collect();
        assert_eq!(logged.len(), 1, "{logged:?}");
        assert_eq!(logged[0].level, HostLogLevel::Error);
        assert!(logged[0].message.contains("an exFAT volume"));
        let value = serde_json::to_value(&snap).unwrap();
        assert_eq!(value["dataDirVolume"]["kind"], "an exFAT volume");
    }

    #[tokio::test]
    async fn a_pen_node_problem_is_logged_once_shown_and_cleared() {
        let dir = tempfile::tempdir().unwrap();
        seed_data_dir(dir.path());
        let diagnostics = HostDiagnostics::open(dir.path().to_path_buf(), "env".into()).unwrap();
        let problem = PenNodeProblem {
            kind: "no_service_dial".into(),
            running_version: None,
            bundled_version: "pen 0.1.0-nightly.20261207.5".into(),
            action: "restarting it onto the bundled goat2-pen".into(),
        };
        diagnostics.report_pen_node(Some(problem.clone()));
        diagnostics.report_pen_node(Some(problem.clone()));
        let snap = diagnostics
            .collect_snapshot(HostDiagnosticsOptions::default(), None, None, None, None)
            .await;
        assert_eq!(snap.pen_node.as_ref(), Some(&problem));
        let logged = snap
            .recent_logs
            .iter()
            .filter(|e| e.category == "pen_node")
            .count();
        assert_eq!(logged, 1);
        assert_eq!(
            serde_json::to_value(&snap).unwrap()["penNode"]["kind"],
            "no_service_dial"
        );
        diagnostics.report_pen_node(None);
        let snap = diagnostics
            .collect_snapshot(HostDiagnosticsOptions::default(), None, None, None, None)
            .await;
        assert!(snap.pen_node.is_none());
    }
}
