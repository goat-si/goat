//! Read-only verification of a storage cleanup request in the durable thread log.
use goat2_contracts::{
    LogEvent, RequestId, RequestOpened, RequestOutcome, RequestResolved, ThreadId,
};
use goat2_host_diagnostics::storage_approval::{AuthoritativeApproval, PlanItem, request};

use crate::core::Host;

const PAGE_SIZE: usize = 256;
const MAX_PAGES: usize = 128;

#[derive(Debug, PartialEq, Eq)]
pub enum LookupError {
    Missing,
    Pending,
    Rejected,
    Invalid,
    Unavailable,
}

pub struct VerifiedApproval {
    thread: ThreadId,
    opened: RequestOpened,
    resolved: RequestResolved,
}

impl VerifiedApproval {
    pub fn as_authoritative(&self) -> AuthoritativeApproval<'_> {
        AuthoritativeApproval {
            thread_id: self.thread.as_str(),
            request_id: self.opened.request_id.as_str(),
            kind: &self.opened.kind,
            outcome: &self.resolved.outcome,
        }
    }
}

/// `environment` and `items` must come from the persisted issued plan, never a caller.
/// Scans at most 128 pages and fails closed on gaps, concurrent log changes or bad data.
pub fn lookup(
    host: &Host,
    environment: &str,
    thread: &ThreadId,
    id: &RequestId,
    items: &[PlanItem],
) -> Result<VerifiedApproval, LookupError> {
    let identity = std::fs::read_to_string(
        host.inner
            .opts
            .data_dir
            .join(goat2_fleet::identity::DEVICE_ID_FILE),
    )
    .map_err(|_| LookupError::Unavailable)?;
    if identity.trim_matches(goat2_contracts::serde_util::is_ecmascript_whitespace) != environment {
        return Err(LookupError::Invalid);
    }
    let store = &host.inner.store;
    let epoch = store.thread_epoch(thread).ok_or(LookupError::Missing)?;
    let incarnation = store
        .thread_incarnation(thread)
        .ok_or(LookupError::Unavailable)?;
    let head = store.last_seq(thread).ok_or(LookupError::Missing)?;
    let mut before = head.checked_add(1).ok_or(LookupError::Unavailable)?;
    let mut opened = None;
    let mut resolved = None;
    let mut complete = false;
    for _ in 0..MAX_PAGES {
        let (lines, more, first) = store
            .read_page_cursor(thread, before, PAGE_SIZE)
            .map_err(|_| LookupError::Unavailable)?;
        let first = first.ok_or(LookupError::Unavailable)?;
        if first >= before
            || lines.len() as u64 != before - first
            || lines
                .iter()
                .enumerate()
                .any(|(i, l)| l.seq != first + i as u64)
        {
            return Err(LookupError::Unavailable);
        }
        for line in lines.into_iter().rev() {
            match line.event {
                LogEvent::RequestOpened(value) if value.request_id == *id => {
                    if opened.is_some() {
                        return Err(LookupError::Invalid);
                    }
                    opened = Some((line.seq, value));
                }
                LogEvent::RequestResolved(value) if value.request_id == *id => {
                    resolved = Some((line.seq, value))
                }
                _ => {}
            }
        }
        if !more {
            if first != 1 {
                return Err(LookupError::Unavailable);
            }
            complete = true;
            break;
        }
        before = first;
    }
    if !complete
        || store.thread_epoch(thread) != Some(epoch)
        || store.thread_incarnation(thread) != Some(incarnation)
        || store.last_seq(thread) != Some(head)
    {
        return Err(LookupError::Unavailable);
    }
    let (opened_seq, opened) = opened.ok_or(LookupError::Missing)?;
    if resolved.as_ref().is_some_and(|(seq, _)| *seq <= opened_seq) {
        return Err(LookupError::Invalid);
    }
    verify(
        environment,
        thread,
        id,
        items,
        Some(opened),
        resolved.map(|(_, value)| value),
    )
}

