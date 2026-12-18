use crate::composer_outbox_ffi::{
    ComposerOutboxHandle, FfiComposerDraftKey, FfiOutboxEnqueueOutcome, FfiOutboxEnqueueRequest,
    FfiOutboxEntryKind, FfiOutboxError,
};

#[test]
fn stale_and_repeated_edit_commits_never_send_restored_draft_or_commit_another_entry() {
    let handle = ComposerOutboxHandle::new();
    let key = FfiComposerDraftKey {
        environment_id: "env-1".into(),
        scope_id: "thr-1".into(),
    };

    // Enqueue entry A and entry B.
    handle
        .set_draft_text(key.clone(), "message A".into(), 1_000)
        .unwrap();
    handle
        .submit_draft_to_outbox(
            key.clone(),
            "entry-A".into(),
            "req-A".into(),
            FfiOutboxEntryKind::ThreadMessage,
            false,
            1_010,
        )
        .unwrap();
    handle
        .set_draft_text(key.clone(), "message B".into(), 1_020)
        .unwrap();
    handle
        .submit_draft_to_outbox(
            key.clone(),
            "entry-B".into(),
            "req-B".into(),
            FfiOutboxEntryKind::ThreadMessage,
            false,
            1_030,
        )
        .unwrap();

    // User types a private unsent draft before editing A.
    handle
        .set_draft_text(key.clone(), "private unsent draft".into(), 1_040)
        .unwrap();

    // Case 1: Repeating an identical edit commit returns DuplicateIgnored and NEVER sends the restored private draft.
    let edit_a = handle
        .begin_editing_outbox_entry(key.clone(), "entry-A".into(), "message A v2".into(), 1_050)
        .unwrap();
    let token_a = edit_a.edit_session_id.expect("token_a");
    let first_commit = handle
        .commit_editing_outbox_entry(key.clone(), token_a, false, 1_060)
        .unwrap();
    assert!(matches!(
        first_commit.enqueue_outcome,
        FfiOutboxEnqueueOutcome::Enqueued { .. }
    ));

    let replay_commit = handle
        .commit_editing_outbox_entry(key.clone(), token_a, false, 1_070)
        .unwrap();
    assert!(!replay_commit.draft_cleared);
    assert!(matches!(
        replay_commit.enqueue_outcome,
        FfiOutboxEnqueueOutcome::DuplicateIgnored { .. }
    ));
    // Private draft MUST still be intact and NOT enqueued!
    assert_eq!(
        handle.get_draft(key.clone()).unwrap().unwrap().text,
        "private unsent draft"
    );
    assert_eq!(
        handle
            .list_outbox_entries(Some("env-1".into()), Some("thr-1".into()))
            .unwrap()
            .len(),
        2
    );

    // Case 2: Committing after cancellation rejects with Conflict and NEVER enqueues the restored private draft.
    let edit_b_cancel = handle
        .begin_editing_outbox_entry(
            key.clone(),
            "entry-B".into(),
            "message B temp".into(),
            1_080,
        )
        .unwrap();
    let token_b_cancel = edit_b_cancel.edit_session_id.expect("token_b_cancel");
    handle
        .cancel_editing_outbox_entry(key.clone(), token_b_cancel, 1_090)
        .unwrap();
    // Replaying same cancel token while no new session is open is idempotent Ok(None).
    assert!(
        handle
            .cancel_editing_outbox_entry(key.clone(), token_b_cancel, 1_095)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        handle.commit_editing_outbox_entry(key.clone(), token_b_cancel, false, 1_100),
        Err(FfiOutboxError::Conflict { .. })
    ));
    assert_eq!(
        handle.get_draft(key.clone()).unwrap().unwrap().text,
        "private unsent draft"
    );
    assert_eq!(
        handle
            .list_outbox_entries(Some("env-1".into()), Some("thr-1".into()))
            .unwrap()
            .len(),
        2
    );

    // Case 3: Stale commit OR stale cancel with old token while entry-B is open MUST NOT touch B!
    let edit_b = handle
        .begin_editing_outbox_entry(key.clone(), "entry-B".into(), "message B v2".into(), 1_110)
        .unwrap();
    let token_b = edit_b.edit_session_id.expect("token_b");
    assert_ne!(token_a, token_b);
    assert!(matches!(
        handle.commit_editing_outbox_entry(key.clone(), token_a, false, 1_120),
        Err(FfiOutboxError::Conflict { .. })
    ));
    assert!(matches!(
        handle.cancel_editing_outbox_entry(key.clone(), token_b_cancel, 1_125),
        Err(FfiOutboxError::Conflict { .. })
    ));
    // Entry B MUST still be reserved (is_editing == true) and NOT prematurely committed or dispatchable!
    let entry_b = handle
        .list_outbox_entries(Some("env-1".into()), Some("thr-1".into()))
        .unwrap()
        .into_iter()
        .find(|e| e.entry_id == "entry-B")
        .unwrap();
    assert!(entry_b.is_editing);
    assert!(entry_b.payload_json.contains("message B\""));
}

