//! Host-level maintenance coordinator combining the always-on Tokio event-loop stall watchdog
//! and periodic background worktree/build-artifact disk GC loop.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use goat2_contracts::ThreadCard;
use goat2_host_kit::cancel::CancellationToken;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use super::disk_gc::{
    DiskGcEnv, DiskGcPolicy, DiskGcReport, DiskGcRoot, DiskGcScheduleConfig,
    MIN_GC_SCHEDULE_INTERVAL, SystemDiskGcEnv, WorkspaceLeaseGuard, run_disk_gc_with_env,
};
use super::disk_gc_ops::run_sanitized_git_has_output;
use super::disk_gc_safety::{canonicalize_active_set, matches_active_worktree};
use super::stall_watchdog::{
    StallWatchdog, StallWatchdogConfig, StallWatchdogHandle, StallWatchdogMetrics,
};

const DISK_GC_ENABLED_ENV: &str = "GOAT2_DISK_GC_ENABLED";
/// Opt-in gate for destructive automatic worktree build-cache removal; defaults to dry-run reports.
const DISK_GC_APPLY_ENV: &str = "GOAT2_DISK_GC_APPLY";

/// Callback acquiring an exclusive workspace lease conflicting with run admission (`try_share`).
pub type WorkspaceLeaseAcquirer =
    Arc<dyn Fn(&Path) -> Result<Option<WorkspaceLeaseGuard>, String> + Send + Sync>;

/// Callback recording completed slow async-worker sections for watchdog call-site attribution.
pub type WatchdogSiteRecorder = Arc<dyn Fn(&'static str, Duration, Instant) + Send + Sync>;

/// Compact read-only JSON summary of a [`DiskGcReport`] (scalar fields only, omitting `entries`),
/// built on the blocking pool so async workers never serialize large entry lists.
pub fn disk_gc_summary_json(report: &DiskGcReport) -> serde_json::Value {
    serde_json::json!({
        "scannedAt": report.scanned_at,
        "dryRun": report.dry_run,
        "lowDiskTriggered": report.low_disk_triggered,
        "freeBytesBefore": report.free_bytes_before,
        "freeBytesAfter": report.free_bytes_after,
        "scannedRoots": report.scanned_roots,
        "scannedWorktrees": report.scanned_worktrees,
        "reclaimableBytes": report.reclaimable_bytes,
        "reclaimedBytes": report.reclaimed_bytes,
        "removedEntries": report.removed_entries,
        "skippedEntries": report.skipped_entries,
        "refusedEntries": report.refused_entries,
    })
}

/// Cancellable host environment wrapper used by background loops so shutdown stops in-flight
/// blocking passes, re-checks live card activity, and acquires exclusive workspace leases.
pub struct LiveDiskGcEnv {
    cancel: CancellationToken,
    is_active: Arc<dyn Fn(&Path) -> bool + Send + Sync>,
    acquire_lease: WorkspaceLeaseAcquirer,
}

impl LiveDiskGcEnv {
    pub fn new(
        cancel: CancellationToken,
        is_active: Arc<dyn Fn(&Path) -> bool + Send + Sync>,
        acquire_lease: WorkspaceLeaseAcquirer,
    ) -> Self {
        Self {
            cancel,
            is_active,
            acquire_lease,
        }
    }
}

impl DiskGcEnv for LiveDiskGcEnv {
    fn now(&self) -> SystemTime {
        SystemDiskGcEnv.now()
    }

    fn free_bytes(&self, path: &Path) -> Option<u64> {
        SystemDiskGcEnv.free_bytes(path)
    }

    fn is_git_worktree_dirty(&self, worktree: &Path) -> Result<bool, String> {
        run_sanitized_git_has_output(
            worktree,
            &["status", "--porcelain=v1", "--untracked-files=normal"],
            &|| self.cancel.is_cancelled(),
        )
    }

    fn has_git_tracked_files(&self, worktree: &Path, relative_path: &Path) -> Result<bool, String> {
        let Some(rel) = relative_path.to_str() else {
            return Err("non-UTF-8 artifact path cannot be verified with git ls-files".to_owned());
        };
        run_sanitized_git_has_output(worktree, &["ls-files", "--", rel], &|| {
            self.cancel.is_cancelled()
        })
    }

    fn is_pid_alive(&self, pid: u32) -> bool {
        SystemDiskGcEnv.is_pid_alive(pid)
    }

    fn is_file_locked(&self, path: &Path) -> bool {
        SystemDiskGcEnv.is_file_locked(path)
    }

    fn is_worktree_active(&self, worktree: &Path) -> bool {
        (self.is_active)(worktree)
    }

    fn try_acquire_workspace_lease(
        &self,
        worktree: &Path,
    ) -> Result<Option<WorkspaceLeaseGuard>, String> {
        (self.acquire_lease)(worktree)
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

/// Spawn a cancellable background disk GC loop that builds its pass inputs, runs GC, and
/// serializes the compact summary on Tokio's blocking pool so async workers stay unblocked.
pub fn spawn_disk_gc_loop<B, A, R>(
    schedule: DiskGcScheduleConfig,
    cancel: CancellationToken,
    build_pass: B,
    is_active: A,
    acquire_lease: WorkspaceLeaseAcquirer,
    mut on_report: R,
) -> JoinHandle<()>
where
    B: Fn() -> (Vec<DiskGcRoot>, DiskGcPolicy) + Send + Sync + 'static,
    A: Fn(&Path) -> bool + Send + Sync + 'static,
    R: FnMut(DiskGcReport, serde_json::Value) + Send + 'static,
{
    let build_pass = Arc::new(build_pass);
    let is_active = Arc::new(is_active);
    let interval = schedule.interval.max(MIN_GC_SCHEDULE_INTERVAL);
    let first_tick = tokio::time::Instant::now() + schedule.initial_delay;
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval_at(first_tick, interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                _ = ticker.tick() => {
                    let builder = build_pass.clone();
                    let pass_env = LiveDiskGcEnv::new(
                        cancel.clone(),
                        is_active.clone(),
                        acquire_lease.clone(),
                    );
                    let pass = tokio::task::spawn_blocking(move || {
                        if pass_env.is_cancelled() {
                            return None;
                        }
                        let (roots, policy) = builder();
                        if roots.is_empty() || pass_env.is_cancelled() {
                            return None;
                        }
                        let report = run_disk_gc_with_env(&roots, &policy, &pass_env);
                        let summary = disk_gc_summary_json(&report);
                        Some((report, summary))
                    });
                    match pass.await {
                        Ok(Some((report, summary))) => on_report(report, summary),
                        Ok(None) => {}
                        Err(err) => {
                            tracing::warn!(%err, "background disk GC pass failed unexpectedly");
                        }
                    }
                }
            }
        }
    })
}

