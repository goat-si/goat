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

#[path = "build_output_rows.rs"]
mod build_output_rows;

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

async fn snapshot_plan(
    host: &Host,
    row: &crate::worktree::snapshot::SnapshotRow,
    deadline: Instant,
) -> Option<PlanItem> {
    let id = super::storage_snapshot::candidate_id(row);
    let exact = super::storage_snapshot::resolve(
        &host.inner.worktree_snapshots,
        chrono::Utc::now().timestamp_millis(),
        &id,
        &row.thread_id,
    )
    .ok()??;
    if &exact != row {
        return None;
    }
    let owner = ThreadId::new(&row.thread_id);
    let card = host.inner.store.card_checked(&owner).ok()??;
    if card.kind != goat2_contracts::ThreadKind::User {
        return None;
    }
    let plan = super::storage_snapshot::project(row).ok()?;
    let remaining = deadline.checked_duration_since(Instant::now())?;
    let valid = tokio::time::timeout(
        remaining,
        host.inner
            .worktree_snapshots
            .validate_exact(&crate::worktree::git::Git::default(), row),
    )
    .await
    .ok()?
    .ok()?;
    valid.then_some(plan)
}

/// Return only the host inventory. Unknown or unverified rows are report-only.
pub async fn candidates(host: &Host) -> Result<StorageCleanupCandidates, InventoryError> {
    let deadline = Instant::now() + SCAN_TIME;
    let result = storage_candidates::list(host, MAX_ITEMS, SCAN_TIME, limits(deadline)).await?;
    let mut items: Vec<StorageCleanupCandidate> = result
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
        .collect();
    items.extend(build_output_rows::list(
        host,
        MAX_ITEMS.saturating_sub(items.len()),
        deadline,
        MAX_ENTRIES,
    ));
    let mut snapshots = host
        .inner
        .worktree_snapshots
        .rows()
        .map_err(|_| InventoryError::Unavailable("Snapshot inventory is unavailable".into()))?;
    snapshots.sort_by_key(|row| std::cmp::Reverse(row.created_at));
    snapshots.truncate(MAX_ITEMS.saturating_sub(items.len()));
    for row in snapshots {
        let id = super::storage_snapshot::candidate_id(&row);
        let eligible = snapshot_plan(host, &row, deadline).await.is_some();
        items.push(StorageCleanupCandidate {
            item_id: id,
            kind: "snapshot".into(),
            path: row.worktree_path.to_string_lossy().into_owned(),
            bytes: row
                .accounted_object_bytes
                .filter(|n| *n <= goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER),
            eligible,
            reason: if eligible {
                "Exact snapshot ref verified; reclaimed bytes are unknown"
            } else {
                "Snapshot ownership, size or exact ref could not be verified"
            }
            .into(),
            thread_id: Some(ThreadId::new(row.thread_id)),
            snapshot_ref: Some(row.snapshot_ref),
        });
    }
    items.extend(super::storage_acp::scan(
        &host.inner.opts.data_dir,
        MAX_ITEMS.saturating_sub(items.len()),
        deadline,
    ));
    Ok(StorageCleanupCandidates {
        items,
        partial: result.partial,
        omissions: vec![
            "ACP package inventory requires safe same-mount access (Linux openat2 or macOS); it is bounded and excludes binary installs and packages without matching receipts or regular executables, including symlinks. Exclusive sizes and consumer state are unavailable.".into(),
            "Installed GOAT versions outside the data directory have no trusted local inventory."
                .into(),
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
    if ids.is_empty()
        || ids.len() > MAX_ITEMS
        || ids
            .iter()
            .any(|id| id.is_empty() || id.starts_with(build_output_rows::ID_PREFIX))
    {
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
        if let Some((snapshot_owner, _)) = super::storage_snapshot::resolve_unscoped_plan(
            &host.inner.worktree_snapshots,
            chrono::Utc::now().timestamp_millis(),
            id,
        )
        .map_err(|_| invalid())?
        {
            let row = super::storage_snapshot::resolve(
                &host.inner.worktree_snapshots,
                chrono::Utc::now().timestamp_millis(),
                id,
                &snapshot_owner,
            )
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
            let selected = snapshot_plan(host, &row, deadline)
                .await
                .ok_or_else(invalid)?;
            let row_owner = ThreadId::new(snapshot_owner);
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
            items.push(selected);
            continue;
        }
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
            target: goat2_host_diagnostics::storage_approval::PlanTarget::Worktree,
        });
    }
    goat2_host_diagnostics::storage_approval::plan_hash("selection-validation", &items)
        .map_err(|_| invalid())?;
    Ok((owner.ok_or_else(invalid)?, items))
}

/// Resolve the owner and selection on the host before opening an approval card.
pub async fn request(
    host: &Host,
    client_request_id: &str,
    ids: &[String],
    thread: Option<&ThreadId>,
) -> Result<StorageCleanupApproval, crate::api::CommandError> {
    if !host.serves_storage_cleanup_approval() {
        return Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            "Storage cleanup is unavailable",
        ));
    }
    request_inner(host, client_request_id, ids, thread).await
}

