//! Open a host-owned, one-time approval for a host-resolved storage plan.
use std::io;

use goat2_contracts::{LogEvent, RequestId, RequestOutcome, RequestResolved, ThreadId, ThreadKind};
use goat2_host_diagnostics::storage_approval::{ConsentLedger, PlanItem, file_store, request};

use crate::core::Host;

/// The token is returned only after the exact card has been appended and its plan persisted.
pub struct OpenedStorageApproval {
    pub request_id: RequestId,
    pub token: String,
}

/// `items` must be resolved by the host, not supplied by a tool caller.
pub fn open(
    host: &Host,
    thread: &ThreadId,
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
    let id = RequestId::new(format!("storage_{}", uuid::Uuid::new_v4()));
    let opened =
        request::build(&environment, thread, &id, items, now_ms).map_err(io::Error::other)?;
    let appended = host
        .append(thread, vec![LogEvent::RequestOpened(opened.clone())])
        .map_err(io::Error::other)?;
    let result = (|| {
        let exact = matches!(appended.lines.as_slice(), [line] if matches!(&line.event, LogEvent::RequestOpened(actual) if request::matches_appended(&opened, actual)));
        if !exact {
            return Err(io::Error::other("storage approval display changed"));
        }
        let token =
            file_store::transact::<ConsentLedger, _, _>(&host.inner.opts.data_dir, |ledger| {
                ledger
                    .issue(&environment, thread.as_str(), id.as_str(), items, now_ms)
                    .map_err(io::Error::other)
            })?;
        Ok(OpenedStorageApproval {
            request_id: id.clone(),
            token,
        })
    })();
    if result.is_err() {
        host.append(
            thread,
            vec![LogEvent::RequestResolved(RequestResolved {
                request_id: id,
                outcome: RequestOutcome::Cancel,
                option_id: None,
                text: None,
                answers: None,
            })],
        )
        .map_err(io::Error::other)?;
    }
    result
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
        let items = vec![PlanItem {
            item_id: "a".into(),
            path: "/a".into(),
            bytes: 42,
            mtime_hash: "v".into(),
        }];
        let issued = open(&host, &thread, &items).unwrap();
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
            assert_eq!(found.items, items);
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
        }];
        assert!(open(&host, &thread, &hidden).is_err());
        let fold = host.inner.store.fold(&thread).unwrap();
        assert_eq!(fold.open_requests.len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let runtime = dir.path().join("runtime");
            std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(open(&host, &thread, &items).is_err());
            std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(
                host.inner.store.fold(&thread).unwrap().open_requests.len(),
                1
            );
        }
        host.shutdown().await;
    }
}
