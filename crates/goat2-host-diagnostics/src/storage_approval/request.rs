//! Construction and exact verification of a storage approval card.
use super::{CONSENT_TTL_MS, PlanItem, plan_hash};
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
    let mut reason = "One-time cleanup of these paths:\n".to_owned();
    for item in items {
        reason.push_str(&format!("{} ({} bytes)\n", item.path, item.bytes));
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
        }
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
