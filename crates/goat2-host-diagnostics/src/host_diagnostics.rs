//! Host health snapshots combine logs, stray processes and storage consent with the version
//! from goat2-host-kit. Re-exported through `goat2_host::diagnostics`.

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

/// The Pen supervisor's program and current problem, included until resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PenProblem {
    /// The goat2-pen-rust the host found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<String>,
    /// Why Pen is off, waiting or on another program than the host's, or a note about the daemon it uses.
    pub problem: String,
}

/// The thread store refuses writes on this volume. Checked once at startup and reported in
/// every snapshot. Windows requires local NTFS or ReFS (see `data_dir_volume_problem`).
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

/// Memory withdrawals after disabling memory or changing a ceiling (P0-01.8, GOAT 1 #3973).
/// Failure or timeout stops the session and counts until its thread starts a new session.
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
    /// Only a person may request a WSL rescan that starts `wsl.exe`.
    #[serde(default)]
    pub probe_wsl: bool,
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
            probe_wsl: false,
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
    /// Latest cleanup and idle compaction by area, with warnings for stalled progress.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub storage_reclaim: crate::reclaim::ReclaimReport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pen: Option<PenProblem>,
    /// Timed-out workspace probes with hints such as macOS Full Disk Access.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders_not_responding: Vec<goat2_contracts::HostFolderNotResponding>,
    /// Filled by the host after [HostDiagnostics::collect_snapshot] (it owns the sessions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_withdrawals: Option<MemoryWithdrawalCounts>,
    pub host_log: HostLogStats,
    pub recent_logs: Vec<HostLogEntry>,
    /// Host adds per-server MCP data after [HostDiagnostics::collect_snapshot] (PERF-P0-09).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<crate::McpTelemetrySnapshot>,
    /// Per-agent memory limits (PERF-P1-07).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_memory_limit: Option<AgentMemoryLimitReport>,
    /// Host adds the helper's latest quotas and pauses after [HostDiagnostics::collect_snapshot].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forge_quota: Vec<ForgeQuotaDiagnostics>,
    /// Classes seen in the recent host log. Empty when no line matched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crashes: Option<crate::crash_class::CrashSummary>,
    /// Report-only simulator and emulator bytes. Set on a storage rescan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_storage: Option<crate::device_audit::DeviceStorageAudit>,
    /// Report-only 30-day hygiene summary (scratch caches, stale worktrees, devices). Set on storage rescan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_hygiene: Option<crate::storage_hygiene::StorageHygieneReport>,
    /// Windows registry entries lack state. Only a user rescan queries `wsl.exe`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wsl_distros: Vec<goat2_host_kit::wsl::WslDistro>,
    /// Read-only event-loop stall watchdog counters and latest worktree/build-artifact disk GC summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance: Option<crate::maintenance_health::MaintenanceHealthSnapshot>,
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
    /// GitHub only (RL-C1). Spend is `unavailable` if the helper is stopped or too old.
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

/// Per-agent scope limits and reasons for running without them (PERF-P1-07).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMemoryLimitReport {
    /// `available`, `disabled`, `unavailable` or `unsupported`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_max: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_high: Option<String>,
    /// What an out-of-memory kill does to the rest of a scope: `continue` or `kill`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oom_policy: Option<String>,
    /// The limit of each command's own scope; absent when commands share their agent's scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_memory_max: Option<String>,
    /// The host's service unit the scopes stop after.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Agent processes placed in a scope since the host started.
    pub confined: u64,
    /// Of those, commands of an agent session that got a scope of their own.
    #[serde(default)]
    pub tool_scopes_confined: u64,
    /// Of those placed, agents some of whose early processes stayed outside their scope.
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
            oom_policy: status.oom_policy,
            tool_memory_max: status.tool_memory_max,
            bound_to: status.bound_to,
            reason: status.reason,
            confined: status.confined,
            tool_scopes_confined: status.tool_scopes_confined,
            partial: status.partial,
            fell_back: status.fell_back,
            last_fallback: status.last_fallback,
        }
    }
}

