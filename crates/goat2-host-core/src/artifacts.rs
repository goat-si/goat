//! The private local artifact store (GOAT Artifacts P1-A, `docs/design/artifacts-p1a.md`) on the host:
//! the `artifacts_store_enabled` switch, opening the store at host open, and detaching artifacts
//! from threads that are deleted for good.
//!
//! Off by default (PART1 rule 6: a feature split across lanes ships behind a switch until its last
//! piece lands). P1-A gives clients nothing to call, so no capability string is advertised; P1-B
//! adds `artifacts/1` with the `artifact.*` tools.

use std::collections::HashSet;
use std::path::Path;

use goat2_contracts::ThreadId;
use goat2_host_store::artifacts::{ArtifactStore, ArtifactStoreConfig};

use crate::core::Host;

/// `GOAT2_ARTIFACTS_STORE=1` turns the store on when `HostOptions::artifacts_store_enabled` is
/// `None`; any other value or none leaves it off. Read once when the host is made.
pub const SWITCH_ENV: &str = "GOAT2_ARTIFACTS_STORE";

/// The switch as the environment sets it.
pub fn enabled_from_env() -> bool {
    std::env::var(SWITCH_ENV).is_ok_and(|v| v.trim() == "1")
}

/// Opens the store when the switch is on. A store that cannot open (another process owns it, a
/// newer schema, an I/O error) leaves the host running without it.
pub(crate) fn open_store(enabled: bool, data_dir: &Path, host_id: &str) -> Option<ArtifactStore> {
    if !enabled {
        return None;
    }
    match ArtifactStore::open(ArtifactStoreConfig::new(data_dir, host_id)) {
        Ok((store, report)) => {
            if report != Default::default() {
                tracing::info!(?report, "artifact store recovered at open");
            }
            Some(store)
        }
        Err(error) => {
            tracing::warn!(
                code = error.code.as_str(),
                detail = error.detail,
                "artifact store is not available"
            );
            None
        }
    }
}

/// Artifact changes a slow `subscribe_artifacts` client may fall behind by before it skips ahead
/// (it can re-list; the frames are metadata hints).
pub(crate) const UPDATES_CAPACITY: usize = 256;

impl Host {
    /// Tells `subscribe_artifacts` clients about a committed artifact change (none listening is fine).
    pub(crate) fn publish_artifact_update(
        &self,
        artifact: goat2_contracts::ArtifactRecord,
        deleted: bool,
    ) {
        let _ = self
            .inner
            .artifact_updates
            .send(crate::api::ArtifactUpdate { artifact, deleted });
    }

    /// The artifact store, when the switch is on and it opened.
    pub fn artifact_store(&self) -> Option<&ArtifactStore> {
        self.inner.artifacts.as_ref()
    }

    /// Detaches (`thread_id = NULL`) artifacts whose thread is gone for good: no live card and no
    /// unexpired, unrestored delete receipt. A soft-deleted thread keeps its artifacts linked, so a
    /// restore finds them; the artifacts themselves are never deleted. Blocking (SQLite); returns
    /// how many artifacts it detached.
    pub fn detach_gone_artifact_threads(&self) -> u64 {
        if self.artifact_store().is_none() {
            return 0;
        }
        let _guard = crate::thread_actions::RECEIPTS_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.detach_gone_artifact_threads_locked()
    }

    /// [Host::detach_gone_artifact_threads] for a caller that already holds `RECEIPTS_LOCK`. The
    /// lock is what makes the card and receipt reads agree: a soft delete commits its receipt
    /// under it before it removes the card, and a restore holds it while it brings the card back,
    /// so a thread without a card here either has a recoverable receipt or is gone for good.
    pub(crate) fn detach_gone_artifact_threads_locked(&self) -> u64 {
        let Some(store) = self.artifact_store() else {
            return 0;
        };
        let Ok(linked) = store.thread_ids() else {
            return 0;
        };
        if linked.is_empty() {
            return 0;
        }
        let Ok(receipts) = crate::thread_actions::read_delete_receipts(&self.inner.opts.data_dir)
        else {
            return 0;
        };
        let now = crate::thread_actions::rules::now_ms();
        let recoverable: HashSet<ThreadId> = receipts
            .into_iter()
            .filter(|r| {
                r.restored_at.is_none() && !crate::thread_actions::is_receipt_expired(r, now)
            })
            .map(|r| r.thread_id)
            .collect();
        let mut detached = 0;
        for thread_id in linked {
            if self.inner.store.card(&thread_id).is_none() && !recoverable.contains(&thread_id) {
                detached += store.detach_thread(&thread_id).unwrap_or(0);
            }
        }
        detached
    }

    /// [Host::detach_gone_artifact_threads] off the async runtime.
    pub(crate) async fn detach_gone_artifact_threads_async(&self) {
        if self.artifact_store().is_none() {
            return;
        }
        let host = self.clone();
        let _ = tokio::task::spawn_blocking(move || host.detach_gone_artifact_threads()).await;
    }
}
