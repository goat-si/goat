use crate::contracts::CoreContractError;
use crate::outbox_delivery::{
    OutboxDeliveryEngine, OutboxDeliveryError, OutboxEnqueueOutcome, OutboxEnqueueRequest,
    OutboxEntryKind, OutboxEntryStatus, RetryPolicy,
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
