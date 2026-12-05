//! The durable admission boundary for a storage cleanup execution.
//!
//! This is deliberately separate from the removal path: a successful claim is
//! permanent even if the process stops before recording terminal outcomes.

use std::io;

use goat2_contracts::{
    RequestId, StorageCleanupExecution, StorageCleanupItemOutcome, StorageCleanupItemStatus,
    ThreadId,
};
use goat2_host_diagnostics::storage_approval::{
    Claim, ConsentLedger, ExecutionState, ItemOutcome, ItemResult, PlanItem, PlanTarget,
    file_store, plan_hash,
};

use crate::core::Host;

/// Immutable, host-issued data for an execution that has been claimed exactly once.
pub(crate) struct ClaimedPlan {
    pub environment: String,
    pub thread: ThreadId,
    pub request_id: String,
    pub items: Vec<PlanItem>,
}

pub(crate) enum Admission {
    Claimed(ClaimedPlan),
    Finished(Vec<ItemResult>),
}

pub(crate) struct PendingApproval {
    pub request_id: String,
    pub expires_at_ms: u64,
}

fn stale() -> io::Error {
    io::Error::other("storage approval is stale or unavailable")
}

fn now_ms() -> io::Result<u64> {
    u64::try_from(chrono::Utc::now().timestamp_millis()).map_err(io::Error::other)
}

async fn resolve_snapshot(host: &Host, item: &PlanItem, thread: &ThreadId) -> io::Result<PlanItem> {
    let store = &host.inner.worktree_snapshots;
    let row = super::storage_snapshot::resolve(
        store,
        chrono::Utc::now().timestamp_millis(),
        &item.item_id,
        thread.as_str(),
    )
    .map_err(|_| stale())?
    .ok_or_else(stale)?;
    let projected = super::storage_snapshot::project(&row).map_err(|_| stale())?;
    if !store
        .validate_exact(&crate::worktree::git::Git::default(), &row)
        .await
        .map_err(|_| stale())?
    {
        return Err(stale());
    }
    Ok(projected)
}

/// Return a handoff only for a current, unchanged ticket with a matching open request.
pub(crate) async fn pending_approval(
    host: &Host,
    token: &str,
    expected_thread: Option<&ThreadId>,
) -> io::Result<Option<PendingApproval>> {
    let environment = std::fs::read_to_string(
        host.inner
            .opts
            .data_dir
            .join(goat2_fleet::identity::DEVICE_ID_FILE),
    )?;
    let environment =
        environment.trim_matches(goat2_contracts::serde_util::is_ecmascript_whitespace);
    let (thread, request_id, items, saved_hash, expires_at_ms) =
        file_store::inspect::<ConsentLedger, _, _>(&host.inner.opts.data_dir, |ledger| {
            let view = ledger
                .lookup_token(
                    token,
                    environment,
                    expected_thread.map(ThreadId::as_str),
                    now_ms()?,
                )
                .map_err(|_| stale())?;
            if !matches!(view.state, ExecutionState::Issued) {
                return Err(stale());
            }
            Ok((
                ThreadId::new(view.thread_id),
                view.request_id.to_owned(),
                view.items.to_vec(),
                view.plan_hash.to_owned(),
                view.expires_at_ms,
            ))
        })?;
    let request = RequestId::new(&request_id);
    if items.is_empty() || items.len() > 100 {
        return Err(stale());
    }
    match super::storage_resolution::lookup(host, environment, &thread, &request, &items) {
        Err(super::storage_resolution::LookupError::Pending) => (),
        Ok(_) => return Ok(None),
        Err(_) => return Err(stale()),
    }
    // Ignore only the exact verified pending request while retaining all other
    // liveness and ownership checks for every selected item.
    use goat2_host_diagnostics::storage_measure::ScanLimits;
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut observed = Vec::with_capacity(items.len());
    for item in &items {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(stale)?;
        if matches!(item.target, PlanTarget::Snapshot { .. }) {
            observed.push(
                tokio::time::timeout(remaining, resolve_snapshot(host, item, &thread))
                    .await
                    .map_err(|_| stale())??,
            );
            continue;
        }
        let limits = ScanLimits {
            max_entries: 100_000,
            max_depth: 128,
            deadline,
        };
        let row = crate::worktree::storage_candidates::resolve_for_pending(
            host,
            &item.item_id,
            100,
            remaining,
            limits,
            &thread,
            &request,
        )
        .await
        .map_err(|_| stale())?
        .ok_or_else(stale)?;
        if row.thread_id.as_deref() != Some(thread.as_str()) {
            return Err(stale());
        }
        let metadata = row.metadata.ok_or_else(stale)?;
        let path = row.path.to_str().ok_or_else(stale)?.to_owned();
        let stamp: String = metadata
            .stamp
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        observed.push(PlanItem {
            item_id: row.id,
            path,
            bytes: metadata.logical_bytes,
            mtime_hash: stamp,
            target: PlanTarget::Worktree,
        });
    }
    if plan_hash(environment, &observed).map_err(|_| stale())? != saved_hash {
        return Err(stale());
    }
    if !matches!(
        super::storage_resolution::lookup(host, environment, &thread, &request, &items),
        Err(super::storage_resolution::LookupError::Pending)
    ) {
        return Err(stale());
    }
    // Ensure expiry and claim state did not change during the scan and log lookup.
    file_store::inspect::<ConsentLedger, _, _>(&host.inner.opts.data_dir, |ledger| {
        let view = ledger
            .lookup_token(token, environment, Some(thread.as_str()), now_ms()?)
            .map_err(|_| stale())?;
        if !matches!(view.state, ExecutionState::Issued)
            || view.request_id != request_id
            || view.plan_hash != saved_hash
        {
            return Err(stale());
        }
        Ok(())
    })?;
    Ok(Some(PendingApproval {
        request_id,
        expires_at_ms,
    }))
}

