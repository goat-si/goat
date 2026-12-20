use crate::contracts::CoreContractError;
use crate::outbox_delivery::{
    OUTBOX_SNAPSHOT_SCHEMA_VERSION, OutboxDeliveryEngine, OutboxDeliveryError,
    OutboxEnqueueOutcome, OutboxEnqueueRequest, OutboxEntryKind, OutboxEntryStatus,
    OutboxUploadedAttachment, OutboxWaitReason, RetryPolicy, UPLOAD_RETRY_EXHAUSTED_MESSAGE,
};

fn req(
    entry_id: &str,
    client_req_id: &str,
    env: &str,
    scope: &str,
    kind: OutboxEntryKind,
    text: &str,
) -> OutboxEnqueueRequest {
    OutboxEnqueueRequest {
        entry_id: entry_id.into(),
        client_request_id: client_req_id.into(),
        environment_id: env.into(),
        scope_id: scope.into(),
        kind,
        payload_json: format!("{{\"text\":\"{text}\"}}"),
        attachment_paths: Vec::new(),
        tombstone_epoch: None,
    }
}

#[test]
fn idempotent_enqueue_and_ack_prevent_duplicate_sends() {
    let mut engine = OutboxDeliveryEngine::default();
    let first = engine
        .enqueue(
            req(
                "e1",
                "req-1",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "hi",
            ),
            1_000,
        )
        .unwrap();
    assert!(matches!(first, OutboxEnqueueOutcome::Enqueued { .. }));

    // Re-enqueuing same client_request_id while active returns DuplicateIgnored.
    let dup = engine
        .enqueue(
            req(
                "e1-dup",
                "req-1",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "hi",
            ),
            1_050,
        )
        .unwrap();
    assert!(matches!(
        dup,
        OutboxEnqueueOutcome::DuplicateIgnored {
            status: OutboxEntryStatus::Queued,
            ..
        }
    ));
    assert_eq!(engine.len(), 1);

    // Dispatch on socket gen 1 -> InFlight; dispatching again on gen 1 returns nothing.
    let batch1 = engine
        .take_ready_for_dispatch("env-1", 1, 1_100, 10)
        .unwrap();
    assert_eq!(batch1.len(), 1);
    assert_eq!(batch1[0].status, OutboxEntryStatus::InFlight);
    assert!(
        engine
            .take_ready_for_dispatch("env-1", 1, 1_150, 10)
            .unwrap()
            .is_empty()
    );

    // Ack delivered -> removes from active queue, records in dedup ledger.
    let acked = engine.ack_delivered("req-1", 1_200).unwrap().unwrap();
    assert_eq!(acked.status, OutboxEntryStatus::Delivered);
    assert!(engine.is_empty());

    // Duplicate ack is an idempotent no-op.
    assert!(engine.ack_delivered("req-1", 1_250).unwrap().is_none());

    // Re-enqueuing same client_request_id after delivery is still deduplicated!
    let post_ack_dup = engine
        .enqueue(
            req(
                "e1-late",
                "req-1",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "hi",
            ),
            1_300,
        )
        .unwrap();
    assert!(matches!(
        post_ack_dup,
        OutboxEnqueueOutcome::DuplicateIgnored {
            status: OutboxEntryStatus::Delivered,
            ..
        }
    ));
}

#[test]
fn strict_fifo_per_thread_and_concurrent_dispatch_across_threads() {
    let mut engine = OutboxDeliveryEngine::default();
    engine
        .enqueue(
            req(
                "e1",
                "req-1",
                "env-1",
                "thr-A",
                OutboxEntryKind::ThreadMessage,
                "first A",
            ),
            1_000,
        )
        .unwrap();
    engine
        .enqueue(
            req(
                "e2",
                "req-2",
                "env-1",
                "thr-A",
                OutboxEntryKind::ThreadMessage,
                "second A",
            ),
            1_010,
        )
        .unwrap();
    engine
        .enqueue(
            req(
                "e3",
                "req-3",
                "env-1",
                "thr-B",
                OutboxEntryKind::ThreadMessage,
                "first B",
            ),
            1_020,
        )
        .unwrap();

    // First dispatch takes head of thr-A (e1) AND head of thr-B (e3), holding e2 behind e1!
    let dispatched = engine
        .take_ready_for_dispatch("env-1", 1, 1_100, 10)
        .unwrap();
    let ids: Vec<&str> = dispatched.iter().map(|e| e.entry_id.as_str()).collect();
    assert_eq!(ids, vec!["e1", "e3"]);

    // While e1 is InFlight, e2 stays blocked.
    assert!(
        engine
            .take_ready_for_dispatch("env-1", 1, 1_200, 10)
            .unwrap()
            .is_empty()
    );

    // Once e1 is acknowledged, e2 unlocks immediately!
    engine.ack_delivered("req-1", 1_300).unwrap();
    let next = engine
        .take_ready_for_dispatch("env-1", 1, 1_310, 10)
        .unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].entry_id, "e2");
}

