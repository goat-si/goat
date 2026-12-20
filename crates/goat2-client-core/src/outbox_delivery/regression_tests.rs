use crate::contracts::CoreContractError;
use crate::outbox_delivery::{
    OutboxDeliveryEngine, OutboxDeliveryError, OutboxEnqueueRequest, OutboxEntryKind,
    OutboxEntryStatus,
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
fn tombstone_floor_cannot_be_bypassed_via_retry_replace_or_dispatch() {
    let mut engine = OutboxDeliveryEngine::default();
    let mut approval = req(
        "e-appr-10",
        "req-appr-10",
        "env-1",
        "thr-1",
        OutboxEntryKind::OfflineApproval,
        "approve",
    );
    approval.tombstone_epoch = Some(10);
    engine.enqueue(approval, 1_000).unwrap();

    // Raise floor to 10 -> fails the queued approval.
    assert_eq!(engine.set_tombstone_floor("env-1", 10, 1_100), 1);
    assert_eq!(
        engine.get_entry("e-appr-10").unwrap().status,
        OutboxEntryStatus::FailedPermanent
    );

    // Neither retry nor replace may bypass the tombstone floor.
    assert!(matches!(
        engine.retry_failed_entry("e-appr-10", 1_200),
        Err(OutboxDeliveryError::TombstoneRejected { .. })
    ));
    assert!(matches!(
        engine.replace_failed_entry(
            "e-appr-10",
            "req-appr-10-v2".into(),
            "{\"text\":\"approve2\"}".into(),
            vec![],
            1_250,
        ),
        Err(OutboxDeliveryError::TombstoneRejected { .. })
    ));
    assert!(
        engine
            .take_ready_for_dispatch("env-1", 1, 1_300, 4)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn manual_retry_preserves_lifetime_attempts_and_blocks_edit_before_send() {
    let mut engine = OutboxDeliveryEngine::default();
    engine
        .enqueue(
            req(
                "e1",
                "req-1",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "orig",
            ),
            1_000,
        )
        .unwrap();

    engine
        .take_ready_for_dispatch("env-1", 1, 1_100, 4)
        .unwrap();
    engine
        .record_permanent_failure("req-1", 1, "server err".into(), 1_200)
        .unwrap();
    let retried = engine.retry_failed_entry("e1", 1_300).unwrap();
    assert_eq!(retried.status, OutboxEntryStatus::Queued);
    assert_eq!(retried.attempt_count, 0);
    assert_eq!(retried.lifetime_attempts, 1);

    // Editing under original already-attempted request ID MUST be rejected.
    assert!(matches!(
        engine.edit_before_send("e1", "{\"text\":\"mutated\"}".into(), vec![], 1_350),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::Conflict { .. }
        ))
    ));
}

#[test]
fn retired_attempted_request_ids_are_fenced_and_unsent_acks_are_rejected() {
    let mut engine = OutboxDeliveryEngine::default();
    engine
        .enqueue(
            req(
                "eA",
                "req-A",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "msg A",
            ),
            1_000,
        )
        .unwrap();
    engine
        .take_ready_for_dispatch("env-1", 1, 1_100, 4)
        .unwrap();
    engine.on_socket_reconnected("env-1", 2, 1_200).unwrap();
    engine.cancel_entry("eA", 1_250).unwrap();

    // Reusing retired attempted request ID for a new message MUST be rejected.
    assert!(matches!(
        engine.enqueue(
            req(
                "eB",
                "req-A",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "msg B",
            ),
            1_300,
        ),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::Conflict { .. }
        ))
    ));

    // Late ACK for retired A is harmlessly absorbed as Ok(None).
    assert!(engine.ack_delivered("req-A", 1_350).unwrap().is_none());

    // An unsent Queued entry MUST NOT be silently deleted by a stray ACK.
    engine
        .enqueue(
            req(
                "eC",
                "req-C",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "msg C",
            ),
            1_400,
        )
        .unwrap();
    assert!(matches!(
        engine.ack_delivered("req-C", 1_450),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::Conflict { .. }
        ))
    ));
    assert!(engine.get_entry("eC").is_some());
}

