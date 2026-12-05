//! Host-derived storage cleanup candidates and selection validation.
//!
//! These operations do not authorize or perform removal. The caller must use a
//! durable, person-approved request and revalidate the complete plan before effects.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use goat2_contracts::{
    StorageCleanupApproval, StorageCleanupApprovalStatus, StorageCleanupCandidate,
    StorageCleanupCandidates, ThreadId,
};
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
            "Inventory is bounded; snapshots and other storage categories are not included.".into(),
        ],
    })
}

/// Resolve every selected host ID afresh; reject the whole selection on any uncertainty.
pub async fn resolve_selection(
    host: &Host,
    ids: &[String],
) -> Result<Vec<PlanItem>, InventoryError> {
    Ok(resolve_owned_selection(host, ids).await?.1)
}

async fn resolve_owned_selection(
    host: &Host,
    ids: &[String],
) -> Result<(ThreadId, Vec<PlanItem>), InventoryError> {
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
    let mut owner: Option<ThreadId> = None;
    for id in ids {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(invalid)?;
        let row = storage_candidates::resolve(host, id, MAX_ITEMS, remaining, limits(deadline))
            .await?
            .ok_or_else(invalid)?;
        let row_owner = row.thread_id.as_deref().map(ThreadId::new).ok_or_else(|| {
            InventoryError::InvalidRequest(
                "Storage selection has no valid owner thread for approval".into(),
            )
        })?;
        if owner
            .as_ref()
            .is_some_and(|existing| existing != &row_owner)
        {
            return Err(InventoryError::InvalidRequest(
                "Storage selection has more than one owner thread; request approval separately"
                    .into(),
            ));
        }
        owner = Some(row_owner);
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
    Ok((owner.ok_or_else(invalid)?, items))
}

/// Resolve the owner and selection on the host before opening an approval card.
pub async fn request(
    host: &Host,
    client_request_id: &str,
    ids: &[String],
    thread: Option<&ThreadId>,
) -> Result<StorageCleanupApproval, crate::api::CommandError> {
    use crate::api::{Reason, command_error};
    if client_request_id.is_empty()
        || client_request_id.len() > 256
        || client_request_id.chars().any(char::is_control)
    {
        return Err(command_error(
            Reason::InvalidRequest,
            "Invalid client request ID",
        ));
    }
    let (owner, items) = resolve_owned_selection(host, ids)
        .await
        .map_err(|e| command_error(Reason::InvalidRequest, e.to_string()))?;
    if thread.is_some_and(|thread| thread != &owner) {
        return Err(command_error(
            Reason::InvalidRequest,
            "Approval thread must match the selected worktree owner",
        ));
    }
    let card = host
        .inner
        .store
        .card_checked(&owner)
        .map_err(|_| command_error(Reason::NotAvailable, "Approval owner could not be checked"))?
        .ok_or_else(|| {
            command_error(
                Reason::InvalidRequest,
                "Approval owner thread is unavailable",
            )
        })?;
    if card.kind != goat2_contracts::ThreadKind::User {
        return Err(command_error(
            Reason::InvalidRequest,
            "Approval owner must be a user thread",
        ));
    }
    let opened = super::storage_request::open(host, &owner, client_request_id, &items)
        .map_err(|_| command_error(Reason::NotAvailable, "Could not open the storage approval"))?;
    let expires_at = i64::try_from(opened.expires_at_ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .ok_or_else(|| command_error(Reason::NotAvailable, "Storage approval expiry is invalid"))?
        .to_rfc3339();
    Ok(StorageCleanupApproval {
        status: StorageCleanupApprovalStatus::NeedsHuman,
        approval_token: opened.token,
        plan_hash: opened.plan_hash,
        request_id: opened.request_id.to_string(),
        thread_id: opened.thread_id,
        expires_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, sync::Arc};

    #[cfg(unix)]
    #[tokio::test]
    async fn request_uses_host_selection_and_replays_same_ticket() {
        use crate::store::ThreadStore;
        use goat2_contracts::{
            FollowUpMode, LogEvent, ProjectId, ProjectText, ThreadChanged, ThreadCreated,
            ThreadKind,
        };
        let dir = tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = dir.path().join("repo");
        let data = dir.path().join("data");
        let wt = data.join("worktrees/project/checkout");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
        let git = |args: &[&str]| {
            let result = goat2_host_testkit::git()
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@goat.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "git fixture failed: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join("file"), "fixture").unwrap();
        git(&["add", "file"]);
        git(&["commit", "-q", "-m", "fixture"]);
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&[
            "worktree",
            "add",
            "-q",
            "-b",
            "cleanup",
            wt.to_str().unwrap(),
            "main",
        ]);
        let projects =
            crate::projects::Projects::open(crate::projects::ProjectsOptions::for_data_dir(&data))
                .unwrap();
        projects
            .create(crate::projects::ProjectCreate {
                project_id: ProjectId::new("proj"),
                title: ProjectText::parse("proj").unwrap(),
                workspace_root: root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
        drop(projects);
        let store = Arc::new(crate::store::LaneAStore::open(&data).unwrap().0);
        let owner = ThreadId::new("owner");
        let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        let workspace = serde_json::from_value(serde_json::json!({"mode":"worktree", "root":root, "worktreePath":wt, "branch":"cleanup", "baseRef":null, "managed":true, "preparation":null})).unwrap();
        store
            .create(
                &owner,
                ThreadCreated {
                    kind: ThreadKind::User,
                    title: "Owner".into(),
                    project_id: Some(ProjectId::new("proj")),
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: Some(workspace),
                    client_request_id: None,
                    request_hash: None,
                    engine: card.engine,
                    follow_up_mode: FollowUpMode::Followup,
                    bot_work_kind: None,
                },
            )
            .unwrap();
        store
            .append(
                &owner,
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    archived_at: Some(Some("2026-01-01T00:00:00Z".into())),
                    ..Default::default()
                }))],
            )
            .unwrap();
        let checkout = crate::worktree::prepare::CreatedCheckout {
            path: wt.display().to_string(),
            branch: "cleanup".into(),
        };
        crate::worktree::ownership_receipt::record(&data, &owner, &root, &checkout).unwrap();
        assert_eq!(
            crate::worktree::ownership_receipt::check(&data, &owner, &root, &checkout),
            crate::worktree::ownership_receipt::Ownership::Confirmed,
            "fixture ownership receipt was not recorded"
        );
        let host = Host::open_with_factories(
            crate::core::HostOptions::new(
                data.clone(),
                1,
                "test".into(),
                dir.path().display().to_string(),
            ),
            store,
            BTreeMap::new(),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        let rows = candidates(&host).await.unwrap();
        let row = rows
            .items
            .iter()
            .find(|row| row.thread_id.as_ref() == Some(&owner))
            .unwrap();
        assert!(row.eligible, "{}", row.reason);
        let ids = vec![row.item_id.clone()];
        let first = request(&host, "client", &ids, None).await.unwrap();
        let retry = request(&host, "client", &ids, Some(&owner)).await.unwrap();
        assert_eq!(first, retry);
        assert_eq!(first.thread_id, owner);
        assert!(
            request(&host, "other", &ids, Some(&ThreadId::new("wrong")))
                .await
                .is_err()
        );
        assert!(
            request(&host, "other", &["unknown".into()], None)
                .await
                .is_err()
        );
        std::fs::write(wt.join("file"), "changed after request").unwrap();
        assert!(request(&host, "client", &ids, None).await.is_err());
        assert_eq!(
            host.inner.store.fold(&owner).unwrap().open_requests.len(),
            1
        );
        host.shutdown().await;
    }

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
