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

/// The Pen implementation this host was asked to run (`GOAT_PEN_IMPL`, Phase 0 blueprint D10) and what it found. The
/// host passes the selection and the executable it resolved; this crate does not read the variable. Absent from
/// snapshots on the plain default (Go, nothing ignored, no problem), so the default snapshot is unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PenImplReport {
    /// "go" or "rust".
    pub selected: String,
    /// A `GOAT_PEN_IMPL` value that was neither go nor rust (Go runs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored: Option<String>,
    /// The executable the host resolved for the selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<String>,
    /// Why Pen is off or in standby (a missing Rust executable, a Go daemon or service under `rust`, a Rust daemon on
    /// the default path that did not yield), or a note about the adopted daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl PenImplReport {
    /// The report to keep, or None on the plain default (selected go, nothing ignored, no problem).
    pub fn of(
        selected: &str,
        ignored: Option<&str>,
        binary: Option<&std::path::Path>,
        problem: Option<String>,
    ) -> Option<Self> {
        if selected == "go" && ignored.is_none() && problem.is_none() {
            return None;
        }
        Some(Self {
            selected: selected.to_owned(),
            ignored: ignored.map(str::to_owned),
            binary: binary.map(|b| b.display().to_string()),
            problem,
        })
    }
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
    /// The person asked for a rescan: `wsl.exe` may be started to read the distributions' state.
    /// Never set for an agent's request.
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
    /// What the automatic storage cleanup and the compaction of idle threads last did, by area, with
    /// a `warning` where they make no progress.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub storage_reclaim: crate::reclaim::ReclaimReport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pen_node: Option<PenNodeProblem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pen_impl: Option<PenImplReport>,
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
    /// Classes seen in the recent host log. Empty when no line matched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crashes: Option<crate::crash_class::CrashSummary>,
    /// Report-only simulator and emulator bytes. Set on a storage rescan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_storage: Option<crate::device_audit::DeviceStorageAudit>,
    /// Report-only 30-day hygiene summary (scratch caches, stale worktrees, devices). Set on storage rescan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_hygiene: Option<crate::storage_hygiene::StorageHygieneReport>,
    /// Windows: this account's WSL distributions. Read from the registry, which starts nothing, so
    /// their state is unknown; a rescan the person asks for reads it from `wsl.exe`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wsl_distros: Vec<goat2_host_kit::wsl::WslDistro>,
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

struct Inner {
    started_at: Instant,
    host_log: HostLogWriter,
    strays: StrayProcessMonitor,
    storage: StorageConsentGuard,
    data_dir_volume: OnceLock<DataDirVolumeProblem>,
    pen_node: Mutex<Option<PenNodeProblem>>,
    pen_impl: Mutex<Option<PenImplReport>>,
    agent_loads: crate::agent_load::AgentLoads,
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
                pen_node: Mutex::new(None),
                pen_impl: Mutex::new(None),
                agent_loads: Default::default(),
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

    /// Record the Pen implementation report ([PenImplReport::of]). The host log gets one warning per new ignored value
    /// or problem, never one per check; every snapshot shows the latest.
    pub fn report_pen_impl(&self, report: Option<PenImplReport>) {
        let mut slot = self
            .inner
            .pen_impl
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *slot == report {
            return;
        }
        let said = |r: &Option<PenImplReport>| {
            r.as_ref()
                .map(|r| (r.ignored.clone(), r.problem.clone()))
                .unwrap_or_default()
        };
        if let Some(r) = &report
            && said(&report) != said(&slot)
            && (r.ignored.is_some() || r.problem.is_some())
        {
            let ignored = r.ignored.as_ref().map(|v| {
                format!("GOAT_PEN_IMPL={v:?} is neither go nor rust; the host runs Go goat2-pen")
            });
            let text = [ignored, r.problem.clone()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("; ");
            self.inner.host_log.record(
                HostLogLevel::Warn,
                "pen_impl",
                text,
                Some(serde_json::json!({ "selected": r.selected })),
            );
        }
        *slot = report;
    }

    fn pen_impl(&self) -> Option<PenImplReport> {
        self.inner
            .pen_impl
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn pen_node(&self) -> Option<PenNodeProblem> {
        self.inner
            .pen_node
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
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
            storage_reclaim: self.inner.storage.reclaimer().report(),
            pen_node: self.pen_node(),
            pen_impl: self.pen_impl(),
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
        }
    }
}

/// The WSL distributions: from the registry, or with their state when the person asked for a rescan
/// (the registry's list again when `wsl.exe` does not answer).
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