/// Callback recording a completed slow synchronous section on a Tokio worker thread.
pub type SlowWorkerOpObserver = Arc<dyn Fn(&'static str, Duration, Instant) + Send + Sync>;

type WatchdogHealthProbe =
    Arc<dyn Fn() -> crate::maintenance_health::EventLoopWatchdogHealth + Send + Sync>;

struct Inner {
    started_at: Instant,
    host_log: HostLogWriter,
    strays: StrayProcessMonitor,
    storage: StorageConsentGuard,
    data_dir_volume: OnceLock<DataDirVolumeProblem>,
    pen: Mutex<Option<PenProblem>>,
    agent_loads: crate::agent_load::AgentLoads,
    watchdog_probe: Mutex<Option<WatchdogHealthProbe>>,
    slow_op_observer: Mutex<Option<SlowWorkerOpObserver>>,
    disk_gc: Mutex<Option<crate::maintenance_health::DiskGcHealth>>,
}

/// Unified host diagnostics service bundling structured logs, stray monitoring, and storage guard.
#[derive(Clone)]
pub struct HostDiagnostics {
    inner: Arc<Inner>,
}

impl HostDiagnostics {
    /// Open host diagnostics rooted at `data_dir` for `environment_id`.
    pub fn open(data_dir: PathBuf, environment_id: String) -> io::Result<Self> {
        crate::memtrace::start_if_enabled(
            &data_dir,
            std::env::var_os(crate::memtrace::MEMTRACE_ENV).as_deref(),
        );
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
                pen: Mutex::new(None),
                agent_loads: Default::default(),
                watchdog_probe: Mutex::new(None),
                slow_op_observer: Mutex::new(None),
                disk_gc: Mutex::new(None),
            }),
        }
    }

    /// Log the first unsafe volume once and include it in every subsequent snapshot.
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

    /// Probe per-agent limits (PERF-P1-07) on Tokio's blocking pool. Without Tokio, the first
    /// agent start checks instead. Linux logs enabled or disabled at info and warns if unavailable.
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

    /// Warn once per new Pen problem. Snapshots show the latest until cleared with `None`.
    pub fn report_pen(&self, problem: Option<PenProblem>) {
        let mut slot = self.inner.pen.lock().unwrap_or_else(|e| e.into_inner());
        if *slot == problem {
            return;
        }
        if let Some(p) = &problem {
            self.inner
                .host_log
                .record(HostLogLevel::Warn, "pen", p.problem.clone(), None);
        }
        *slot = problem;
    }

    fn pen(&self) -> Option<PenProblem> {
        self.inner
            .pen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Attach a read-only event-loop stall watchdog probe evaluated on each diagnostics snapshot.
    pub fn attach_event_loop_watchdog(
        &self,
        probe: Arc<dyn Fn() -> crate::maintenance_health::EventLoopWatchdogHealth + Send + Sync>,
    ) {
        *self
            .inner
            .watchdog_probe
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(probe);
    }

    /// Detach any registered event-loop stall watchdog probe and slow-op observer.
    pub fn clear_event_loop_watchdog(&self) {
        *self
            .inner
            .watchdog_probe
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .inner
            .slow_op_observer
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Register a callback notified when synchronous diagnostics work on an async worker finishes.
    pub fn attach_slow_op_observer(&self, observer: SlowWorkerOpObserver) {
        *self
            .inner
            .slow_op_observer
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(observer);
    }

    fn observe_worker_section(&self, site: &'static str, started: Instant) {
        let now = Instant::now();
        let took = now.saturating_duration_since(started);
        let observer = self
            .inner
            .slow_op_observer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(obs) = observer {
            obs(site, took, now);
        }
    }

    /// Record the latest read-only worktree/build-artifact disk GC summary for snapshots.
    pub fn report_disk_gc(&self, report: crate::maintenance_health::DiskGcHealth) {
        *self.inner.disk_gc.lock().unwrap_or_else(|e| e.into_inner()) = Some(report);
    }

    /// Attach a read-only JSON-decoded event-loop watchdog probe (convenience for decoupled crates).
    pub fn attach_event_loop_watchdog_json(
        &self,
        probe: Arc<dyn Fn() -> serde_json::Value + Send + Sync>,
    ) {
        self.attach_event_loop_watchdog(Arc::new(move || {
            serde_json::from_value(probe()).unwrap_or_default()
        }));
    }

    /// Record a read-only worktree/build-artifact disk GC summary from its serialized JSON value.
    pub fn report_disk_gc_json(&self, value: serde_json::Value) {
        if let Ok(report) = serde_json::from_value(value) {
            self.report_disk_gc(report);
        }
    }

    /// Collect the current read-only maintenance health without holding any lock during callbacks.
    pub fn maintenance_health(
        &self,
    ) -> Option<crate::maintenance_health::MaintenanceHealthSnapshot> {
        let probe = self
            .inner
            .watchdog_probe
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let event_loop_watchdog = probe.map(|read| read());
        let disk_gc = self
            .inner
            .disk_gc
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let snapshot = crate::maintenance_health::MaintenanceHealthSnapshot {
            event_loop_watchdog,
            disk_gc,
        };
        (!snapshot.is_empty()).then_some(snapshot)
    }

    /// What the live agents' processes use ([crate::agent_load]).
    pub fn agent_loads(&self) -> &crate::agent_load::AgentLoads {
        &self.inner.agent_loads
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

    /// Run cleanup on Tokio's blocking pool and record the audit in `host.jsonl`.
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

    /// Collect a snapshot with requested disk and process rescans on Tokio's blocking pool.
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
                tokio::task::spawn_blocking(move || {
                    let report = guard.scan();
                    let data_dir = PathBuf::from(&report.data_dir);
                    let device = device_storage_audit();
                    let roots = crate::storage_hygiene::HygieneRoots::discover(data_dir, None);
                    let hygiene = crate::storage_hygiene::audit_storage_hygiene(
                        &roots,
                        crate::storage_hygiene::DEFAULT_HYGIENE_AGE_DAYS,
                        std::time::SystemTime::now(),
                    );
                    let hygiene_opt = (!hygiene.items.is_empty() || hygiene.protected_count > 0)
                        .then_some(hygiene);
                    (Some(report), device, hygiene_opt)
                })
                .await
                .unwrap_or((None, None, None))
            } else {
                (self.inner.storage.latest_report(), None, None)
            }
        };

        // The first call checks the machine (bounded, blocking); later calls read the kept answer.
        let memory_limit_fut = async {
            tokio::task::spawn_blocking(goat2_engine_api::agent_memory_limit::status)
                .await
                .ok()
                .map(AgentMemoryLimitReport::from)
        };

        let (strays, (storage, device_storage, storage_hygiene), agent_memory_limit, wsl_distros) = tokio::join!(
            strays_fut,
            storage_fut,
            memory_limit_fut,
            wsl_distros(opts.probe_wsl)
        );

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

        let sync_start = Instant::now();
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
        let crashes =
            crate::crash_class::summarize(recent_logs.iter().map(|entry| entry.message.as_str()));
        let storage_reclaim = self.inner.storage.reclaimer().report();
        let maintenance = self.maintenance_health();
        self.observe_worker_section("diagnostics::collect_snapshot", sync_start);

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
            storage_reclaim,
            pen: self.pen(),
            folders_not_responding: Vec::new(),
            memory_withdrawals: None,
            host_log: host_log_stats,
            recent_logs,
            mcp_servers: None,
            agent_memory_limit,
            forge_quota: Vec::new(),
            crashes,
            device_storage,
            storage_hygiene,
            wsl_distros,
            maintenance,
        }
    }
}

/// Use the registry unless a requested `wsl.exe` rescan succeeds.
async fn wsl_distros(probe: bool) -> Vec<goat2_host_kit::wsl::WslDistro> {
    use goat2_host_kit::wsl;
    if probe && let Ok(distros) = wsl::refresh_wsl_distros(wsl::MAX_WSL_PROBE_TIMEOUT).await {
        return distros;
    }
    wsl::discover_wsl_distros_passive()
}

fn device_storage_audit() -> Option<crate::device_audit::DeviceStorageAudit> {
    let home = goat2_engine_api::home::host_home()?;
    let avd_root = std::env::var_os("ANDROID_AVD_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".android").join("avd"));
    let avds = crate::device_audit::read_avds(&avd_root);
    let sims = crate::device_audit::read_simulators(
        &home
            .join("Library")
            .join("Developer")
            .join("CoreSimulator")
            .join("Devices"),
    );
    if avds.is_empty() && sims.is_empty() {
        return None;
    }
    let report = crate::device_audit::audit(&sims, &avds, std::time::SystemTime::now());
    (report.reclaimable_bytes > 0 || report.protected > 0).then_some(report)
}

#[cfg(test)]
#[path = "host_diagnostics_tests.rs"]
mod tests;
