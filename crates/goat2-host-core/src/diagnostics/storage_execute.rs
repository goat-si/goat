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
    Claim, ConsentLedger, ExecutionState, ItemOutcome, ItemResult, PlanItem, file_store, plan_hash,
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

fn stale() -> io::Error {
    io::Error::other("storage approval is stale or unavailable")
}

fn now_ms() -> io::Result<u64> {
    u64::try_from(chrono::Utc::now().timestamp_millis()).map_err(io::Error::other)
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
        file_store::transact::<ConsentLedger, _, _>(&host.inner.opts.data_dir, |ledger| {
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
    let ids: Vec<_> = items.iter().map(|item| item.item_id.clone()).collect();
    let observed = super::storage_cleanup::resolve_selection(host, &ids)
        .await
        .map_err(|_| stale())?;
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
    #[tokio::test]
    async fn replay_returns_saved_results_and_interrupted_claim_never_reexecutes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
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
        host.shutdown().await;
    }
}