#[test]
fn editing_reservation_blocks_dispatch_and_fifo_followers_until_committed_or_cancelled() {
    let mut engine = OutboxDeliveryEngine::default();
    engine
        .enqueue(
            req(
                "e1",
                "req-1",
                "env-1",
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "v1",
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
                "thr-1",
                OutboxEntryKind::ThreadMessage,
                "second",
            ),
            1_010,
        )
        .unwrap();

    // Cross-environment or cross-scope edit reservation MUST be rejected.
    assert!(matches!(
        engine.begin_editing_entry("e1", "env-OTHER", "thr-1", 1_040),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::Conflict { .. }
        ))
    ));
    assert!(matches!(
        engine.begin_editing_entry("e1", "env-1", "thr-OTHER", 1_045),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::Conflict { .. }
        ))
    ));

    let reserved = engine
        .begin_editing_entry("e1", "env-1", "thr-1", 1_050)
        .unwrap();
    assert!(reserved.is_editing);

    // Competing reservation on already-editing entry MUST be rejected without releasing it.
    assert!(matches!(
        engine.begin_editing_entry("e1", "env-1", "thr-1", 1_060),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::Conflict { .. }
        ))
    ));
    assert!(engine.get_entry("e1").unwrap().is_editing);

    // Non-owner cancel_editing_entry or direct edit_before_send MUST be rejected.
    assert!(matches!(
        engine.cancel_editing_entry("e1", "env-1", "thr-1", "wrong-req", 1_070),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::Conflict { .. }
        ))
    ));
    assert!(matches!(
        engine.edit_before_send("e1", "{\"text\":\"bypass\"}".into(), vec![], 1_080),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::Conflict { .. }
        ))
    ));

    // While e1 is reserved for editing, NEITHER e1 NOR its FIFO follower e2 may dispatch.
    assert!(
        engine
            .take_ready_for_dispatch("env-1", 1, 1_100, 4)
            .unwrap()
            .is_empty()
    );

    // Owning commit clears reservation and unlocks dispatch with edited payload.
    assert!(matches!(
        engine.commit_edit_before_send(
            "e1",
            "env-1",
            "thr-1",
            "wrong-req",
            "{\"text\":\"v2\"}".into(),
            vec![],
            1_140,
        ),
        Err(OutboxDeliveryError::Contract(
            CoreContractError::Conflict { .. }
        ))
    ));
    let committed = engine
        .commit_edit_before_send(
            "e1",
            "env-1",
            "thr-1",
            "req-1",
            "{\"text\":\"v2\"}".into(),
            vec![],
            1_150,
        )
        .unwrap();
    assert!(!committed.is_editing);
    let dispatched = engine
        .take_ready_for_dispatch("env-1", 1, 1_200, 4)
        .unwrap();
    assert_eq!(dispatched.len(), 1);
    assert_eq!(dispatched[0].entry_id, "e1");
    assert_eq!(dispatched[0].payload_json, "{\"text\":\"v2\"}");
}

#[test]
fn take_ready_reaps_40s_in_flight_lease_and_older_gen_and_filters_retry_deadlines_by_fifo_head() {
    let mut engine = OutboxDeliveryEngine::default();
    engine
        .enqueue(
            req(
                "e1",
                "req-1",
                "env-1",
                "scope-a",
                OutboxEntryKind::ThreadMessage,
                "first",
            ),
            1_000,
        )
        .unwrap();

    // Dispatch on gen 1 at t=1_000.
    let d1 = engine
        .take_ready_for_dispatch("env-1", 1, 1_000, 4)
        .unwrap();
    assert_eq!(d1.len(), 1);
    assert_eq!(d1[0].attempt_count, 1);

    // Before 40s lease expiry (t=40_999), entry remains InFlight and is not re-dispatched.
    assert!(
        engine
            .take_ready_for_dispatch("env-1", 1, 40_999, 4)
            .unwrap()
            .is_empty()
    );

    // At t=41_000 (40s elapsed), lease reaper reconciles & re-dispatches e1 cleanly.
    let d2 = engine
        .take_ready_for_dispatch("env-1", 1, 41_000, 4)
        .unwrap();
    assert_eq!(d2.len(), 1);
    assert_eq!(d2[0].entry_id, "e1");
    assert_eq!(d2[0].attempt_count, 2);

    // Advancing directly to gen 2 inside take_ready_for_dispatch reconciles gen-1 InFlight entry.
    let d3 = engine
        .take_ready_for_dispatch("env-1", 2, 41_100, 4)
        .unwrap();
    assert_eq!(d3.len(), 1);
    assert_eq!(d3[0].entry_id, "e1");
    assert_eq!(d3[0].attempt_count, 3);
    assert_eq!(d3[0].in_flight_socket_generation, Some(2));

    // Next retry deadline must ignore non-head-of-line and is_editing entries.
    let mut fifo = OutboxDeliveryEngine::default();
    fifo.enqueue(
        req(
            "head-edit",
            "req-he",
            "env-1",
            "scope-1",
            OutboxEntryKind::ThreadMessage,
            "editing head",
        ),
        1_000,
    )
    .unwrap();
    fifo.enqueue(
        req(
            "behind-retry",
            "req-br",
            "env-1",
            "scope-1",
            OutboxEntryKind::ThreadMessage,
            "behind",
        ),
        1_010,
    )
    .unwrap();
    // Simulate head-of-line InFlight blocking behind-retry, plus another scope with a real retry.
    let mut head_in_flight = OutboxDeliveryEngine::default();
    head_in_flight
        .enqueue(
            req(
                "s1-e1",
                "req-s1-1",
                "env-1",
                "scope-1",
                OutboxEntryKind::ThreadMessage,
                "first",
            ),
            1_000,
        )
        .unwrap();
    head_in_flight
        .take_ready_for_dispatch("env-1", 1, 1_100, 4)
        .unwrap();
    head_in_flight
        .record_transient_failure("req-s1-1", 1, "temp".into(), 1_200)
        .unwrap();
    // Now s1-e1 is RetryScheduled at 2_200; enqueue s1-e0? Wait: test with a snapshot or
    // editing head on scope-2 and head-of-line RetryScheduled on scope-3.
    let mut snap = head_in_flight.to_snapshot();
    // Prepend an earlier sequence_order Queued+editing entry ahead of s1-e1 in scope-1.
    let mut blocker = snap.entries[0].clone();
    blocker.entry_id = "s1-blocker".into();
    blocker.client_request_id = "req-s1-blocker".into();
    blocker.status = OutboxEntryStatus::Queued;
    blocker.attempt_count = 0;
    blocker.lifetime_attempts = 0;
    blocker.next_retry_at_ms = None;
    blocker.sequence_order = 0;
    snap.entries.insert(0, blocker);
    let (mut restored, _) =
        OutboxDeliveryEngine::from_snapshot(snap, crate::outbox_delivery::RetryPolicy::default())
            .unwrap();
    // Reserve the head entry for editing; s1-e1 behind it is RetryScheduled at 2_200.
    restored
        .begin_editing_entry("s1-blocker", "env-1", "scope-1", 1_300)
        .unwrap();
    assert_eq!(restored.next_retry_deadline_ms(Some("env-1")), None);

    // Another scope with a head-of-line non-editing RetryScheduled entry still reports its deadline.
    restored
        .enqueue(
            req(
                "s2-e1",
                "req-s2-1",
                "env-1",
                "scope-2",
                OutboxEntryKind::ThreadMessage,
                "scope 2 msg",
            ),
            1_310,
        )
        .unwrap();
    restored
        .take_ready_for_dispatch("env-1", 1, 1_320, 4)
        .unwrap();
    restored
        .record_transient_failure("req-s2-1", 1, "temp".into(), 1_400)
        .unwrap();
    assert_eq!(restored.next_retry_deadline_ms(Some("env-1")), Some(2_400));
}