fn execution(results: Vec<ItemResult>) -> StorageCleanupExecution {
    StorageCleanupExecution {
        items: results
            .into_iter()
            .map(|result| StorageCleanupItemOutcome {
                item_id: result.item_id,
                outcome: match result.outcome {
                    ItemOutcome::Stale => StorageCleanupItemStatus::Stale,
                    ItemOutcome::Refused => StorageCleanupItemStatus::Refused,
                    ItemOutcome::Retained => StorageCleanupItemStatus::Retained,
                    ItemOutcome::Deleted => StorageCleanupItemStatus::Deleted,
                },
                reason: result.reason,
                measured_bytes: result.measured_bytes,
                recoverable_bytes: result.recoverable_bytes,
            })
            .collect(),
    }
}

fn finish(
    host: &Host,
    token: &str,
    plan: &ClaimedPlan,
    results: Vec<ItemResult>,
) -> io::Result<StorageCleanupExecution> {
    file_store::transact::<ConsentLedger, _, _>(&host.inner.opts.data_dir, |ledger| {
        ledger
            .finish_with_results(
                token,
                &plan.environment,
                plan.thread.as_str(),
                &plan.request_id,
                results.clone(),
            )
            .map_err(|_| stale())
    })?;
    Ok(execution(results))
}

/// Verify the entire host-resolved selection and the durable person approval before
/// atomically claiming it. An optional caller scope can restrict the stored thread;
/// the ticket itself supplies the owner. No removal effects precede the claim.
pub(crate) async fn claim(
    host: &Host,
    token: &str,
    expected_thread: Option<&ThreadId>,
) -> io::Result<Admission> {
    let environment = std::fs::read_to_string(
        host.inner
            .opts
            .data_dir
            .join(goat2_fleet::identity::DEVICE_ID_FILE),
    )?;
    let environment = environment
        .trim_matches(goat2_contracts::serde_util::is_ecmascript_whitespace)
        .to_owned();
    let admitted =
        file_store::inspect::<ConsentLedger, _, _>(&host.inner.opts.data_dir, |ledger| {
            let plan = ledger
                .lookup_token(
                    token,
                    &environment,
                    expected_thread.map(ThreadId::as_str),
                    now_ms()?,
                )
                .map_err(|_| stale())?;
            match plan.state {
                ExecutionState::Issued => Ok(Ok((
                    ThreadId::new(plan.thread_id),
                    plan.request_id.to_owned(),
                    plan.items.to_vec(),
                ))),
                ExecutionState::Finished(results) => Ok(Err(results.to_vec())),
                ExecutionState::Executing | ExecutionState::FinishedWithoutResults => Err(stale()),
            }
        })?;
    let (thread, request_id, items) = match admitted {
        Ok(plan) => plan,
        Err(results) => return Ok(Admission::Finished(results)),
    };
    if items.is_empty() || items.len() > 100 {
        return Err(stale());
    }
    let observed = if matches!(
        items.first().map(|item| &item.target),
        Some(PlanTarget::Snapshot { .. })
    ) {
        let mut observed = Vec::with_capacity(items.len());
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        for item in &items {
            observed.push(
                tokio::time::timeout_at(deadline, resolve_snapshot(host, item, &thread))
                    .await
                    .map_err(|_| stale())??,
            );
        }
        observed
    } else {
        let ids: Vec<_> = items.iter().map(|item| item.item_id.clone()).collect();
        super::storage_cleanup::resolve_selection(host, &ids)
            .await
            .map_err(|_| stale())?
    };
    let hash = plan_hash(&environment, &observed).map_err(|_| stale())?;
    let approval = super::storage_resolution::lookup(
        host,
        &environment,
        &thread,
        &RequestId::new(&request_id),
        &items,
    )
    .map_err(|_| stale())?;
    file_store::transact::<ConsentLedger, _, _>(&host.inner.opts.data_dir, |ledger| {
        ledger
            .claim(Claim {
                token,
                environment: &environment,
                thread_id: thread.as_str(),
                observed_plan_hash: &hash,
                now_ms: now_ms()?,
                approval: approval.as_authoritative(),
            })
            .map_err(|_| stale())
    })?;
    Ok(Admission::Claimed(ClaimedPlan {
        environment,
        thread,
        request_id,
        items,
    }))
}

