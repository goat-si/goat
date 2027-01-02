//! Host-level maintenance coordinator combining the always-on Tokio event-loop stall watchdog
//! and periodic background worktree/build-artifact disk GC loop.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::ThreadCard;
use goat2_host_kit::cancel::CancellationToken;
use tokio::task::JoinHandle;

use super::disk_gc::{
    DiskGcPolicy, DiskGcReport, DiskGcRoot, DiskGcScheduleConfig, spawn_disk_gc_loop,
};
use super::stall_watchdog::{
    StallWatchdog, StallWatchdogConfig, StallWatchdogHandle, StallWatchdogMetrics,
};

const DISK_GC_ENABLED_ENV: &str = "GOAT2_DISK_GC_ENABLED";
const DISK_GC_DRY_RUN_ENV: &str = "GOAT2_DISK_GC_DRY_RUN";

/// Running host maintenance tasks (stall watchdog + optional periodic disk GC loop).
pub struct HostMaintenanceRuntime {
    watchdog: StallWatchdogHandle,
    disk_gc_cancel: CancellationToken,
    disk_gc_task: Option<JoinHandle<()>>,
}

impl HostMaintenanceRuntime {
    /// Start the always-on event-loop stall watchdog and, when `enable_disk_gc` is true and
    /// `GOAT2_DISK_GC_ENABLED != "0"`, the periodic blocking-pool disk GC loop.
    pub fn start(
        data_dir: PathBuf,
        enable_disk_gc: bool,
        active_runs: tokio::sync::watch::Receiver<usize>,
        list_cards: Arc<dyn Fn() -> Vec<ThreadCard> + Send + Sync>,
        on_disk_gc: Arc<dyn Fn(DiskGcReport) + Send + Sync>,
    ) -> Self {
        let watchdog = StallWatchdog::spawn_with_attribution(
            StallWatchdogConfig::default(),
            CancellationToken::new(),
            Some(Arc::new(move || {
                Some(format!(
                    "tokio_event_loop:active_runs={}",
                    *active_runs.borrow()
                ))
            })),
        );

        let disk_gc_cancel = CancellationToken::new();
        let env_enabled = std::env::var(DISK_GC_ENABLED_ENV).as_deref() != Ok("0");
        let disk_gc_task = if enable_disk_gc && env_enabled {
            let dry_run = std::env::var(DISK_GC_DRY_RUN_ENV).as_deref() == Ok("1");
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
                move |report| on_disk_gc(report),
            ))
        } else {
            None
        };

        Self {
            watchdog,
            disk_gc_cancel,
            disk_gc_task,
        }
    }

    #[must_use]
    pub fn watchdog_metrics(&self) -> Arc<StallWatchdogMetrics> {
        self.watchdog.metrics()
    }

    /// Read-only JSON snapshot probe suitable for [`goat2_host_diagnostics::HostDiagnostics`].
    #[must_use]
    pub fn watchdog_json_probe(&self) -> Arc<dyn Fn() -> serde_json::Value + Send + Sync> {
        let metrics = self.watchdog.metrics();
        Arc::new(move || serde_json::to_value(metrics.snapshot()).unwrap_or_default())
    }

    /// Cancel and await all running maintenance tasks.
    pub async fn shutdown(self) {
        self.disk_gc_cancel.cancel();
        let _ = self.watchdog.stop().await;
        if let Some(task) = self.disk_gc_task {
            let _ = task.await;
        }
    }
}

/// Default managed roots scanned by the host background disk GC pass.
#[must_use]
pub fn host_gc_roots(data_dir: &Path) -> Vec<DiskGcRoot> {
    let mut roots = vec![DiskGcRoot::worktrees(data_dir.join("worktrees"))];
    if let Some(home) = goat2_engine_api::home::host_home() {
        roots.push(DiskGcRoot::scratch(
            home.join(".cache").join("goat2").join("scratch"),
        ));
    }
    roots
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