#[test]
fn on_socket_disconnected_and_requeue_cancelled_in_flight_recover_and_fence_stale_gens() {
    let mut engine = OutboxDeliveryEngine::default();
    engine
        .enqueue(
            req(
                "e1",
                "req-1",
                "env-1",
                "scope-a",
                OutboxEntryKind::ThreadMessage,
                "hello",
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
                "scope-b",
                OutboxEntryKind::ThreadMessage,
                "world",
            ),
            1_010,
        )
        .unwrap();

    let dispatched = engine
        .take_ready_for_dispatch("env-1", 1, 1_100, 4)
        .unwrap();
    assert_eq!(dispatched.len(), 2);

    // Local cancellation of e1 moves ONLY e1 back to RetryScheduled (ready at now_ms).
    let requeued = engine
        .requeue_cancelled_in_flight("req-1", 1, 1_150)
        .unwrap();
    assert_eq!(requeued.status, OutboxEntryStatus::RetryScheduled);
    assert_eq!(requeued.next_retry_at_ms, Some(1_150));
    assert_eq!(requeued.in_flight_socket_generation, None);
    assert_eq!(
        requeued.wait_reason,
        Some(crate::outbox_delivery::OutboxWaitReason::DeliveryUncertain)
    );
    assert_eq!(
        engine.get_entry("e2").unwrap().status,
        OutboxEntryStatus::InFlight
    );

    // Disconnecting gen 1 moves remaining InFlight e2 -> RetryScheduled so it can be cancelled or retried.
    let disconnected = engine.on_socket_disconnected("env-1", 1, 1_200).unwrap();
    assert_eq!(disconnected.len(), 1);
    assert_eq!(disconnected[0].entry_id, "e2");
    assert_eq!(disconnected[0].status, OutboxEntryStatus::RetryScheduled);
    assert_eq!(disconnected[0].next_retry_at_ms, Some(1_200));

    // User can now cancel e2 cleanly while offline (retiring its attempted client_request_id).
    engine.cancel_entry("e2", 1_210).unwrap();

    // Re-dispatch e1 on gen 2, then ensure stale gen-1 disconnect and gen-1 requeue are ignored.
    let d2 = engine
        .take_ready_for_dispatch("env-1", 2, 1_300, 4)
        .unwrap();
    assert_eq!(d2.len(), 1);
    assert_eq!(d2[0].entry_id, "e1");
    assert_eq!(d2[0].in_flight_socket_generation, Some(2));

    assert!(
        engine
            .on_socket_disconnected("env-1", 1, 1_310)
            .unwrap()
            .is_empty()
    );
    let stale_requeue = engine
        .requeue_cancelled_in_flight("req-1", 1, 1_320)
        .unwrap();
    assert_eq!(stale_requeue.status, OutboxEntryStatus::InFlight);
    assert_eq!(stale_requeue.in_flight_socket_generation, Some(2));
}