/// Execute a previously issued ticket. The transport must authenticate the host
/// before calling this function; an optional thread restricts the ticket scope.
pub(crate) async fn execute(
    host: &Host,
    client_request_id: &str,
    token: &str,
    thread: Option<&ThreadId>,
) -> Result<StorageCleanupExecution, Box<crate::api::CommandError>> {
    use crate::api::{Reason, command_error};
    use crate::worktree::{
        git::Git,
        removal::{self, RemovalInput, RemovalOutcome},
        storage_candidates,
    };
    use goat2_host_diagnostics::storage_measure::ScanLimits;
    use std::time::{Duration, Instant};

    let invalid = || {
        Box::new(command_error(
            Reason::InvalidRequest,
            "Storage approval is stale or unavailable",
        ))
    };
    if client_request_id.is_empty()
        || client_request_id.len() > 256
        || client_request_id.chars().any(char::is_control)
    {
        return Err(invalid());
    }
    let plan = match claim(host, token, thread).await.map_err(|_| invalid())? {
        Admission::Finished(results) => return Ok(execution(results)),
        Admission::Claimed(plan) => plan,
    };
    let git = Git::default();
    let mut results = Vec::with_capacity(plan.items.len());
    for item in &plan.items {
        if let PlanTarget::Snapshot {
            repository_path,
            ref_name,
            sha,
            owner_thread,
        } = &item.target
        {
            let row = super::storage_snapshot::resolve(
                &host.inner.worktree_snapshots,
                chrono::Utc::now().timestamp_millis(),
                &item.item_id,
                plan.thread.as_str(),
            )
            .ok()
            .flatten();
            let outcome = if owner_thread != plan.thread.as_str() {
                None
            } else if let Some(row) =
                row.filter(|row| super::storage_snapshot::project(row).ok().as_ref() == Some(item))
            {
                // The live host holds the data-home store lock. Part 5 reserves the
                // exact ledger row across its Git compare-and-delete transaction.
                Some(
                    host.inner
                        .worktree_snapshots
                        .remove_exact(
                            &git,
                            std::path::Path::new(repository_path),
                            owner_thread,
                            ref_name,
                            sha,
                            &row,
                        )
                        .await,
                )
            } else {
                None
            };
            let (outcome, reason, recoverable_bytes) = match outcome {
                Some(Ok(true)) => (
                    ItemOutcome::Deleted,
                    "Snapshot reference removed; reclaimed bytes unknown",
                    None,
                ),
                Some(Err(_)) => (
                    ItemOutcome::Retained,
                    "Snapshot outcome could not be verified",
                    Some(0),
                ),
                Some(Ok(false)) | None => (
                    ItemOutcome::Stale,
                    "Snapshot changed or could not be verified",
                    Some(0),
                ),
            };
            results.push(ItemResult {
                item_id: item.item_id.clone(),
                outcome,
                reason: reason.into(),
                measured_bytes: Some(item.bytes),
                recoverable_bytes,
            });
            continue;
        }
        let card = host.inner.store.card_checked(&plan.thread).ok().flatten();
        let Some(card) = card else {
            results.push(ItemResult {
                item_id: item.item_id.clone(),
                outcome: ItemOutcome::Stale,
                reason: "Owner unavailable".into(),
                measured_bytes: Some(item.bytes),
                recoverable_bytes: Some(0),
            });
            continue;
        };
        let workspace = card.workspace.as_ref();
        let input = RemovalInput {
            thread_id: plan.thread.to_string(),
            project_id: card.project_id.as_ref().map(ToString::to_string),
            worktree_path: item.path.clone().into(),
            branch: workspace.and_then(|w| w.branch.clone()),
            base_ref: workspace.and_then(|w| w.base_ref.clone()),
            reason: "Person-approved storage cleanup".into(),
            trash_root: host.inner.opts.data_dir.join("trash/worktrees"),
        };
        let outcome = removal::remove_checked(
            &git,
            &host.inner.worktree_snapshots,
            &input,
            &host.inner.opts.data_dir.join("storage-cleanup-retained"),
            None,
            async |lease| {
                let deadline = Instant::now() + Duration::from_secs(10);
                let limits = ScanLimits {
                    max_entries: 100_000,
                    max_depth: 128,
                    deadline,
                };
                let candidate = storage_candidates::revalidate_under_lease(
                    host,
                    &item.item_id,
                    100,
                    Duration::from_secs(10),
                    limits,
                    lease,
                )
                .await
                .ok()
                .flatten();
                let Some(candidate) = candidate else {
                    return Some("Selection is no longer verifiable".into());
                };
                let Some(metadata) = candidate.metadata else {
                    return Some("Selection is no longer eligible".into());
                };
                let stamp: String = metadata
                    .stamp
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                if candidate.thread_id.as_deref() != Some(plan.thread.as_str())
                    || candidate.path.to_str() != Some(item.path.as_str())
                    || metadata.logical_bytes != item.bytes
                    || stamp != item.mtime_hash
                {
                    return Some("Selection changed since approval".into());
                }
                None
            },
        )
        .await;
        let (outcome, reason, recoverable_bytes) = match outcome {
            RemovalOutcome::Removed { .. } => (
                ItemOutcome::Deleted,
                "Worktree removed after snapshot",
                None,
            ),
            RemovalOutcome::Kept { .. } => (
                ItemOutcome::Refused,
                "Worktree could not be safely removed",
                Some(0),
            ),
            RemovalOutcome::Retained { .. } | RemovalOutcome::Unknown { .. } => (
                ItemOutcome::Retained,
                "Worktree retained or outcome uncertain",
                Some(0),
            ),
        };
        results.push(ItemResult {
            item_id: item.item_id.clone(),
            outcome,
            reason: reason.into(),
            measured_bytes: Some(item.bytes),
            recoverable_bytes,
        });
    }
    finish(host, token, &plan, results).map_err(|_| {
        Box::new(command_error(
            Reason::NotAvailable,
            "Storage cleanup outcome could not be saved; execution will not be retried",
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{RequestKind, RequestOutcome};
    use goat2_host_diagnostics::storage_approval::{AuthoritativeApproval, IdempotentIssue};
    use std::{collections::BTreeMap, sync::Arc};

    #[cfg(unix)]
    fn private_scratch() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let root = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(root)
            .unwrap()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn replay_returns_saved_results_and_interrupted_claim_never_reexecutes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = private_scratch();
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
        std::fs::create_dir_all(dir.path().join("runtime")).unwrap();
        std::fs::set_permissions(
            dir.path().join("runtime"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        let environment =
            goat2_fleet::identity::device_id(dir.path(), || "fixture-host".into()).unwrap();
        let items = vec![PlanItem {
            item_id: "fixture".into(),
            path: "/fixture".into(),
            bytes: 7,
            mtime_hash: "fixture-stamp".into(),
            target: PlanTarget::Worktree,
        }];
        let result = ItemResult {
            item_id: "fixture".into(),
            outcome: ItemOutcome::Retained,
            reason: "retained".into(),
            measured_bytes: Some(7),
            recoverable_bytes: Some(0),
        };
        let issue = |client: &str, request: &str, complete: bool| {
            file_store::transact::<ConsentLedger, _, _>(dir.path(), |ledger| {
                let receipt = ledger
                    .issue_idempotent(IdempotentIssue {
                        environment: &environment,
                        thread_id: "owner",
                        client_request_id: client,
                        request_id: request,
                        items: &items,
                        now_ms: now_ms()?,
                    })
                    .map_err(io::Error::other)?;
                let hash = plan_hash(&environment, &items).unwrap();
                ledger
                    .claim(Claim {
                        token: &receipt.token,
                        environment: &environment,
                        thread_id: "owner",
                        observed_plan_hash: &hash,
                        now_ms: now_ms()?,
                        approval: AuthoritativeApproval {
                            thread_id: "owner",
                            request_id: request,
                            kind: &RequestKind::Approval,
                            outcome: &RequestOutcome::Accept,
                        },
                    })
                    .map_err(io::Error::other)?;
                if complete {
                    ledger
                        .finish_with_results(
                            &receipt.token,
                            &environment,
                            "owner",
                            request,
                            vec![result.clone()],
                        )
                        .map_err(io::Error::other)?;
                }
                Ok(receipt.token)
            })
            .unwrap()
        };
        let completed = issue("one", "request-one", true);
        let interrupted = issue("two", "request-two", false);
        let expired = file_store::transact::<ConsentLedger, _, _>(dir.path(), |ledger| {
            ledger
                .issue_idempotent(IdempotentIssue {
                    environment: &environment,
                    thread_id: "owner",
                    client_request_id: "expired",
                    request_id: "request-expired",
                    items: &items,
                    now_ms: 1,
                })
                .map(|receipt| receipt.token)
                .map_err(io::Error::other)
        })
        .unwrap();
        let replay = execute(&host, "retry", &completed, Some(&ThreadId::new("owner")))
            .await
            .unwrap();
        assert_eq!(replay.items.len(), 1);
        assert_eq!(replay.items[0].outcome, StorageCleanupItemStatus::Retained);
        assert_eq!(replay.items[0].recoverable_bytes, Some(0));
        assert!(
            execute(&host, "retry", &completed, Some(&ThreadId::new("other")))
                .await
                .is_err()
        );
        assert!(execute(&host, "retry", &interrupted, None).await.is_err());
        assert!(pending_approval(&host, &expired, None).await.is_err());
        assert!(pending_approval(&host, "wrong-token", None).await.is_err());
        host.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn real_worktree_pending_declined_stale_then_snapshot_and_replay() {
        use crate::store::ThreadStore;
        use goat2_contracts::{
            FollowUpMode, LogEvent, ProjectId, ProjectText, RequestId, RequestResolved,
            ThreadChanged, ThreadCreated, ThreadKind,
        };
        let dir = private_scratch();
        use std::os::unix::fs::DirBuilderExt;
        let root = dir.path().join("repo");
        let data = dir.path().join("data");
        let wt = data.join("worktrees/project/checkout");
        let mut private_dirs = std::fs::DirBuilder::new();
        private_dirs.recursive(true).mode(0o700);
        private_dirs.create(&root).unwrap();
        private_dirs.create(wt.parent().unwrap()).unwrap();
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

        let rows = super::super::storage_cleanup::candidates(&host)
            .await
            .unwrap();
        let row = rows
            .items
            .iter()
            .find(|row| row.thread_id.as_ref() == Some(&owner))
            .unwrap();
        assert!(row.eligible, "{}", row.reason);
        let ids = vec![row.item_id.clone()];
        let items = super::super::storage_cleanup::resolve_selection(&host, &ids)
            .await
            .unwrap();
        let declined =
            super::super::storage_request::open(&host, &owner, "declined", &items).unwrap();
        let ledger_path = data.join("runtime/storage-approvals.json");
        let ledger_before = std::fs::metadata(&ledger_path).unwrap();
        let pending = pending_approval(&host, &declined.token, Some(&owner))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pending.request_id, declined.request_id.as_str());
        assert_eq!(pending.expires_at_ms, declined.expires_at_ms);
        let ledger_after = std::fs::metadata(&ledger_path).unwrap();
        assert_eq!(
            std::os::unix::fs::MetadataExt::ino(&ledger_before),
            std::os::unix::fs::MetadataExt::ino(&ledger_after),
            "pending lookup rewrote the ledger"
        );
        assert!(
            pending_approval(&host, &declined.token, Some(&ThreadId::new("wrong")))
                .await
                .is_err()
        );
        assert!(
            execute(&host, "pending", &declined.token, Some(&owner))
                .await
                .is_err()
        );
        assert!(wt.exists());
        let resolve = |request_id: &RequestId, outcome| {
            host.append(
                &owner,
                vec![LogEvent::RequestResolved(RequestResolved {
                    request_id: request_id.clone(),
                    outcome,
                    option_id: None,
                    text: None,
                    answers: None,
                })],
            )
            .unwrap()
        };
        resolve(&declined.request_id, RequestOutcome::Decline);
        assert!(
            pending_approval(&host, &declined.token, Some(&owner))
                .await
                .is_err()
        );
        assert!(
            execute(&host, "declined", &declined.token, Some(&owner))
                .await
                .is_err()
        );
        assert!(wt.exists());
        let items = super::super::storage_cleanup::resolve_selection(&host, &ids)
            .await
            .unwrap();
        let stale = super::super::storage_request::open(&host, &owner, "stale", &items).unwrap();
        std::fs::write(wt.join("file"), "changed while pending").unwrap();
        assert!(
            pending_approval(&host, &stale.token, Some(&owner))
                .await
                .is_err()
        );
        resolve(&stale.request_id, RequestOutcome::Accept);
        std::fs::write(wt.join("file"), "changed after approval").unwrap();
        assert!(
            execute(&host, "stale", &stale.token, Some(&owner))
                .await
                .is_err()
        );
        assert_eq!(
            std::fs::read_to_string(wt.join("file")).unwrap(),
            "changed after approval"
        );
        std::fs::write(wt.join("file"), "fixture").unwrap();
        let items = super::super::storage_cleanup::resolve_selection(&host, &ids)
            .await
            .unwrap();
        let accepted =
            super::super::storage_request::open(&host, &owner, "accepted", &items).unwrap();
        resolve(&accepted.request_id, RequestOutcome::Accept);
        let result = execute(&host, "execute", &accepted.token, Some(&owner))
            .await
            .unwrap();
        assert_eq!(result.items.len(), 1);
        assert_eq!(
            result.items[0].outcome,
            StorageCleanupItemStatus::Deleted,
            "{:?}",
            result.items[0]
        );
        assert!(!wt.exists());
        let snapshot = host
            .inner
            .worktree_snapshots
            .latest_for_thread(&crate::worktree::git::Git::default(), owner.as_str())
            .await
            .unwrap();
        let retry = execute(&host, "retry", &accepted.token, Some(&owner))
            .await
            .unwrap();
        assert_eq!(retry, result);
        let snapshot_item = super::super::storage_snapshot::project(&snapshot).unwrap();
        let ticket =
            super::super::storage_request::open(&host, &owner, "snapshot", &[snapshot_item])
                .unwrap();
        assert!(
            pending_approval(&host, &ticket.token, Some(&owner))
                .await
                .unwrap()
                .is_some()
        );
        resolve(&ticket.request_id, RequestOutcome::Accept);
        assert_ne!(snapshot.head_sha, snapshot.snapshot_sha);
        git(&[
            "update-ref",
            &snapshot.snapshot_ref,
            &snapshot.head_sha,
            &snapshot.snapshot_sha,
        ]);
        assert!(
            execute(&host, "snapshot-stale", &ticket.token, Some(&owner))
                .await
                .is_err()
        );
        assert!(
            host.inner
                .worktree_snapshots
                .rows()
                .unwrap()
                .contains(&snapshot)
        );
        git(&[
            "update-ref",
            &snapshot.snapshot_ref,
            &snapshot.snapshot_sha,
            &snapshot.head_sha,
        ]);
        let deleted = execute(&host, "snapshot-execute", &ticket.token, Some(&owner))
            .await
            .unwrap();
        assert_eq!(deleted.items[0].outcome, StorageCleanupItemStatus::Deleted);
        assert_eq!(deleted.items[0].recoverable_bytes, None);
        assert!(
            !host
                .inner
                .worktree_snapshots
                .rows()
                .unwrap()
                .contains(&snapshot)
        );
        let ref_check = goat2_host_testkit::git()
            .args(["show-ref", "--verify", "--quiet", &snapshot.snapshot_ref])
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(!ref_check.success());
        assert_eq!(
            execute(&host, "snapshot-retry", &ticket.token, Some(&owner))
                .await
                .unwrap(),
            deleted
        );
        assert!(root.join("file").exists());
        host.shutdown().await;
    }
}
