//! Storage cleanup state (Part 5 / C5-37): the latest cleanup report and its subscribers.
//!
//! Lifted from v1 `apps/server/src/storageCleanup.ts` @ `916b5ccc1b2`: `reportRef`
//! (`SubscriptionRef.make<StorageCleanupReport | null>(null)`, :955) and `reports` (:165), the
//! stream behind `server.getStorageCleanupReport`. As in v1 the report lives in memory only: a
//! restarted host has no report until its next cleanup run, and subscribers see "no report yet".
//! The run that publishes reports, the preview gate and restore are the next slices.

use std::sync::Arc;

use goat2_contracts::storage_cleanup::StorageCleanupReport;
use tokio::sync::{Notify, watch};

/// The latest report (`None` until a run finishes), shared by every subscriber.
pub struct StorageCleanup {
    report: watch::Sender<Option<Arc<StorageCleanupReport>>>,
    /// One cleanup run at a time on this host, and no preview response while one runs: no
    /// duplicate scans, no folder removed twice, no lost seen/confirm (worktree/cleanup_run.rs).
    run_lock: Arc<tokio::sync::Mutex<()>>,
    /// Coalesced wake for the automatic cleanup schedule (v1 `makeStorageCleanupWorker` capacity 1).
    wake: Arc<Notify>,
}

impl Default for StorageCleanup {
    fn default() -> Self {
        Self {
            report: watch::channel(None).0,
            run_lock: Arc::default(),
            wake: Arc::new(Notify::new()),
        }
    }
}

impl StorageCleanup {
    /// This host's cleanup lock (held by a run, and by a preview response's file update).
    pub fn run_lock(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.run_lock.clone()
    }

    /// Ask the automatic cleanup schedule for a sweep (coalesced: at most one queued wake).
    pub fn request_sweep(&self) {
        self.wake.notify_one();
    }

    pub(crate) fn wake(&self) -> Arc<Notify> {
        self.wake.clone()
    }

    /// The latest report now and on every change (v1 `reports`).
    pub fn watch(&self) -> watch::Receiver<Option<Arc<StorageCleanupReport>>> {
        self.report.subscribe()
    }

    /// v1 `SubscriptionRef.set(reportRef, report)`: every subscriber gets the new report.
    pub fn publish(&self, report: StorageCleanupReport) {
        self.report.send_replace(Some(Arc::new(report)));
    }

    pub fn latest(&self) -> Option<Arc<StorageCleanupReport>> {
        self.report.borrow().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::storage_cleanup::StorageCleanupReport;

    #[tokio::test]
    async fn subscribers_see_none_then_every_published_report() {
        let cleanup = StorageCleanup::default();
        let mut early = cleanup.watch();
        assert!(early.borrow_and_update().is_none());
        let report: StorageCleanupReport = serde_json::from_value(serde_json::json!({
            "trigger": "manual",
            "startedAt": "2026-12-01T00:00:00.000Z",
            "finishedAt": "2026-12-01T00:00:01.000Z",
            "entries": [],
            "counts": {"removed": 0, "kept": 0, "failed": 0},
            "omittedCount": 0,
            "bytesFreed": 0
        }))
        .unwrap();
        cleanup.publish(report.clone());
        early.changed().await.unwrap();
        assert_eq!(early.borrow_and_update().as_deref(), Some(&report));
        // A later subscriber starts from the latest report.
        assert_eq!(cleanup.watch().borrow().as_deref(), Some(&report));
        assert_eq!(cleanup.latest().as_deref(), Some(&report));
    }
}