#[test]
fn bounded_exponential_backoff_and_max_attempts_transition_to_failed_permanent() {
    let policy = RetryPolicy {
        base_delay_ms: 1_000,
        max_delay_ms: 4_000,
        max_attempts: 3,
        jitter_basis_points: 0,
    };
    let mut engine = OutboxDeliveryEngine::with_validated_policy(policy).unwrap();
    engine
        .enqueue(
            req(
                "e1",
                "req-retry",
                "env-1",
                "thr-1",
                OutboxEntryKind::BotMessage,
                "ping",
            ),
            10_000,
        )
        .unwrap();

    // Attempt 1 fails -> backoff = 1_000ms (next at 11_000).
    let d1 = engine
        .take_ready_for_dispatch("env-1", 1, 10_000, 4)
        .unwrap();
    assert_eq!(d1[0].attempt_count, 1);
    let f1 = engine
        .record_transient_failure("req-retry", 1, "timeout".into(), 10_000)
        .unwrap();
    assert_eq!(f1.status, OutboxEntryStatus::RetryScheduled);
    assert_eq!(f1.next_retry_at_ms, Some(11_000));
    assert_eq!(engine.next_retry_deadline_ms(Some("env-1")), Some(11_000));

    // Too early -> not dispatched.
    assert!(
        engine
            .take_ready_for_dispatch("env-1", 1, 10_999, 4)
            .unwrap()
            .is_empty()
    );

    // Attempt 2 at 11_000 fails -> backoff = 2_000ms (next at 13_000).
    let d2 = engine
        .take_ready_for_dispatch("env-1", 1, 11_000, 4)
        .unwrap();
    assert_eq!(d2[0].attempt_count, 2);
    let f2 = engine
        .record_transient_failure("req-retry", 1, "timeout 2".into(), 11_000)
        .unwrap();
    assert_eq!(f2.status, OutboxEntryStatus::RetryScheduled);
    assert_eq!(f2.next_retry_at_ms, Some(13_000));

    // Attempt 3 at 13_000 fails -> attempts exhausted -> FailedPermanent!
    let d3 = engine
        .take_ready_for_dispatch("env-1", 1, 13_000, 4)
        .unwrap();
    assert_eq!(d3[0].attempt_count, 3);
    let f3 = engine
        .record_transient_failure("req-retry", 1, "timeout 3".into(), 13_000)
        .unwrap();
    assert_eq!(f3.status, OutboxEntryStatus::FailedPermanent);
    assert!(f3.next_retry_at_ms.is_none());
}

