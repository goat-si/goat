//! Host-only identity and lookup for bounded snapshot inventory.
//!
//! Lookup does not authorize deletion. A caller must bind the exact snapshot to a
//! person-visible approval, claim it once, and revalidate before using a removal API.

use crate::worktree::snapshot::{SnapshotRow, SnapshotStore};
use goat2_host_diagnostics::storage_approval::{PlanItem, PlanTarget, plan_hash};
use sha2::{Digest, Sha256};

const MAX_ROWS: usize = 1000;

/// Stable opaque identifier for the ledger's owner, exact ref, and commit.
pub fn candidate_id(row: &SnapshotRow) -> String {
    let mut hash = Sha256::new();
    hash.update(b"goat2-storage-snapshot-v1\0");
    for value in [&row.thread_id, &row.snapshot_ref, &row.snapshot_sha] {
        hash.update((value.len() as u64).to_be_bytes());
        hash.update(value.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

fn select(
    rows: Vec<SnapshotRow>,
    id: &str,
    thread_id: Option<&str>,
) -> Result<Option<SnapshotRow>, &'static str> {
    let mut matches = rows.into_iter().filter(|row| candidate_id(row) == id);
    let Some(row) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() || thread_id.is_some_and(|owner| row.thread_id != owner) {
        return Err("snapshot identity is ambiguous or outside approval scope");
    }
    Ok(Some(row))
}

/// Read recent ledger entries and resolve an ID in a specific owner scope.
/// An absent entry, an ambiguous entry, and a ledger error are distinct failures;
/// clients never supply a path, ref, or commit to this lookup.
pub fn resolve(
    store: &SnapshotStore,
    now_ms: i64,
    id: &str,
    thread_id: &str,
) -> Result<Option<SnapshotRow>, String> {
    let rows = store.storage_rows(now_ms, MAX_ROWS)?;
    select(rows, id, Some(thread_id)).map_err(str::to_owned)
}

/// Derive the owner and target from a host ID for a new person-approval request.
pub fn resolve_unscoped_plan(
    store: &SnapshotStore,
    now_ms: i64,
    id: &str,
) -> Result<Option<(String, PlanItem)>, String> {
    let rows = store.storage_rows(now_ms, MAX_ROWS)?;
    let Some(row) = select(rows, id, None).map_err(str::to_owned)? else {
        return Ok(None);
    };
    Ok(Some((row.thread_id.clone(), project(&row)?)))
}

/// Convert verified ledger metadata into an exact plan. Object bytes are logical,
/// not recoverable bytes. Unknown measurements stay report-only.
pub fn project(row: &SnapshotRow) -> Result<PlanItem, String> {
    let bytes = row
        .accounted_object_bytes
        .filter(|bytes| *bytes <= goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER)
        .ok_or_else(|| "snapshot object size is unavailable".to_owned())?;
    let path = row
        .workspace_root
        .to_str()
        .ok_or_else(|| "snapshot repository path cannot be represented".to_owned())?
        .to_owned();
    let encoded =
        serde_json::to_vec(row).map_err(|_| "snapshot metadata cannot be encoded".to_owned())?;
    let mut hash = Sha256::new();
    hash.update(b"goat2-storage-snapshot-metadata-v1\0");
    hash.update(encoded);
    let item = PlanItem {
        item_id: candidate_id(row),
        path: path.clone(),
        bytes,
        mtime_hash: format!("{:x}", hash.finalize()),
        target: PlanTarget::Snapshot {
            repository_path: path,
            ref_name: row.snapshot_ref.clone(),
            sha: row.snapshot_sha.clone(),
            owner_thread: row.thread_id.clone(),
        },
    };
    plan_hash("snapshot-validation", std::slice::from_ref(&item)).map_err(str::to_owned)?;
    Ok(item)
}

/// Resolve and project from the current host ledger; client IDs never supply Git refs or paths.
pub fn resolve_plan(
    store: &SnapshotStore,
    now_ms: i64,
    id: &str,
    thread_id: &str,
) -> Result<Option<PlanItem>, String> {
    resolve(store, now_ms, id, thread_id)?
        .as_ref()
        .map(project)
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn row() -> SnapshotRow {
        SnapshotRow {
            thread_id: "thread".into(),
            project_id: None,
            workspace_root: PathBuf::from("/repo"),
            worktree_path: PathBuf::from("/worktree"),
            branch: None,
            base_ref: None,
            head_sha: "head".into(),
            snapshot_ref: "refs/goat/snapshots/one".into(),
            snapshot_sha: "1234567890123456789012345678901234567890".into(),
            reason: "test".into(),
            created_at: 1,
            restored_at: None,
            accounted_object_bytes: None,
        }
    }

    #[test]
    fn resolves_exact_snapshot_and_refuses_wrong_scope_or_duplicate() {
        let item = row();
        let id = candidate_id(&item);
        assert_eq!(
            select(vec![item.clone()], &id, Some("thread"))
                .unwrap()
                .unwrap()
                .snapshot_ref,
            item.snapshot_ref
        );
        assert!(select(vec![item.clone()], &id, Some("other")).is_err());
        assert!(select(vec![item.clone(), item.clone()], &id, Some("thread")).is_err());
        let mut changed = item;
        changed.snapshot_sha = "other".into();
        assert!(
            select(vec![changed], &id, Some("thread"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn projection_binds_snapshot_and_does_not_guess_missing_bytes() {
        let mut item = row();
        assert!(project(&item).is_err());
        item.accounted_object_bytes = Some(42);
        let first = project(&item).unwrap();
        assert_eq!(first.bytes, 42);
        assert!(
            matches!(&first.target, PlanTarget::Snapshot { ref_name, .. } if ref_name == &item.snapshot_ref)
        );
        item.created_at += 1;
        assert_ne!(first.mtime_hash, project(&item).unwrap().mtime_hash);
    }
}
