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