/// Running host maintenance tasks (stall watchdog + optional periodic disk GC loop).
///
/// Dropping this handle cancels and aborts any running tasks immediately so unexpected drops
/// never leak background tasks or retain store handles.
pub struct HostMaintenanceRuntime {
    watchdog: Option<StallWatchdogHandle>,
    disk_gc_cancel: CancellationToken,
    disk_gc_task: Option<JoinHandle<()>>,
    diagnostics: Option<goat2_host_diagnostics::HostDiagnostics>,
}

impl HostMaintenanceRuntime {
    /// Start the always-on event-loop stall watchdog and, when `enable_disk_gc` is true and
    /// `GOAT2_DISK_GC_ENABLED != "0"`, the periodic blocking-pool disk GC loop scoped strictly to
    /// this host's own `<data_dir>/worktrees` (dry-run unless `GOAT2_DISK_GC_APPLY=1`).
    pub fn start(
        data_dir: PathBuf,
        enable_disk_gc: bool,
        list_cards: Arc<dyn Fn() -> Vec<ThreadCard> + Send + Sync>,
        acquire_lease: WorkspaceLeaseAcquirer,
        on_disk_gc_summary: Arc<dyn Fn(serde_json::Value) + Send + Sync>,
    ) -> Self {
        let watchdog =
            StallWatchdog::spawn(StallWatchdogConfig::default(), CancellationToken::new());
        let delivery_metrics = watchdog.metrics();

        let disk_gc_cancel = CancellationToken::new();
        let env_enabled = std::env::var(DISK_GC_ENABLED_ENV).as_deref() != Ok("0");
        let disk_gc_task = if enable_disk_gc && env_enabled {
            let dry_run = std::env::var(DISK_GC_APPLY_ENV).as_deref() != Ok("1");
            let live_cards = list_cards.clone();
            Some(spawn_disk_gc_loop(
                DiskGcScheduleConfig::default(),
                disk_gc_cancel.clone(),
                move || {
                    let roots = host_gc_roots(&data_dir);
                    let active_worktrees = active_worktrees_from_cards(&list_cards());
                    let policy = DiskGcPolicy {
                        dry_run,
                        active_worktrees,
                        data_dir: Some(data_dir.clone()),
                        ..DiskGcPolicy::default()
                    };
                    (roots, policy)
                },
                move |candidate| {
                    let active =
                        canonicalize_active_set(&active_worktrees_from_cards(&live_cards()));
                    matches_active_worktree(candidate, &active)
                },
                acquire_lease,
                move |_report, summary| {
                    delivery_metrics.measure_worker_site(
                        "maintenance::disk_gc::report_delivery",
                        || {
                            on_disk_gc_summary(summary);
                        },
                    );
                },
            ))
        } else {
            None
        };

        Self {
            watchdog: Some(watchdog),
            disk_gc_cancel,
            disk_gc_task,
            diagnostics: None,
        }
    }