#[test]
fn socket_reconnect_requeues_stale_in_flight_and_ignores_stale_generation_failures() {
    let mut engine = OutboxDeliveryEngine::default();
    engine
        .enqueue(
            req(
                "e1",
                "req-rc",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "hello",
            ),
            1_000,
        )
        .unwrap();

    // Dispatched on socket gen 1.
    let d1 = engine
        .take_ready_for_dispatch("env-1", 1, 1_000, 4)
        .unwrap();
    assert_eq!(d1[0].in_flight_socket_generation, Some(1));

    // Reconnect on socket gen 2 transitions stale gen-1 in-flight to RetryScheduled at now_ms.
    let reconciled = engine.on_socket_reconnected("env-1", 2, 2_000).unwrap();
    assert_eq!(reconciled.len(), 1);
    assert_eq!(reconciled[0].status, OutboxEntryStatus::RetryScheduled);
    assert_eq!(reconciled[0].client_request_id, "req-rc");

    // Redispached on socket gen 2.
    let d2 = engine
        .take_ready_for_dispatch("env-1", 2, 2_000, 4)
        .unwrap();
    assert_eq!(d2.len(), 1);
    assert_eq!(d2[0].attempt_count, 2);
    assert_eq!(d2[0].in_flight_socket_generation, Some(2));

    // Stale transient failure from gen 1 MUST be ignored without disturbing gen-2 InFlight!
    let stale = engine
        .record_transient_failure("req-rc", 1, "old socket closed".into(), 2_050)
        .unwrap();
    assert_eq!(stale.status, OutboxEntryStatus::InFlight);
    assert_eq!(stale.in_flight_socket_generation, Some(2));

    // Reconnect call repeated for the SAME gen 2 does NOT reset active gen-2 InFlight.
    assert!(
        engine
            .on_socket_reconnected("env-1", 2, 2_100)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn cancel_edit_before_send_migration_gate_and_tombstone_floor() {
    let mut engine = OutboxDeliveryEngine::default();

    // Migration gate blocks enqueue & dispatch when incomplete.
    engine.set_migration_cleanup_complete(false);
    assert!(matches!(
        engine.enqueue(
            req(
                "e0",
                "req-0",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "blocked"
            ),
            1_000
        ),
        Err(OutboxDeliveryError::MigrationCleanupPending)
    ));
    engine.set_migration_cleanup_complete(true);

    // Offline approval tombstone floor rejects stale epoch <= floor.
    engine.set_tombstone_floor("env-1", 10, 1_000);
    let mut stale_approval = req(
        "e-appr",
        "req-appr",
        "env-1",
        "thr-1",
        OutboxEntryKind::OfflineApproval,
        "approve",
    );
    stale_approval.tombstone_epoch = Some(10);
    assert!(matches!(
        engine.enqueue(stale_approval, 1_050),
        Err(OutboxDeliveryError::TombstoneRejected { .. })
    ));

    // Edit-before-send works while Queued (attempt_count == 0).
    engine
        .enqueue(
            req(
                "e-edit",
                "req-edit",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "draft",
            ),
            1_100,
        )
        .unwrap();
    let edited = engine
        .edit_before_send("e-edit", "{\"text\":\"edited\"}".into(), vec![], 1_150)
        .unwrap();
    assert_eq!(edited.payload_json, "{\"text\":\"edited\"}");

    // Once dispatched (InFlight), both edit and cancel are rejected with Conflict!
    engine
        .take_ready_for_dispatch("env-1", 1, 1_200, 4)
        .unwrap();
    assert!(matches!(
        engine.edit_before_send("e-edit", "{\"text\":\"too-late\"}".into(), vec![], 1_210),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::Conflict { .. }
        ))
    ));
    assert!(matches!(
        engine.cancel_entry("e-edit", 1_220),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::Conflict { .. }
        ))
    ));

    // Permanent failure allows replace_failed_entry with a fresh client_request_id, or cancel.
    engine
        .record_permanent_failure("req-edit", 1, "rejected".into(), 1_250)
        .unwrap();
    let replaced = engine
        .replace_failed_entry(
            "e-edit",
            "req-edit-v2".into(),
            "{\"text\":\"fixed\"}".into(),
            vec![],
            1_300,
        )
        .unwrap();
    assert_eq!(replaced.status, OutboxEntryStatus::Queued);
    assert_eq!(replaced.client_request_id, "req-edit-v2");
    assert_eq!(replaced.attempt_count, 0);

    // Cancel queued entry succeeds cleanly.
    let cancelled = engine.cancel_entry("e-edit", 1_350).unwrap();
    assert_eq!(cancelled.entry_id, "e-edit");
    assert!(engine.is_empty());
}

