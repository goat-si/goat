//! Host-derived storage cleanup candidates and selection validation.
//!
//! These operations do not authorize or perform removal. The caller must use a
//! durable, person-approved request and revalidate the complete plan before effects.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use goat2_contracts::{StorageCleanupCandidate, StorageCleanupCandidates, ThreadId};
use goat2_host_diagnostics::{storage_approval::PlanItem, storage_measure::ScanLimits};

use crate::{
    core::Host,
    worktree::{inventory::InventoryError, storage_candidates},
};

const MAX_ITEMS: usize = 100;
const SCAN_TIME: Duration = Duration::from_secs(10);
const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 128;

fn limits(deadline: Instant) -> ScanLimits {
    ScanLimits {
        max_entries: MAX_ENTRIES,
        max_depth: MAX_DEPTH,
        deadline,
    }
}

/// Return only the host inventory. Unknown or unverified rows are report-only.
pub async fn candidates(host: &Host) -> Result<StorageCleanupCandidates, InventoryError> {
    let deadline = Instant::now() + SCAN_TIME;
    let result = storage_candidates::list(host, MAX_ITEMS, SCAN_TIME, limits(deadline)).await?;
    Ok(StorageCleanupCandidates {
        items: result
            .rows
            .into_iter()
            .map(|row| {
                let bytes = row.metadata.as_ref().and_then(|m| {
                    (m.logical_bytes <= goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER)
                        .then_some(m.logical_bytes)
                });
                let eligible = bytes.is_some() && row.path.to_str().is_some();
                StorageCleanupCandidate {
                    item_id: row.id,
                    kind: "worktree".into(),
                    path: row.path.to_string_lossy().into_owned(),
                    bytes,
                    eligible,
                    reason: if row.path.to_str().is_none() {
                        "worktree path cannot be represented".into()
                    } else if row.metadata.is_some() && bytes.is_none() {
                        "measurement exceeds wire limit".into()
                    } else {
                        row.reason
                    },
                    thread_id: row.thread_id.map(ThreadId::new),
                    snapshot_ref: None,
                }
            })
            .collect(),
        partial: result.partial,
        omissions: vec![
            "Ownerless and unregistered worktrees and other storage categories are not included."
                .into(),
        ],
    })
}

/// Resolve every selected host ID afresh; reject the whole selection on any uncertainty.
pub async fn resolve_selection(
    host: &Host,
    ids: &[String],
) -> Result<Vec<PlanItem>, InventoryError> {
    let invalid = || {
        InventoryError::InvalidRequest("Storage selection is invalid, stale or unavailable".into())
    };
    if ids.is_empty() || ids.len() > MAX_ITEMS || ids.iter().any(|id| id.is_empty()) {
        return Err(invalid());
    }
    let mut unique = HashSet::new();
    if ids.iter().any(|id| !unique.insert(id)) {
        return Err(invalid());
    }
    let deadline = Instant::now() + SCAN_TIME;
    let mut items = Vec::with_capacity(ids.len());
    for id in ids {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(invalid)?;
        let row = storage_candidates::resolve(host, id, MAX_ITEMS, remaining, limits(deadline))
            .await?
            .ok_or_else(invalid)?;
        let metadata = row.metadata.ok_or_else(invalid)?;
        if metadata.logical_bytes > goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER {
            return Err(invalid());
        }
        let path = row.path.to_str().ok_or_else(invalid)?.to_owned();
        let mut stamp = String::with_capacity(64);
        use std::fmt::Write;
        for byte in metadata.stamp {
            write!(&mut stamp, "{byte:02x}").expect("writing to String");
        }
        items.push(PlanItem {
            item_id: row.id,
            path,
            bytes: metadata.logical_bytes,
            mtime_hash: stamp,
        });
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, sync::Arc};

    #[tokio::test]
    async fn rejects_empty_duplicate_and_unknown_selection() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
        let host = Host::open_with_factories(
            crate::core::HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "test".into(),
                dir.path().display().to_string(),
            ),
            store,
            BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        assert!(resolve_selection(&host, &[]).await.is_err());
        assert!(
            resolve_selection(&host, &["a".into(), "a".into()])
                .await
                .is_err()
        );
        assert!(resolve_selection(&host, &["unknown".into()]).await.is_err());
        host.shutdown().await;
    }
}
