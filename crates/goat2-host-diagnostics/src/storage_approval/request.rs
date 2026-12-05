//! Construction and exact verification of a storage approval card.
use super::{CONSENT_TTL_MS, PlanItem, PlanTarget, plan_hash};
use goat2_contracts::{
    ApprovalDecision, ApprovalOption, ItemId, ProviderRequestKind, RequestId, RequestKind,
    RequestOpened, RequestOrigin, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};

/// Build a bounded card. The caller must compare the authoritative appended event with this
/// value before issuing a token; redaction or serialization may change the displayed text.
pub fn build(
    environment: &str,
    thread: &ThreadId,
    id: &RequestId,
    items: &[PlanItem],
    now_ms: u64,
) -> Result<RequestOpened, &'static str> {
    plan_hash(environment, items)?;
    let end = now_ms.checked_add(CONSENT_TTL_MS).ok_or("invalid expiry")?;
    let now =
        chrono::DateTime::from_timestamp_millis(i64::try_from(now_ms).map_err(|_| "invalid time")?)
            .ok_or("invalid time")?
            .to_rfc3339();
    let expires =
        chrono::DateTime::from_timestamp_millis(i64::try_from(end).map_err(|_| "invalid expiry")?)
            .ok_or("invalid expiry")?
            .to_rfc3339();
    let summary = "Allow this storage cleanup?".to_owned();
    // Keep worktree wording stable so existing durable approvals still reconstruct exactly.
    let mut reason = match &items[0].target {
        PlanTarget::Worktree => "One-time cleanup of these paths:\n",
        PlanTarget::Snapshot { .. } => "One-time cleanup of these snapshots:\n",
    }
    .to_owned();
    for item in items {
        match &item.target {
            PlanTarget::Worktree => {
                reason.push_str(&format!("{} ({} bytes)\n", item.path, item.bytes))
            }
            PlanTarget::Snapshot {
                repository_path,
                ref_name,
                sha,
                owner_thread,
            } => {
                reason.push_str(&format!("Snapshot\nRepository: {repository_path}\nRef: {ref_name}\nCommit: {sha}\nOwner thread: {owner_thread}\nSize: {} bytes\n", item.bytes));
            }
        }
    }
    if reason.chars().count() > goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS {
        return Err("storage approval display is too long");
    }
    let item = TurnItem {
        id: ItemId::new(id.to_string()),
        thread_id: thread.clone(),
        run_id: None,
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status: TurnItemStatus::Waiting,
        title: Some(summary.clone()),
        started_at: Some(now.clone()),
        completed_at: None,
        updated_at: now,
        body: TurnItemBody::ApprovalRequest {
            request_id: id.clone(),
            request_kind: ProviderRequestKind::Permission,
            prompt: Some(summary.clone()),
            reason: Some(reason.clone()),
            options: Some(vec![
                ApprovalOption {
                    decision: ApprovalDecision::Accept,
                    label: "Accept".into(),
                    warning: None,
                },
                ApprovalOption {
                    decision: ApprovalDecision::Decline,
                    label: "Decline".into(),
                    warning: None,
                },
            ]),
        },
    };
    Ok(RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        opened_at: None,
        computer_use_app: None,
        request_id: id.clone(),
        run_id: None,
        item_id: None,
        kind: RequestKind::Approval,
        summary,
        context: Some(reason),
        options: None,
        recommended: None,
        item: Some(Box::new(item)),
        origin: Some(RequestOrigin::Engine),
        expires_at: Some(expires),
        secret: None,
        handoff: None,
        code_cell_approval: None,
    })
}

/// Refuse a changed kind, display, or metadata, including redaction and truncation.
pub fn matches_appended(expected: &RequestOpened, appended: &RequestOpened) -> bool {
    expected.kind == RequestKind::Approval
        && appended.kind == RequestKind::Approval
        && expected == appended
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plan(path: &str, bytes: u64) -> PlanItem {
        PlanItem {
            item_id: path.into(),
            path: path.into(),
            bytes,
            mtime_hash: "version".into(),
            target: PlanTarget::Worktree,
        }
    }

    #[test]
    fn snapshot_card_shows_each_exact_target_and_rejects_omissions() {
        let thread = ThreadId::new("thread");
        let id = RequestId::new("storage_snapshot");
        let make = |item_id: &str, ref_name: &str| PlanItem {
            item_id: item_id.into(),
            path: "/repo".into(),
            bytes: 123,
            mtime_hash: "version".into(),
            target: PlanTarget::Snapshot {
                repository_path: "/repo".into(),
                ref_name: ref_name.into(),
                sha: "a".repeat(40),
                owner_thread: "thread".into(),
            },
        };
        let items = [
            make("a", "refs/goat/snapshots/a"),
            make("b", "refs/goat/snapshots/b"),
        ];
        let opened = build("host", &thread, &id, &items, 0).unwrap();
        let text = opened.context.as_deref().unwrap();
        assert_eq!(text.matches("Snapshot\nRepository: /repo\n").count(), 2);
        assert!(text.contains("Ref: refs/goat/snapshots/a\n"));
        assert!(text.contains("Ref: refs/goat/snapshots/b\n"));
        assert_eq!(
            text.matches(format!("Commit: {}\n", "a".repeat(40)).as_str())
                .count(),
            2
        );
        assert_eq!(text.matches("Size: 123 bytes\n").count(), 2);
        let mut redacted = opened.clone();
        redacted.context = Some(text.replace("refs/goat/snapshots/a", "[REDACTED]"));
        assert!(!matches_appended(&opened, &redacted));
        let mut truncated = opened.clone();
        truncated.context.as_mut().unwrap().truncate(30);
        assert!(!matches_appended(&opened, &truncated));
        let mut invalid = items[0].clone();
        if let PlanTarget::Snapshot { owner_thread, .. } = &mut invalid.target {
            owner_thread.push('\n');
        }
        assert!(build("host", &thread, &id, &[invalid], 0).is_err());
        let long_path = format!("/{}", "x".repeat(3900));
        let mut large = items[0].clone();
        large.path = long_path.clone();
        if let PlanTarget::Snapshot {
            repository_path, ..
        } = &mut large.target
        {
            *repository_path = long_path;
        }
        assert!(build("host", &thread, &id, &[large], 0).is_err());
        assert!(
            build(
                "host",
                &thread,
                &id,
                &[items[0].clone(), plan("/other", 1)],
                0
            )
            .is_err()
        );
    }
    #[test]
    fn exact_card_and_rejections() {
        let thread = ThreadId::new("thread");
        let id = RequestId::new("storage_1");
        let opened = build("host", &thread, &id, &[plan("/a", 42), plan("/b", 0)], 0).unwrap();
        let text = opened.context.as_deref().unwrap();
        assert!(text.contains("/a (42 bytes)\n"));
        assert!(text.contains("/b (0 bytes)\n"));
        assert!(matches_appended(&opened, &opened));
        let mut changed = opened.clone();
        changed.kind = RequestKind::Question;
        assert!(!matches_appended(&opened, &changed));
        changed = opened.clone();
        changed.context = Some("[REDACTED]".into());
        assert!(!matches_appended(&opened, &changed));
        assert!(
            build(
                "host",
                &thread,
                &id,
                &[plan(&format!("/{}", "a".repeat(4000)), 1)],
                0
            )
            .is_err()
        );
    }
}