#[test]
fn attachment_upload_failure_tracks_partial_receipts_and_replays_only_failed_paths() {
    let policy = RetryPolicy {
        base_delay_ms: 500,
        max_delay_ms: 2_000,
        max_attempts: 2,
        jitter_basis_points: 0,
    };
    let mut engine = OutboxDeliveryEngine::with_validated_policy(policy).unwrap();

    let path_a = "file:///documents/t3-composer-attachments/a.png".to_owned();
    let path_b = "file:///documents/t3-composer-attachments/b.pdf".to_owned();
    engine
        .enqueue(
            OutboxEnqueueRequest {
                entry_id: "e-att".into(),
                client_request_id: "req-att".into(),
                environment_id: "env-1".into(),
                scope_id: "thr-1".into(),
                kind: OutboxEntryKind::ThreadMessage,
                payload_json: r#"{"text":"two files"}"#.into(),
                attachment_paths: vec![path_a.clone(), path_b.clone()],
                tombstone_epoch: None,
            },
            1_000,
        )
        .unwrap();

    // Dispatch attempt 1: a.png uploaded, b.pdf fails transiently -> UploadRetryScheduled.
    let dispatched = engine
        .take_ready_for_dispatch("env-1", 1, 1_100, 4)
        .unwrap();
    assert_eq!(dispatched.len(), 1);
    let partial = engine
        .record_attachment_upload_failure(
            "req-att",
            Some(1),
            vec![path_b.clone()],
            vec![OutboxUploadedAttachment {
                local_path: path_a.clone(),
                remote_attachment_id: "srv-a-1".into(),
                uploaded_at_ms: 1_150,
            }],
            "upload timeout".into(),
            false,
            1_200,
        )
        .unwrap();
    assert_eq!(partial.status, OutboxEntryStatus::RetryScheduled);
    assert_eq!(
        partial.wait_reason,
        Some(OutboxWaitReason::UploadRetryScheduled)
    );
    assert_eq!(partial.failed_attachment_paths, vec![path_b.clone()]);
    assert_eq!(partial.uploaded_attachments.len(), 1);
    assert_eq!(
        partial.uploaded_attachments[0].remote_attachment_id,
        "srv-a-1"
    );
    assert_eq!(partial.upload_attempt_count, 1);
    assert_eq!(partial.lifetime_upload_attempts, 1);
    assert_eq!(partial.next_retry_at_ms, Some(1_700));

    // Dispatch attempt 2 at retry deadline: b.pdf fails again -> exhausts max_attempts -> UploadRetryExhausted.
    let d2 = engine
        .take_ready_for_dispatch("env-1", 1, 1_700, 4)
        .unwrap();
    assert_eq!(d2.len(), 1);
    let exhausted = engine
        .record_attachment_upload_failure(
            "req-att",
            Some(1),
            vec![],
            vec![],
            "".into(),
            false,
            1_800,
        )
        .unwrap();
    assert_eq!(exhausted.status, OutboxEntryStatus::FailedPermanent);
    assert_eq!(
        exhausted.wait_reason,
        Some(OutboxWaitReason::UploadRetryExhausted)
    );
    assert_eq!(
        exhausted.last_error.as_deref(),
        Some(UPLOAD_RETRY_EXHAUSTED_MESSAGE)
    );
    assert_eq!(exhausted.failed_attachment_paths, vec![path_b.clone()]);
    assert_eq!(exhausted.uploaded_attachments.len(), 1);
    assert_eq!(exhausted.upload_attempt_count, 2);
    assert_eq!(exhausted.lifetime_upload_attempts, 2);

    // Manual retry resets attempt counters and wait_reason while keeping uploaded a.png + failed b.pdf!
    let retried = engine.retry_failed_entry("e-att", 2_000).unwrap();
    assert_eq!(retried.status, OutboxEntryStatus::Queued);
    assert_eq!(retried.attempt_count, 0);
    assert_eq!(retried.upload_attempt_count, 0);
    assert_eq!(retried.lifetime_upload_attempts, 2);
    assert_eq!(retried.wait_reason, None);
    assert_eq!(retried.failed_attachment_paths, vec![path_b.clone()]);
    assert_eq!(retried.uploaded_attachments.len(), 1);

    // Replay succeeds for b.pdf -> failed_attachment_paths clears and both receipts are stored.
    engine
        .take_ready_for_dispatch("env-1", 1, 2_100, 4)
        .unwrap();
    let uploaded_ok = engine
        .record_attachment_upload_succeeded(
            "e-att",
            vec![OutboxUploadedAttachment {
                local_path: path_b.clone(),
                remote_attachment_id: "srv-b-2".into(),
                uploaded_at_ms: 2_150,
            }],
            2_150,
        )
        .unwrap();
    assert!(uploaded_ok.failed_attachment_paths.is_empty());
    assert_eq!(uploaded_ok.uploaded_attachments.len(), 2);
    assert_eq!(uploaded_ok.wait_reason, None);

    // Rejects unknown attachment paths without mutating existing state.
    assert!(matches!(
        engine.record_attachment_upload_succeeded(
            "e-att",
            vec![OutboxUploadedAttachment {
                local_path: "file:///documents/t3-composer-attachments/unknown.txt".into(),
                remote_attachment_id: "srv-bad".into(),
                uploaded_at_ms: 2_160,
            }],
            2_160,
        ),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::InvalidInput { .. }
        ))
    ));
}