async fn request_inner(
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
    let invalid = || {
        command_error(
            Reason::InvalidRequest,
            "Storage selection is invalid, stale or unavailable",
        )
    };
    if ids.is_empty()
        || ids.len() > MAX_ITEMS
        || ids
            .iter()
            .any(|id| id.is_empty() || id.starts_with(build_output_rows::ID_PREFIX))
        || ids.iter().collect::<HashSet<_>>().len() != ids.len()
    {
        return Err(invalid());
    }
    let environment = goat2_fleet::identity::device_id(&host.inner.opts.data_dir, || {
        uuid::Uuid::new_v4().to_string()
    })
    .map_err(|_| command_error(Reason::NotAvailable, "Storage identity is unavailable"))?;
    let now = u64::try_from(chrono::Utc::now().timestamp_millis()).map_err(|_| invalid())?;
    let saved = goat2_host_diagnostics::storage_approval::file_store::inspect::<
        goat2_host_diagnostics::storage_approval::ConsentLedger,
        _,
        _,
    >(&host.inner.opts.data_dir, |ledger| {
        let found = ledger
            .lookup_by_client_key(
                &environment,
                client_request_id,
                thread.map(ThreadId::as_str),
                now,
            )
            .map_err(std::io::Error::other)?;
        Ok(found.map(|entry| {
            (
                ThreadId::new(entry.plan.thread_id),
                entry.plan.items.to_vec(),
            )
        }))
    })
    .map_err(|_| invalid())?;
    let (owner, mut items) = if let Some((owner, items)) = saved {
        let saved_ids: HashSet<_> = items.iter().map(|item| item.item_id.as_str()).collect();
        if saved_ids.len() != ids.len() || ids.iter().any(|id| !saved_ids.contains(id.as_str())) {
            return Err(invalid());
        }
        (owner, items)
    } else {
        resolve_owned_selection(host, ids)
            .await
            .map_err(|e| command_error(Reason::InvalidRequest, e.to_string()))?
    };
    items.sort_unstable_by(|a, b| a.item_id.cmp(&b.item_id));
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
    let status = match super::storage_resolution::lookup(
        host,
        &opened.environment,
        &owner,
        &opened.request_id,
        &items,
    ) {
        Ok(_) => StorageCleanupApprovalStatus::Approved,
        Err(super::storage_resolution::LookupError::Pending) => {
            StorageCleanupApprovalStatus::NeedsHuman
        }
        Err(_) => return Err(invalid()),
    };
    Ok(StorageCleanupApproval {
        status,
        approval_token: opened.token,
        plan_hash: opened.plan_hash,
        request_id: opened.request_id.to_string(),
        thread_id: opened.thread_id,
        expires_at,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{collections::BTreeMap, sync::Arc};

    #[cfg(unix)]
    pub(crate) struct StorageFixture {
        _dir: tempfile::TempDir,
        pub root: std::path::PathBuf,
        pub data: std::path::PathBuf,
        pub worktree: std::path::PathBuf,
        pub owner: ThreadId,
        pub host: Host,
    }

    #[cfg(unix)]
    pub(crate) fn storage_fixture() -> StorageFixture {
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
        std::fs::write(root.join(".gitignore"), "node_modules/\n").unwrap();
        git(&["add", "file", ".gitignore"]);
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
        let mut opts = crate::core::HostOptions::new(
            data.clone(),
            1,
            "test".into(),
            dir.path().display().to_string(),
        );
        opts.storage_cleanup_approval_enabled = true;
        let host = Host::open_with_factories(
            opts,
            store,
            BTreeMap::new(),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        StorageFixture {
            _dir: dir,
            root,
            data,
            worktree: wt,
            owner,
            host,
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn request_uses_host_selection_and_replays_same_ticket() {
        use goat2_contracts::LogEvent;
        let fixture = storage_fixture();
        let root = &fixture.root;
        let wt = &fixture.worktree;
        let owner = &fixture.owner;
        let host = &fixture.host;
        let git = |args: &[&str]| {
            let result = goat2_host_testkit::git()
                .args(args)
                .current_dir(root)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "git fixture failed: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        };
        let rows = candidates(&host).await.unwrap();
        let row = rows
            .items
            .iter()
            .find(|row| row.thread_id.as_ref() == Some(owner))
            .unwrap();
        assert!(row.eligible, "{}", row.reason);
        let ids = vec![row.item_id.clone()];
        use crate::api::WsHost;
        let first = host
            .storage_cleanup_request("client".into(), ids.clone(), None)
            .await
            .unwrap();
        let retry = host
            .storage_cleanup_request("client".into(), ids.clone(), Some(owner.clone()))
            .await
            .unwrap();
        assert_eq!(first, retry);
        assert_eq!(&first.thread_id, owner);
        host.inner
            .store
            .append(
                &owner,
                vec![LogEvent::RequestResolved(
                    goat2_contracts::RequestResolved {
                        request_id: goat2_contracts::RequestId::new(&first.request_id),
                        outcome: goat2_contracts::RequestOutcome::Accept,
                        option_id: None,
                        text: None,
                        answers: None,
                    },
                )],
            )
            .unwrap();
        let approved = host
            .storage_cleanup_request("client".into(), ids.clone(), None)
            .await
            .unwrap();
        assert_eq!(approved.status, StorageCleanupApprovalStatus::Approved);
        assert_eq!(approved.request_id, first.request_id);
        assert!(
            host.storage_cleanup_request("other".into(), ids.clone(), Some(ThreadId::new("wrong")))
                .await
                .is_err()
        );
        assert!(
            host.storage_cleanup_request("other".into(), vec!["unknown".into()], None)
                .await
                .is_err()
        );
        std::fs::write(wt.join("file"), "changed after request").unwrap();
        assert!(
            host.storage_cleanup_request("new".into(), ids.clone(), None)
                .await
                .is_err()
        );
        assert_eq!(
            host.inner.store.fold(&owner).unwrap().open_requests.len(),
            0
        );
        std::fs::write(wt.join("file"), "fixture").unwrap();
        std::fs::create_dir_all(wt.join("nested/node_modules")).unwrap();
        std::fs::write(wt.join("nested/node_modules/ignored"), "fixture").unwrap();
        let inventory = candidates(&host).await.unwrap();
        let worktree = inventory
            .items
            .iter()
            .find(|item| item.kind == "worktree" && item.thread_id.as_ref() == Some(owner))
            .unwrap();
        assert!(!worktree.eligible);
        assert!(
            worktree.reason.contains("ignored files"),
            "{}",
            worktree.reason
        );
        let output = inventory
            .items
            .iter()
            .find(|item| item.path == wt.join("nested/node_modules").to_str().unwrap())
            .expect("nested build output");
        assert_eq!(output.kind, "node_modules");
        assert!(!output.eligible);
        assert!(output.reason.contains("report-only"));
        assert!(output.bytes.is_none());
        assert!(
            host.storage_cleanup_request("build-output".into(), vec![output.item_id.clone()], None)
                .await
                .is_err()
        );
        assert_eq!(
            host.inner.store.fold(&owner).unwrap().open_requests.len(),
            0
        );
        std::fs::write(wt.join("file"), "snapshot fixture change").unwrap();
        let snapshot = host
            .inner
            .worktree_snapshots
            .capture(
                &crate::worktree::git::Git::default(),
                &crate::worktree::snapshot::CaptureInput {
                    thread_id: owner.to_string(),
                    project_id: Some("proj".into()),
                    workspace_root: root.clone(),
                    worktree_path: wt.clone(),
                    branch: Some("cleanup".into()),
                    base_ref: None,
                    reason: "fixture".into(),
                },
            )
            .await
            .unwrap();
        let snapshot_id = crate::diagnostics::storage_snapshot::candidate_id(&snapshot);
        let inventory = candidates(&host).await.unwrap();
        let listed = inventory
            .items
            .iter()
            .find(|item| item.item_id == snapshot_id)
            .unwrap();
        assert!(listed.eligible, "{}", listed.reason);
        assert_eq!(listed.thread_id.as_ref(), Some(owner));
        assert_eq!(
            listed.snapshot_ref.as_deref(),
            Some(snapshot.snapshot_ref.as_str())
        );
        assert!(
            host.storage_cleanup_request(
                "snapshot-wrong-owner".into(),
                vec![snapshot_id.clone()],
                Some(ThreadId::new("wrong"))
            )
            .await
            .is_err()
        );
        git(&["update-ref", &snapshot.snapshot_ref, &snapshot.head_sha]);
        assert!(
            host.storage_cleanup_request(
                "snapshot-changed".into(),
                vec![snapshot_id.clone()],
                None
            )
            .await
            .is_err()
        );
        let stale = candidates(&host).await.unwrap();
        assert!(
            !stale
                .items
                .iter()
                .find(|item| item.item_id == snapshot_id)
                .unwrap()
                .eligible
        );
        git(&["update-ref", &snapshot.snapshot_ref, &snapshot.snapshot_sha]);
        let issued = host
            .storage_cleanup_request("snapshot-request".into(), vec![snapshot_id], None)
            .await
            .unwrap();
        let fold = host.inner.store.fold(&owner).unwrap();
        let opened = fold
            .open_requests
            .iter()
            .find(|request| request.request_id.as_str() == issued.request_id)
            .unwrap();
        let reason = opened.context.as_deref().unwrap();
        assert!(reason.contains(&snapshot.snapshot_ref));
        assert!(reason.contains(&snapshot.snapshot_sha));
        assert!(reason.contains(root.to_str().unwrap()));
        let environment =
            goat2_fleet::identity::device_id(&fixture.data, || panic!("fixture identity exists"))
                .unwrap();
        goat2_host_diagnostics::storage_approval::file_store::inspect::<goat2_host_diagnostics::storage_approval::ConsentLedger, _, _>(&fixture.data, |ledger| {
            let plan = ledger.lookup(&issued.approval_token, &environment, owner.as_str(), chrono::Utc::now().timestamp_millis() as u64).map_err(std::io::Error::other)?;
            assert!(matches!(&plan.items[0].target, goat2_host_diagnostics::storage_approval::PlanTarget::Snapshot { ref_name, sha, owner_thread, .. } if ref_name == &snapshot.snapshot_ref && sha == &snapshot.snapshot_sha && owner_thread == owner.as_str()));
            Ok(())
        }).unwrap();
        host.inner
            .store
            .append(
                &owner,
                vec![LogEvent::RequestResolved(
                    goat2_contracts::RequestResolved {
                        request_id: goat2_contracts::RequestId::new(&issued.request_id),
                        outcome: goat2_contracts::RequestOutcome::Accept,
                        option_id: None,
                        text: None,
                        answers: None,
                    },
                )],
            )
            .unwrap();
        let approved = host
            .storage_cleanup_request(
                "snapshot-request".into(),
                vec![crate::diagnostics::storage_snapshot::candidate_id(
                    &snapshot,
                )],
                None,
            )
            .await
            .unwrap();
        assert_eq!(approved.status, StorageCleanupApprovalStatus::Approved);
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