#[test]
fn raw_non_composer_payloads_and_incompatible_kinds_are_rejected_before_reservation() {
    let handle = ComposerOutboxHandle::new();
    let key = FfiComposerDraftKey {
        environment_id: "env-1".into(),
        scope_id: "thr-1".into(),
    };

    // 1) Raw ThreadMessage with custom JSON fields and separate attachment_paths MUST be rejected.
    handle
        .enqueue_outbox_entry(
            FfiOutboxEnqueueRequest {
                entry_id: "raw-msg".into(),
                client_request_id: "req-raw-msg".into(),
                environment_id: "env-1".into(),
                scope_id: "thr-1".into(),
                kind: FfiOutboxEntryKind::ThreadMessage,
                payload_json: "{\"customField\":42,\"text\":\"hello\"}".into(),
                attachment_paths: vec!["file:///documents/t3-composer-attachments/raw.txt".into()],
                tombstone_epoch: None,
            },
            1_000,
        )
        .unwrap();
    handle.drain_outbox_changes(0).unwrap();

    assert!(matches!(
        handle.begin_editing_outbox_entry(key.clone(), "raw-msg".into(), "edited".into(), 1_010),
        Err(FfiOutboxError::Conflict { .. })
    ));
    // Zero spurious outbox changes and entry remains unreserved with original fields intact.
    assert_eq!(handle.handle_stats().unwrap().outbox_pending_changes, 0);

    // 2) OfflineApproval MUST be rejected for composer editing even if payload looks like JSON.
    handle
        .enqueue_outbox_entry(
            FfiOutboxEnqueueRequest {
                entry_id: "raw-appr".into(),
                client_request_id: "req-raw-appr".into(),
                environment_id: "env-1".into(),
                scope_id: "thr-1".into(),
                kind: FfiOutboxEntryKind::OfflineApproval,
                payload_json: "{\"decision\":\"approve\"}".into(),
                attachment_paths: vec![],
                tombstone_epoch: Some(15),
            },
            1_020,
        )
        .unwrap();
    handle.drain_outbox_changes(0).unwrap();

    assert!(matches!(
        handle.begin_editing_outbox_entry(key.clone(), "raw-appr".into(), "edited".into(), 1_030),
        Err(FfiOutboxError::Conflict { .. })
    ));
    assert_eq!(handle.handle_stats().unwrap().outbox_pending_changes, 0);

    // 3) ValidatedSendPayload with extra NESTED fields (attachments[0].caption / modelSelection.options) MUST be rejected!
    let nested_payload = serde_json::json!({
        "key": { "environmentId": "env-1", "scopeId": "thr-1" },
        "text": "nested",
        "attachments": [{
            "attachmentId": "att-1",
            "filePath": "file:///documents/t3-composer-attachments/a.txt",
            "fileName": "a.txt",
            "mimeType": "text/plain",
            "byteSize": 10,
            "sha256Hex": "a".repeat(64),
            "stagedAtMs": 1000,
            "caption": "would be silently lost"
        }],
        "modelSelection": {
            "providerInstanceId": "codex",
            "modelId": "gpt-6.3-astra",
            "reasoningEffort": "high",
            "interactionMode": "default",
            "options": { "serviceTier": "default" }
        },
        "replyToMessageId": null,
        "totalAttachmentBytes": 10,
        "validatedAtMs": 1000
    });
    handle
        .enqueue_outbox_entry(
            FfiOutboxEnqueueRequest {
                entry_id: "nested-extra".into(),
                client_request_id: "req-nested-extra".into(),
                environment_id: "env-1".into(),
                scope_id: "thr-1".into(),
                kind: FfiOutboxEntryKind::ThreadMessage,
                payload_json: nested_payload.to_string(),
                attachment_paths: vec!["file:///documents/t3-composer-attachments/a.txt".into()],
                tombstone_epoch: None,
            },
            1_040,
        )
        .unwrap();
    handle.drain_outbox_changes(0).unwrap();
    assert!(matches!(
        handle.begin_editing_outbox_entry(key, "nested-extra".into(), "edited".into(), 1_050),
        Err(FfiOutboxError::Conflict { .. })
    ));
    assert_eq!(handle.handle_stats().unwrap().outbox_pending_changes, 0);
}