#[test]
fn snapshot_round_trip_reconciles_in_flight_and_edit_reservations_and_preserves_fences() {
    let mut engine = OutboxDeliveryEngine::default();
    engine.set_tombstone_floor("env-1", 7, 900);

    // 1. Delivered entry -> acked ledger.
    engine
        .enqueue(
            req(
                "e-ack",
                "req-ack",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "done",
            ),
            1_000,
        )
        .unwrap();
    engine
        .take_ready_for_dispatch("env-1", 4, 1_010, 4)
        .unwrap();
    engine.ack_delivered("req-ack", 1_020).unwrap();

    // 2. Attempted + cancelled entry -> retired fence.
    engine
        .enqueue(
            req(
                "e-ret",
                "req-ret",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "cancelled",
            ),
            1_030,
        )
        .unwrap();
    engine
        .take_ready_for_dispatch("env-1", 4, 1_040, 4)
        .unwrap();
    engine.on_socket_reconnected("env-1", 5, 1_050).unwrap();
    engine.cancel_entry("e-ret", 1_060).unwrap();

    // 3. In-flight entry at crash time.
    engine
        .enqueue(
            req(
                "e-inflight",
                "req-inflight",
                "env-1",
                "thr-2",
                OutboxEntryKind::ThreadMessage,
                "mid-send",
            ),
            1_070,
        )
        .unwrap();
    engine
        .take_ready_for_dispatch("env-1", 5, 1_080, 4)
        .unwrap();

    // 4. Queued entry with an ephemeral composer edit reservation.
    engine
        .enqueue(
            req(
                "e-editing",
                "req-editing",
                "env-1",
                "thr-3",
                OutboxEntryKind::ThreadMessage,
                "editing",
            ),
            1_090,
        )
        .unwrap();
    engine
        .begin_editing_entry("e-editing", "env-1", "thr-3", 1_100)
        .unwrap();

    let snapshot = engine.to_snapshot();
    assert_eq!(snapshot.schema_version, OUTBOX_SNAPSHOT_SCHEMA_VERSION);

    let (mut restored, report) =
        OutboxDeliveryEngine::from_snapshot(snapshot, RetryPolicy::default()).unwrap();
    assert_eq!(report.reloaded_entries, 2);
    assert_eq!(report.recovered_in_flight, 1);
    assert_eq!(report.cleared_edit_reservations, 1);
    assert!(report.mutated_on_restore);

    // Crash-interrupted InFlight becomes RetryScheduled with DeliveryUncertain and cleared socket gen.
    let inflight = restored.get_entry("e-inflight").unwrap();
    assert_eq!(inflight.status, OutboxEntryStatus::RetryScheduled);
    assert_eq!(inflight.in_flight_socket_generation, None);
    assert_eq!(
        inflight.wait_reason,
        Some(OutboxWaitReason::DeliveryUncertain)
    );

    // Ephemeral edit reservation is cleared so FIFO never wedges after restart.
    assert!(!restored.get_entry("e-editing").unwrap().is_editing);

    // Fresh process socket generation 1 succeeds even though previous process was on generation 5!
    let redispatched = restored
        .take_ready_for_dispatch("env-1", 1, 2_000, 4)
        .unwrap();
    assert_eq!(redispatched.len(), 2);

    // Acked dedup, retired fence, and tombstone floor all survived restoration.
    assert!(matches!(
        restored
            .enqueue(
                req(
                    "e-ack-2",
                    "req-ack",
                    "env-1",
                    "thr-1",
                    OutboxEntryKind::ThreadMessage,
                    "dup",
                ),
                2_010,
            )
            .unwrap(),
        OutboxEnqueueOutcome::DuplicateIgnored {
            status: OutboxEntryStatus::Delivered,
            ..
        }
    ));
    assert!(matches!(
        restored.enqueue(
            req(
                "e-ret-2",
                "req-ret",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "reuse",
            ),
            2_020,
        ),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::Conflict { .. }
        ))
    ));
    let mut tomb = req(
        "e-tomb",
        "req-tomb",
        "env-1",
        "thr-1",
        OutboxEntryKind::OfflineApproval,
        "approve",
    );
    tomb.tombstone_epoch = Some(7);
    assert!(matches!(
        restored.enqueue(tomb, 2_030),
        Err(OutboxDeliveryError::TombstoneRejected { .. })
    ));
}