fn verify(
    environment: &str,
    thread: &ThreadId,
    id: &RequestId,
    items: &[PlanItem],
    opened: Option<RequestOpened>,
    resolved: Option<RequestResolved>,
) -> Result<VerifiedApproval, LookupError> {
    let opened = opened.ok_or(LookupError::Missing)?;
    let started = opened
        .item
        .as_ref()
        .and_then(|item| item.started_at.as_deref())
        .ok_or(LookupError::Invalid)?;
    let millis = chrono::DateTime::parse_from_rfc3339(started)
        .map_err(|_| LookupError::Invalid)?
        .timestamp_millis();
    let expected = request::build(
        environment,
        thread,
        id,
        items,
        u64::try_from(millis).map_err(|_| LookupError::Invalid)?,
    )
    .map_err(|_| LookupError::Invalid)?;
    if !request::matches_appended(&expected, &opened) {
        return Err(LookupError::Invalid);
    }
    let resolved = resolved.ok_or(LookupError::Pending)?;
    if resolved.outcome != RequestOutcome::Accept {
        return Err(LookupError::Rejected);
    }
    if resolved.option_id.is_some() || resolved.text.is_some() || resolved.answers.is_some() {
        return Err(LookupError::Invalid);
    }
    Ok(VerifiedApproval {
        thread: thread.clone(),
        opened,
        resolved,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{RequestKind, RequestOrigin};
    use goat2_host_diagnostics::storage_approval::PlanTarget;

    #[test]
    fn exact_request_and_one_time_accept_required() {
        let thread = ThreadId::new("fixture-thread");
        let id = RequestId::new("storage_fixture");
        let items = [PlanItem {
            item_id: "a".into(),
            path: "/fixture".into(),
            bytes: 7,
            mtime_hash: "v".into(),
            target: PlanTarget::Worktree,
        }];
        let opened = request::build("host", &thread, &id, &items, 1234).unwrap();
        let resolution = |outcome| RequestResolved {
            request_id: id.clone(),
            outcome,
            option_id: None,
            text: None,
            answers: None,
        };
        let check = |open, resolved| verify("host", &thread, &id, &items, open, resolved).err();
        assert_eq!(
            check(
                Some(opened.clone()),
                Some(resolution(RequestOutcome::Accept))
            ),
            None
        );
        assert_eq!(
            check(Some(opened.clone()), None),
            Some(LookupError::Pending)
        );
        assert_eq!(check(None, None), Some(LookupError::Missing));
        for outcome in [
            RequestOutcome::Decline,
            RequestOutcome::Cancel,
            RequestOutcome::AcceptForSession,
            RequestOutcome::AcceptAlways,
        ] {
            assert_eq!(
                check(Some(opened.clone()), Some(resolution(outcome))),
                Some(LookupError::Rejected)
            );
        }
        let mut wrong = opened.clone();
        wrong.kind = RequestKind::Question;
        assert_eq!(
            check(Some(wrong), Some(resolution(RequestOutcome::Accept))),
            Some(LookupError::Invalid)
        );
        let mut wrong = opened.clone();
        wrong.origin = Some(RequestOrigin::Agent);
        assert_eq!(
            check(Some(wrong), Some(resolution(RequestOutcome::Accept))),
            Some(LookupError::Invalid)
        );
        assert_eq!(
            verify(
                "host",
                &ThreadId::new("other"),
                &id,
                &items,
                Some(opened),
                Some(resolution(RequestOutcome::Accept))
            )
            .err(),
            Some(LookupError::Invalid)
        );
    }

    #[test]
    fn snapshot_authority_binds_displayed_repository_ref_sha_and_bytes() {
        let thread = ThreadId::new("fixture-thread");
        let id = RequestId::new("storage_snapshot_fixture");
        let item = PlanItem {
            item_id: "snapshot".into(),
            path: "/fixture/repo".into(),
            bytes: 7,
            mtime_hash: "v".into(),
            target: PlanTarget::Snapshot {
                repository_path: "/fixture/repo".into(),
                ref_name: "refs/goat/snapshots/fixture".into(),
                sha: "a".repeat(40),
                owner_thread: "owner".into(),
            },
        };
        let opened =
            request::build("host", &thread, &id, std::slice::from_ref(&item), 1234).unwrap();
        let resolution = RequestResolved {
            request_id: id.clone(),
            outcome: RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
        };
        let check = |item: &PlanItem, card: &RequestOpened| {
            verify(
                "host",
                &thread,
                &id,
                std::slice::from_ref(item),
                Some(card.clone()),
                Some(resolution.clone()),
            )
            .err()
        };
        assert_eq!(check(&item, &opened), None);
        let context = opened.context.as_deref().unwrap();
        for part in [
            "snapshot",
            "/fixture/repo",
            "refs/goat/snapshots/fixture",
            &"a".repeat(40),
            "7",
        ] {
            assert!(context.contains(part), "snapshot approval omits {part}");
        }
        let mut changed = item.clone();
        if let PlanTarget::Snapshot { ref mut sha, .. } = changed.target {
            *sha = "b".repeat(40);
        }
        assert_eq!(check(&changed, &opened), Some(LookupError::Invalid));
        let mut changed = item.clone();
        changed.bytes += 1;
        assert_eq!(check(&changed, &opened), Some(LookupError::Invalid));
        let mut changed = item.clone();
        changed.path = "/fixture/other".into();
        if let PlanTarget::Snapshot {
            ref mut repository_path,
            ..
        } = changed.target
        {
            *repository_path = changed.path.clone();
        }
        assert_eq!(check(&changed, &opened), Some(LookupError::Invalid));
        let mut changed = item.clone();
        if let PlanTarget::Snapshot {
            ref mut ref_name, ..
        } = changed.target
        {
            ref_name.push_str("-other");
        }
        assert_eq!(check(&changed, &opened), Some(LookupError::Invalid));
        let mut redacted = opened.clone();
        redacted.context = Some("[REDACTED]".into());
        assert_eq!(check(&item, &redacted), Some(LookupError::Invalid));
        let mut redacted_item = opened.clone();
        if let goat2_contracts::TurnItemBody::ApprovalRequest { reason, .. } =
            &mut redacted_item.item.as_mut().unwrap().body
        {
            *reason = Some("[REDACTED]".into());
        } else {
            panic!("missing approval item");
        }
        assert_eq!(check(&item, &redacted_item), Some(LookupError::Invalid));
    }

    #[tokio::test]
    async fn durable_pending_then_declined_cannot_be_approved() {
        use crate::store::{LaneAStore, ThreadStore};
        use goat2_contracts::{FollowUpMode, ThreadCard, ThreadCreated, ThreadKind};
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let card: ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        let thread = ThreadId::new("storage-resolution-fixture");
        store
            .create(
                &thread,
                ThreadCreated {
                    kind: ThreadKind::User,
                    title: "fixture".into(),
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
                "fixture".into(),
                "/tmp".into(),
            ),
            store,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let items = [PlanItem {
            item_id: "a".into(),
            path: "/fixture".into(),
            bytes: 7,
            mtime_hash: "v".into(),
            target: PlanTarget::Worktree,
        }];
        let issued =
            crate::diagnostics::storage_request::open(&host, &thread, "fixture-key", &items)
                .unwrap();
        let environment =
            std::fs::read_to_string(dir.path().join(goat2_fleet::identity::DEVICE_ID_FILE))
                .unwrap();
        let environment = environment.trim();
        assert_eq!(
            lookup(&host, environment, &thread, &issued.request_id, &items).err(),
            Some(LookupError::Pending)
        );
        host.append(
            &thread,
            vec![LogEvent::RequestResolved(RequestResolved {
                request_id: issued.request_id.clone(),
                outcome: RequestOutcome::Decline,
                option_id: None,
                text: None,
                answers: None,
            })],
        )
        .unwrap();
        assert_eq!(
            lookup(&host, environment, &thread, &issued.request_id, &items).err(),
            Some(LookupError::Rejected)
        );
        host.append(
            &thread,
            vec![LogEvent::RequestResolved(RequestResolved {
                request_id: issued.request_id.clone(),
                outcome: RequestOutcome::Accept,
                option_id: None,
                text: None,
                answers: None,
            })],
        )
        .unwrap();
        assert_eq!(
            lookup(&host, environment, &thread, &issued.request_id, &items).err(),
            Some(LookupError::Rejected)
        );
        let accepted =
            crate::diagnostics::storage_request::open(&host, &thread, "fixture-key-2", &items)
                .unwrap();
        host.append(
            &thread,
            vec![LogEvent::RequestResolved(RequestResolved {
                request_id: accepted.request_id.clone(),
                outcome: RequestOutcome::Accept,
                option_id: None,
                text: None,
                answers: None,
            })],
        )
        .unwrap();
        let approval = lookup(&host, environment, &thread, &accepted.request_id, &items).unwrap();
        assert_eq!(*approval.as_authoritative().outcome, RequestOutcome::Accept);
        assert_eq!(
            lookup(&host, "other-host", &thread, &accepted.request_id, &items).err(),
            Some(LookupError::Invalid)
        );
        assert_eq!(
            lookup(
                &host,
                environment,
                &thread,
                &RequestId::new("absent"),
                &items
            )
            .err(),
            Some(LookupError::Missing)
        );
        host.shutdown().await;
    }
}
