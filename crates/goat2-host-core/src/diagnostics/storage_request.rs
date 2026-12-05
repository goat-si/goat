//! Open a host-owned, one-time approval for a host-resolved storage plan.
use std::io;

use goat2_contracts::{LogEvent, RequestId, ThreadId, ThreadKind};
use goat2_host_diagnostics::storage_approval::{
    CONSENT_TTL_MS, ConsentLedger, IdempotentIssue, PlanItem, file_store, request,
};

use crate::core::Host;

/// Storage approval IDs are reserved for host-owned requests, never engine callbacks.
pub(crate) fn is_storage_request(id: &RequestId) -> bool {
    id.as_str().starts_with("storage_")
}

/// Persisted request scope, returned only after the exact approval exists in the log.
pub struct OpenedStorageApproval {
    pub environment: String,
    pub thread_id: ThreadId,
    pub request_id: RequestId,
    pub token: String,
    pub plan_hash: String,
    pub expires_at_ms: u64,
    pub expires_at: String,
    pub created: bool,
}

/// `items` must be resolved by the host, not supplied by a tool caller. Retrying a client key
/// uses the original reservation; a changed plan is rejected before any prompt is published.
pub fn open(
    host: &Host,
    thread: &ThreadId,
    client_request_id: &str,
    items: &[PlanItem],
) -> io::Result<OpenedStorageApproval> {
    let card = host
        .inner
        .store
        .card_checked(thread)
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::other("thread does not exist"))?;
    if card.kind != ThreadKind::User {
        return Err(io::Error::other("storage approval requires a user thread"));
    }
    let environment = goat2_fleet::identity::device_id(&host.inner.opts.data_dir, || {
        uuid::Uuid::new_v4().to_string()
    })?;
    let now_ms = u64::try_from(chrono::Utc::now().timestamp_millis()).map_err(io::Error::other)?;
    let candidate = format!("storage_{}", uuid::Uuid::new_v4());
    let issue = || IdempotentIssue {
        environment: &environment,
        thread_id: thread.as_str(),
        client_request_id,
        request_id: &candidate,
        items,
        now_ms,
    };
    // The transaction must commit before any request is published. A failed save may have
    // renamed the ledger already; the next call reconciles using the same client key.
    let receipt =
        file_store::transact::<ConsentLedger, _, _>(&host.inner.opts.data_dir, |ledger| {
            ledger.issue_idempotent(issue()).map_err(io::Error::other)
        })?;
    let id = RequestId::new(receipt.request_id.clone());
    // Hold the cross-process ledger lock while reconciling and appending so two retries cannot
    // both observe an absent event and publish it. No token escapes if any part fails.
    file_store::transact::<ConsentLedger, _, _>(&host.inner.opts.data_dir, |ledger| {
        let checked_now =
            u64::try_from(chrono::Utc::now().timestamp_millis()).map_err(io::Error::other)?;
        let saved = ledger
            .lookup(&receipt.token, &environment, thread.as_str(), checked_now)
            .map_err(io::Error::other)?;
        if saved.request_id != id.as_str()
            || saved.plan_hash != receipt.plan_hash
            || saved.expires_at_ms != receipt.expires_at_ms
        {
            return Err(io::Error::other("storage approval reservation changed"));
        }
        let issued_at = saved
            .expires_at_ms
            .checked_sub(CONSENT_TTL_MS)
            .ok_or_else(|| io::Error::other("invalid expiry"))?;
        let expected = request::build(&environment, thread, &id, saved.items, issued_at)
            .map_err(io::Error::other)?;
        let card = host
            .inner
            .store
            .card_checked(thread)
            .map_err(io::Error::other)?
            .ok_or_else(|| io::Error::other("thread unavailable"))?;
        if card.kind != ThreadKind::User {
            return Err(io::Error::other("storage approval requires a user thread"));
        }
        let cursor = crate::store::card_cursor(&card);
        let incarnation = host
            .inner
            .store
            .thread_incarnation(thread)
            .ok_or_else(|| io::Error::other("thread incarnation unavailable"))?;
        let head = cursor.seq;
        let lines = host
            .inner
            .store
            .read_after_bounded_sized(thread, 0, 16_384, 16 * 1024 * 1024)
            .map_err(io::Error::other)?
            .ok_or_else(|| io::Error::other("storage approval history exceeds limit"))?;
        if lines.first().map(|(line, _)| line.seq) != Some(1)
            || lines.last().is_none_or(|(line, _)| line.seq < head)
            || lines
                .windows(2)
                .any(|pair| pair[0].0.seq.checked_add(1) != Some(pair[1].0.seq))
        {
            return Err(io::Error::other("storage approval history is incomplete"));
        }
        if host.inner.store.thread_incarnation(thread) != Some(incarnation)
            || host.inner.store.thread_epoch(thread).as_ref() != Some(&cursor.epoch)
            || host.inner.store.last_seq(thread) != Some(head)
        {
            return Err(io::Error::other("storage approval thread changed"));
        }
        let publish_now =
            u64::try_from(chrono::Utc::now().timestamp_millis()).map_err(io::Error::other)?;
        if publish_now >= saved.expires_at_ms {
            return Err(io::Error::other("storage approval expired"));
        }
        let mut matching = lines.iter().filter_map(|(line, _)| match &line.event {
            LogEvent::RequestOpened(opened) if opened.request_id == id => Some(opened),
            _ => None,
        });
        if let Some(existing) = matching.next() {
            if matching.next().is_some() || !request::matches_appended(&expected, existing) {
                return Err(io::Error::other(
                    "storage approval log does not match reservation",
                ));
            }
        } else {
            let appended = host
                .append_exact_approval(thread, &cursor, expected.clone())
                .map_err(io::Error::other)?
                .ok_or_else(|| io::Error::other("storage approval thread changed"))?;
            if !matches!(appended.lines.as_slice(), [line] if matches!(&line.event, LogEvent::RequestOpened(actual) if request::matches_appended(&expected, actual)))
            {
                return Err(io::Error::other("storage approval display changed"));
            }
        }
        Ok(())
    })?;
    let expires_at = chrono::DateTime::from_timestamp_millis(
        i64::try_from(receipt.expires_at_ms).map_err(io::Error::other)?,
    )
    .ok_or_else(|| io::Error::other("invalid expiry"))?
    .to_rfc3339();
    Ok(OpenedStorageApproval {
        environment,
        thread_id: thread.clone(),
        request_id: id,
        token: receipt.token,
        plan_hash: receipt.plan_hash,
        expires_at_ms: receipt.expires_at_ms,
        expires_at,
        created: receipt.created,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{FollowUpMode, ThreadCard, ThreadCreated, TurnItemBody};
    use std::sync::Arc;

    #[tokio::test]
    async fn opens_exact_request_and_persists_plan() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let card: ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        let thread = ThreadId::new("storage-test");
        store
            .create(
                &thread,
                ThreadCreated {
                    kind: ThreadKind::User,
                    title: "Test".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: card.engine,
                    follow_up_mode: FollowUpMode::Followup,
                    bot_work_kind: None,
                },
            )
            .unwrap();
        let host = Host::open_with_factories(
            crate::core::HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "token".into(),
                "/tmp".into(),
            ),
            store,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let items = vec![
            PlanItem {
                item_id: "b".into(),
                path: "/b".into(),
                bytes: 1,
                mtime_hash: "v".into(),
                target: goat2_host_diagnostics::storage_approval::PlanTarget::Worktree,
            },
            PlanItem {
                item_id: "a".into(),
                path: "/a".into(),
                bytes: 42,
                mtime_hash: "v".into(),
                target: goat2_host_diagnostics::storage_approval::PlanTarget::Worktree,
            },
        ];
        let issued = open(&host, &thread, "client", &items).unwrap();
        assert!(issued.created);
        let retry = open(&host, &thread, "client", &items).unwrap();
        assert!(!retry.created);
        assert_eq!(issued.request_id, retry.request_id);
        assert_eq!(issued.token, retry.token);
        assert_eq!(issued.plan_hash, retry.plan_hash);
        assert_eq!(issued.expires_at_ms, retry.expires_at_ms);
        let reversed = items.iter().rev().cloned().collect::<Vec<_>>();
        assert_eq!(
            open(&host, &thread, "client", &reversed)
                .unwrap()
                .request_id,
            issued.request_id
        );
        let mut changed = items.clone();
        changed[0].bytes += 1;
        assert!(open(&host, &thread, "client", &changed).is_err());
        let fold = host.inner.store.fold(&thread).unwrap();
        let request = fold
            .open_requests
            .iter()
            .find(|r| r.request_id == issued.request_id)
            .unwrap();
        assert_eq!(request.kind, goat2_contracts::RequestKind::Approval);
        assert!(request.item_id.is_none());
        let TurnItemBody::ApprovalRequest {
            reason, options, ..
        } = &request.item.as_ref().unwrap().body
        else {
            panic!("missing approval card")
        };
        assert!(reason.as_deref().unwrap().contains("/a (42 bytes)"));
        assert_eq!(options.as_ref().unwrap().len(), 2);
        assert_eq!(
            options.as_ref().unwrap()[0].decision,
            goat2_contracts::ApprovalDecision::Accept
        );
        assert_eq!(
            options.as_ref().unwrap()[1].decision,
            goat2_contracts::ApprovalDecision::Decline
        );
        let environment =
            goat2_fleet::identity::device_id(dir.path(), || panic!("identity must exist")).unwrap();
        file_store::transact::<ConsentLedger, _, _>(dir.path(), |ledger| {
            let now = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap();
            let found = ledger
                .lookup(&issued.token, &environment, thread.as_str(), now)
                .unwrap();
            assert_eq!(found.request_id, issued.request_id.as_str());
            assert_eq!(found.items, reversed);
            Ok(())
        })
        .unwrap();

        let _secret = host
            .inner
            .approval_values
            .register("redaction-canary")
            .unwrap();
        let hidden = [PlanItem {
            item_id: "hidden".into(),
            path: "/redaction-canary".into(),
            bytes: 7,
            mtime_hash: "v".into(),
            target: goat2_host_diagnostics::storage_approval::PlanTarget::Worktree,
        }];
        assert!(open(&host, &thread, "hidden", &hidden).is_err());
        let fold = host.inner.store.fold(&thread).unwrap();
        assert_eq!(fold.open_requests.len(), 1);
        assert_eq!(
            host.inner
                .store
                .read_after(&thread, 0)
                .unwrap()
                .iter()
                .filter(|line| matches!(&line.event, LogEvent::RequestOpened(_)))
                .count(),
            1
        );
        drop(_secret);
        assert!(open(&host, &thread, "hidden", &hidden).is_ok());
        assert_eq!(
            host.inner.store.fold(&thread).unwrap().open_requests.len(),
            2
        );
        let now = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap();
        let reserved = file_store::transact::<ConsentLedger, _, _>(dir.path(), |ledger| {
            ledger
                .issue_idempotent(IdempotentIssue {
                    environment: &environment,
                    thread_id: thread.as_str(),
                    client_request_id: "crash",
                    request_id: "storage_reserved",
                    items: &items,
                    now_ms: now,
                })
                .map_err(io::Error::other)
        })
        .unwrap();
        let recovered = open(&host, &thread, "crash", &items).unwrap();
        assert!(!recovered.created);
        assert_eq!(recovered.request_id.as_str(), "storage_reserved");
        assert_eq!(recovered.token, reserved.token);
        assert_eq!(
            host.inner.store.fold(&thread).unwrap().open_requests.len(),
            3
        );
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let jobs = (0..2)
            .map(|_| {
                let host = host.clone();
                let thread = thread.clone();
                let items = items.clone();
                let barrier = barrier.clone();
                tokio::task::spawn_blocking(move || {
                    barrier.wait();
                    open(&host, &thread, "concurrent", &items)
                })
            })
            .collect::<Vec<_>>();
        let mut results = Vec::new();
        for job in jobs {
            results.push(job.await.unwrap().unwrap());
        }
        assert_eq!(results[0].request_id, results[1].request_id);
        assert_eq!(results[0].token, results[1].token);
        assert_ne!(results[0].created, results[1].created);
        assert_eq!(
            host.inner.store.fold(&thread).unwrap().open_requests.len(),
            4
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let runtime = dir.path().join("runtime");
            std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(open(&host, &thread, "client", &items).is_err());
            std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(
                host.inner.store.fold(&thread).unwrap().open_requests.len(),
                4
            );
        }
        let secret = host
            .inner
            .approval_values
            .register("snapshot-secret")
            .unwrap();
        let snapshots = [PlanItem {
            item_id: "snapshot".into(),
            path: "/repo".into(),
            bytes: 42,
            mtime_hash: "v".into(),
            target: goat2_host_diagnostics::storage_approval::PlanTarget::Snapshot {
                repository_path: "/repo".into(),
                ref_name: "refs/goat/snapshots/snapshot-secret".into(),
                sha: "a".repeat(40),
                owner_thread: thread.to_string(),
            },
        }];
        let before = host.inner.store.last_seq(&thread).unwrap();
        assert!(open(&host, &thread, "snapshot", &snapshots).is_err());
        assert_eq!(host.inner.store.last_seq(&thread), Some(before));
        drop(secret);
        let snapshot = open(&host, &thread, "snapshot", &snapshots).unwrap();
        assert!(!snapshot.created);
        let fold = host.inner.store.fold(&thread).unwrap();
        let display = fold
            .open_requests
            .iter()
            .find(|r| r.request_id == snapshot.request_id)
            .unwrap()
            .context
            .as_deref()
            .unwrap();
        assert!(
            display.contains(
                "Snapshot\nRepository: /repo\nRef: refs/goat/snapshots/snapshot-secret\n"
            )
        );
        assert!(display.contains(format!("Commit: {}\n", "a".repeat(40)).as_str()));
        assert!(display.contains("Size: 42 bytes\n"));
        host.shutdown().await;
    }
}