#[test]
fn snapshot_rejects_unknown_schema_and_inconsistent_attachments() {
    let mut engine = OutboxDeliveryEngine::default();
    let path_a = "file:///documents/t3-composer-attachments/a.png".to_owned();
    engine
        .enqueue(
            OutboxEnqueueRequest {
                entry_id: "e1".into(),
                client_request_id: "req-1".into(),
                environment_id: "env-1".into(),
                scope_id: "thr-1".into(),
                kind: OutboxEntryKind::ThreadMessage,
                payload_json: r#"{"text":"hi"}"#.into(),
                attachment_paths: vec![path_a.clone()],
                tombstone_epoch: None,
            },
            1_000,
        )
        .unwrap();

    let mut bad_schema = engine.to_snapshot();
    bad_schema.schema_version = 99;
    assert!(matches!(
        OutboxDeliveryEngine::from_snapshot(bad_schema, RetryPolicy::default()),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::InvalidInput { .. }
        ))
    ));

    let mut bad_att = engine.to_snapshot();
    bad_att.entries[0]
        .failed_attachment_paths
        .push(path_a.clone());
    bad_att.entries[0]
        .uploaded_attachments
        .push(OutboxUploadedAttachment {
            local_path: path_a,
            remote_attachment_id: "srv-1".into(),
            uploaded_at_ms: 1_010,
        });
    assert!(matches!(
        OutboxDeliveryEngine::from_snapshot(bad_att, RetryPolicy::default()),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::InvalidInput { .. }
        ))
    ));
}

#[test]
fn rebase_attachment_paths_updates_registered_failed_and_uploaded_paths() {
    let mut engine = OutboxDeliveryEngine::default();
    let old_a = "file:///var/mobile/Containers/Data/Application/11111111-1111-4111-8111-111111111111/Documents/t3-composer-attachments/22222222-2222-4222-8222-222222222222-a.png".to_owned();
    let old_b = "file:///var/mobile/Containers/Data/Application/11111111-1111-4111-8111-111111111111/Documents/t3-composer-attachments/33333333-3333-4333-8333-333333333333-b.png".to_owned();
    let new_docs = "file:///var/mobile/Containers/Data/Application/99999999-9999-4999-8999-999999999999/Documents";

    engine
        .enqueue(
            OutboxEnqueueRequest {
                entry_id: "e-ios".into(),
                client_request_id: "req-ios".into(),
                environment_id: "env-1".into(),
                scope_id: "thr-1".into(),
                kind: OutboxEntryKind::ThreadMessage,
                payload_json: r#"{"text":"ios"}"#.into(),
                attachment_paths: vec![old_a.clone(), old_b.clone()],
                tombstone_epoch: None,
            },
            1_000,
        )
        .unwrap();
    engine
        .record_attachment_upload_failure(
            "req-ios",
            None,
            vec![old_b],
            vec![OutboxUploadedAttachment {
                local_path: old_a,
                remote_attachment_id: "srv-a".into(),
                uploaded_at_ms: 1_050,
            }],
            "offline".into(),
            true,
            1_100,
        )
        .unwrap();

    let updated = engine.rebase_attachment_paths(new_docs, 2_000).unwrap();
    assert_eq!(updated, 1);
    let entry = engine.get_entry("e-ios").unwrap();
    assert!(
        entry
            .attachment_paths
            .iter()
            .all(|p| p.contains("99999999-9999-4999-8999-999999999999"))
    );
    assert!(entry.failed_attachment_paths[0].contains("99999999-9999-4999-8999-999999999999"));
    assert!(
        entry.uploaded_attachments[0]
            .local_path
            .contains("99999999-9999-4999-8999-999999999999")
    );
}