    /// Start the host maintenance runtime wired to the host's thread store, worktree lease guard,
    /// and optional diagnostics collector.
    ///
    /// Diagnostics probes are attached immediately and automatically cleared when the runtime
    /// shuts down or is dropped.
    pub fn start_host(
        data_dir: &Path,
        enable_disk_gc: bool,
        store: &Arc<dyn goat2_host_store::ThreadStore>,
        diagnostics: Option<&goat2_host_diagnostics::HostDiagnostics>,
    ) -> Self {
        let store = store.clone();
        let diag = diagnostics.cloned();
        let gc_diag = diag.clone();
        let mut rt = Self::start(
            data_dir.to_path_buf(),
            enable_disk_gc,
            Arc::new(move || store.cards()),
            Arc::new(|wt| {
                goat2_host_worktree::lease::try_lease(wt)
                    .map(|g| Some(Box::new(g) as _))
                    .ok_or_else(|| "worktree lease held".to_owned())
            }),
            Arc::new(move |v| {
                if let Some(d) = &gc_diag {
                    d.report_disk_gc_json(v);
                }
            }),
        );
        if let Some(d) = &diag {
            d.attach_event_loop_watchdog_json(rt.watchdog_json_probe());
            d.attach_slow_op_observer(rt.watchdog_site_recorder());
        }
        rt.diagnostics = diag;
        rt
    }

    #[must_use]
    pub fn watchdog_metrics(&self) -> Arc<StallWatchdogMetrics> {
        self.watchdog
            .as_ref()
            .expect("watchdog lives until shutdown or drop")
            .metrics()
    }

    /// Read-only JSON snapshot probe suitable for [`goat2_host_diagnostics::HostDiagnostics`].
    #[must_use]
    pub fn watchdog_json_probe(&self) -> Arc<dyn Fn() -> serde_json::Value + Send + Sync> {
        let metrics = self.watchdog_metrics();
        Arc::new(move || serde_json::to_value(metrics.snapshot()).unwrap_or_default())
    }

    /// Callback wired into async-worker sections (such as diagnostics snapshot assembly) so slow
    /// synchronous work on Tokio workers attributes subsequent watchdog stall samples.
    #[must_use]
    pub fn watchdog_site_recorder(&self) -> WatchdogSiteRecorder {
        let metrics = self.watchdog_metrics();
        Arc::new(move |site, took, at| metrics.record_completed_site(site, took, at))
    }

    /// Cancel and await all running maintenance tasks.
    pub async fn shutdown(mut self) {
        if let Some(diag) = self.diagnostics.take() {
            diag.clear_event_loop_watchdog();
        }
        self.disk_gc_cancel.cancel();
        if let Some(watchdog) = self.watchdog.take() {
            let _ = watchdog.stop().await;
        }
        if let Some(task) = self.disk_gc_task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for HostMaintenanceRuntime {
    fn drop(&mut self) {
        if let Some(diag) = self.diagnostics.take() {
            diag.clear_event_loop_watchdog();
        }
        self.disk_gc_cancel.cancel();
        if let Some(watchdog) = self.watchdog.take() {
            watchdog.cancel();
        }
        if let Some(task) = self.disk_gc_task.take() {
            task.abort();
        }
    }
}

/// Convenience entrypoint for [`HostMaintenanceRuntime::start_host`].
pub fn start_host(
    data_dir: &Path,
    enable_disk_gc: bool,
    store: &Arc<dyn goat2_host_store::ThreadStore>,
    diagnostics: Option<&goat2_host_diagnostics::HostDiagnostics>,
) -> HostMaintenanceRuntime {
    HostMaintenanceRuntime::start_host(data_dir, enable_disk_gc, store, diagnostics)
}

/// Default managed root scoped strictly to this host's own `<data_dir>/worktrees`.
#[must_use]
pub fn host_gc_roots(data_dir: &Path) -> Vec<DiskGcRoot> {
    vec![DiskGcRoot::worktrees(data_dir.join("worktrees"))]
}

/// Collect active worktree and workspace paths from all non-archived thread cards.
#[must_use]
pub fn active_worktrees_from_cards(cards: &[ThreadCard]) -> BTreeSet<PathBuf> {
    let mut active = BTreeSet::new();
    for card in cards {
        if card.archived_at.is_some() {
            continue;
        }
        let resolved = card.resolved_cwd();
        if !resolved.is_empty() {
            active.insert(PathBuf::from(resolved));
        }
        if let Some(workspace) = &card.workspace {
            let root = workspace.root.trim();
            if !root.is_empty() {
                active.insert(PathBuf::from(root));
            }
            if let Some(wt) = workspace.worktree_path.as_deref().map(str::trim)
                && !wt.is_empty()
            {
                active.insert(PathBuf::from(wt));
            }
        }
        if let Some(cwd) = card.effective_cwd.as_deref().map(str::trim)
            && !cwd.is_empty()
        {
            active.insert(PathBuf::from(cwd));
        }
    }
    active
}