#[test]
fn partial_upload_failure_unions_remaining_failed_attachments_and_blocks_editing_entries() {
    let mut engine = OutboxDeliveryEngine::default();
    let path_a = "file:///documents/t3-composer-attachments/a.png".to_owned();
    let path_b = "file:///documents/t3-composer-attachments/b.pdf".to_owned();
    let path_c = "file:///documents/t3-composer-attachments/c.txt".to_owned();

    // P1-2: pre-dispatch upload failure MUST reject entries reserved for editing without mutation.
    engine
        .enqueue(
            OutboxEnqueueRequest {
                entry_id: "e-editing".into(),
                client_request_id: "req-editing".into(),
                environment_id: "env-1".into(),
                scope_id: "thr-edit".into(),
                kind: OutboxEntryKind::ThreadMessage,
                payload_json: r#"{"text":"editing"}"#.into(),
                attachment_paths: vec![path_a.clone()],
                tombstone_epoch: None,
            },
            1_000,
        )
        .unwrap();
    engine
        .begin_editing_entry("e-editing", "env-1", "thr-edit", 1_010)
        .unwrap();
    assert!(matches!(
        engine.record_attachment_upload_failure(
            "req-editing",
            None,
            vec![path_a.clone()],
            vec![],
            "offline".into(),
            false,
            1_020,
        ),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::Conflict { .. }
        ))
    ));
    let untouched = engine.get_entry("e-editing").unwrap();
    assert_eq!(untouched.status, OutboxEntryStatus::Queued);
    assert!(untouched.is_editing);
    assert!(untouched.failed_attachment_paths.is_empty());

    // P1-3: 3-attachment partial failure preserves previously-failed path `c` when retry fails fast on `b`.
    engine
        .enqueue(
            OutboxEnqueueRequest {
                entry_id: "e-3att".into(),
                client_request_id: "req-3att".into(),
                environment_id: "env-1".into(),
                scope_id: "thr-3".into(),
                kind: OutboxEntryKind::ThreadMessage,
                payload_json: r#"{"text":"three files"}"#.into(),
                attachment_paths: vec![path_a.clone(), path_b.clone(), path_c.clone()],
                tombstone_epoch: None,
            },
            1_100,
        )
        .unwrap();

    // Attempt 1: a succeeds, b & c fail.
    let f1 = engine
        .record_attachment_upload_failure(
            "req-3att",
            None,
            vec![path_b.clone(), path_c.clone()],
            vec![OutboxUploadedAttachment {
                local_path: path_a.clone(),
                remote_attachment_id: "srv-a".into(),
                uploaded_at_ms: 1_110,
            }],
            "timeout".into(),
            false,
            1_120,
        )
        .unwrap();
    assert_eq!(
        f1.failed_attachment_paths,
        vec![path_b.clone(), path_c.clone()]
    );

    // Attempt 2: fails fast on b alone -> c MUST remain in failed_attachment_paths!
    let f2 = engine
        .record_attachment_upload_failure(
            "req-3att",
            None,
            vec![path_b.clone()],
            vec![],
            "b failed fast".into(),
            false,
            1_200,
        )
        .unwrap();
    assert_eq!(
        f2.failed_attachment_paths,
        vec![path_b.clone(), path_c.clone()]
    );

    // Uploading b removes b only; wait_reason stays UploadRetryScheduled because c is still failed.
    let after_b = engine
        .record_attachment_upload_succeeded(
            "e-3att",
            vec![OutboxUploadedAttachment {
                local_path: path_b,
                remote_attachment_id: "srv-b".into(),
                uploaded_at_ms: 1_250,
            }],
            1_250,
        )
        .unwrap();
    assert_eq!(after_b.failed_attachment_paths, vec![path_c.clone()]);
    assert_eq!(
        after_b.wait_reason,
        Some(OutboxWaitReason::UploadRetryScheduled)
    );

    // Uploading c clears failed_attachment_paths AND wait_reason.
    let after_c = engine
        .record_attachment_upload_succeeded(
            "e-3att",
            vec![OutboxUploadedAttachment {
                local_path: path_c,
                remote_attachment_id: "srv-c".into(),
                uploaded_at_ms: 1_260,
            }],
            1_260,
        )
        .unwrap();
    assert!(after_c.failed_attachment_paths.is_empty());
    assert_eq!(after_c.wait_reason, None);
}
