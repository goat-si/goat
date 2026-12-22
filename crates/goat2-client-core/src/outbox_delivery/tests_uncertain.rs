//! Uncertain sends: typed causes and Check, Resend, Discard (TS-12).

use super::*;

const ENV: &str = "env-1";

fn enqueue(engine: &mut OutboxDeliveryEngine, id: &str, scope: &str, kind: OutboxEntryKind) {
    engine
        .enqueue(
            OutboxEnqueueRequest {
                entry_id: id.into(),
                client_request_id: format!("req-{id}"),
                environment_id: ENV.into(),
                scope_id: scope.into(),
                kind,
                payload_json: "{\"text\":\"hi\"}".into(),
                attachment_paths: Vec::new(),
                tombstone_epoch: Some(5),
            },
            1_000,
        )
        .expect("enqueue");
}

fn dispatch(engine: &mut OutboxDeliveryEngine, generation: u64, now_ms: u64) -> Vec<String> {
    engine
        .take_ready_for_dispatch(ENV, generation, now_ms, 10)
        .expect("dispatch")
        .into_iter()
        .map(|entry| entry.entry_id)
        .collect()
}

/// e1 left on socket 1 and the connection dropped. e2 waits behind it in the same thread.
fn uncertain(hold: bool) -> OutboxDeliveryEngine {
    let mut engine = OutboxDeliveryEngine::default();
    engine.set_hold_uncertain_messages(hold);
    enqueue(&mut engine, "e1", "thr-1", OutboxEntryKind::ThreadMessage);
    enqueue(&mut engine, "e2", "thr-1", OutboxEntryKind::ThreadMessage);
    assert_eq!(dispatch(&mut engine, 1, 2_000), ["e1"]);
    engine
        .on_socket_disconnected(ENV, 1, 3_000)
        .expect("disconnect");
    engine
}

fn cause(engine: &OutboxDeliveryEngine) -> OutboxUncertainCause {
    engine.list_uncertain(Some(ENV), Some("thr-1"))[0].cause
}

#[test]
fn every_lost_answer_has_a_typed_cause_and_no_raw_text() {
    type Lose = fn(&mut OutboxDeliveryEngine);
    let cases: [(OutboxUncertainCause, Lose); 6] = [
        (OutboxUncertainCause::ConnectionLost, |e| {
            e.on_socket_disconnected(ENV, 1, 3_000).expect("lost");
        }),
        (OutboxUncertainCause::ConnectionReplaced, |e| {
            e.on_socket_reconnected(ENV, 2, 3_000).expect("replaced");
        }),
        (OutboxUncertainCause::TimedOut, |e| {
            // Another thread's dispatch reaps the expired send; the hold keeps it visible.
            e.take_ready_for_dispatch(ENV, 1, 2_000 + DEFAULT_IN_FLIGHT_TIMEOUT_MS, 10)
                .expect("reap");
        }),
        (OutboxUncertainCause::Cancelled, |e| {
            e.requeue_cancelled_in_flight("req-e1", 1, 3_000)
                .expect("cancelled");
        }),
        (OutboxUncertainCause::ResultUnknown, |e| {
            let raw = "Environment disconnected before delivery ack".to_owned();
            e.record_transient_failure("req-e1", 1, raw, 3_000)
                .expect("unknown");
        }),
        (OutboxUncertainCause::AppRestarted, |e| {
            let (restored, _) =
                OutboxDeliveryEngine::from_snapshot(e.to_snapshot(), e.policy()).expect("restore");
            *e = restored;
        }),
    ];
    for (expected, lose) in cases {
        let mut engine = OutboxDeliveryEngine::default();
        engine.set_hold_uncertain_messages(true);
        enqueue(&mut engine, "e1", "thr-1", OutboxEntryKind::ThreadMessage);
        assert_eq!(dispatch(&mut engine, 1, 2_000), ["e1"]);
        lose(&mut engine);
        assert_eq!(cause(&engine), expected);
        let entry = engine.get_entry("e1").expect("entry");
        assert_eq!(entry.wait_reason, Some(OutboxWaitReason::DeliveryUncertain));
        assert_eq!(entry.last_error.as_deref(), Some(DELIVERY_UNCERTAIN_ERROR));
    }
}

#[test]
fn an_exhausted_uncertain_send_keeps_its_cause_and_its_actions() {
    let policy = RetryPolicy {
        max_attempts: 1,
        ..RetryPolicy::default()
    };
    let mut engine = OutboxDeliveryEngine::new(policy);
    enqueue(&mut engine, "e1", "thr-1", OutboxEntryKind::ThreadMessage);
    dispatch(&mut engine, 1, 2_000);
    engine
        .on_socket_disconnected(ENV, 1, 3_000)
        .expect("disconnect");
    let entry = engine.get_entry("e1").expect("entry");
    assert_eq!(entry.status, OutboxEntryStatus::FailedPermanent);
    assert_eq!(entry.last_error.as_deref(), Some(DELIVERY_UNCERTAIN_ERROR));
    assert!(engine.list_uncertain(None, None)[0].waits_for_person);
    let resent = engine.resend_uncertain("e1", 4_000).expect("resend");
    assert_eq!(resent.status, OutboxEntryStatus::Queued);
}

#[test]
fn without_the_hold_an_uncertain_send_goes_again_by_itself() {
    let mut engine = uncertain(false);
    assert!(!engine.list_uncertain(None, None)[0].waits_for_person);
    assert_eq!(engine.next_retry_deadline_ms(Some(ENV)), Some(3_000));
    assert_eq!(dispatch(&mut engine, 2, 4_000), ["e1"]);
    assert!(engine.list_uncertain(None, None).is_empty());
}

#[test]
fn with_the_hold_only_resend_sends_the_message_again_and_the_thread_waits() {
    let mut engine = uncertain(true);
    enqueue(&mut engine, "e3", "thr-2", OutboxEntryKind::ThreadMessage);
    assert!(engine.list_uncertain(None, None)[0].waits_for_person);
    assert_eq!(engine.next_retry_deadline_ms(Some(ENV)), None);
    assert_eq!(dispatch(&mut engine, 2, 900_000), ["e3"]);

    let resent = engine.resend_uncertain("e1", 900_100).expect("resend");
    assert_eq!(resent.client_request_id, "req-e1");
    assert_eq!((resent.attempt_count, resent.lifetime_attempts), (0, 1));
    assert_eq!((resent.wait_reason, resent.last_error), (None, None));
    assert_eq!(dispatch(&mut engine, 2, 900_200), ["e1"]);
    assert!(engine.resend_uncertain("e1", 900_300).is_err());
}

#[test]
fn the_hold_leaves_approvals_and_triage_alone() {
    for kind in [
        OutboxEntryKind::OfflineApproval,
        OutboxEntryKind::TriageAction,
    ] {
        let mut engine = OutboxDeliveryEngine::default();
        engine.set_hold_uncertain_messages(true);
        enqueue(&mut engine, "a1", "thr-1", kind);
        dispatch(&mut engine, 1, 2_000);
        engine
            .on_socket_disconnected(ENV, 1, 3_000)
            .expect("disconnect");
        assert_eq!(dispatch(&mut engine, 2, 4_000), ["a1"], "{kind:?}");
    }
}

#[test]
fn a_running_check_blocks_the_send_and_a_confirmed_one_removes_it() {
    let mut engine = uncertain(false);
    let begun = engine.begin_uncertain_check("e1", 3_100).expect("begin");
    assert!(begun.is_checking);
    assert_eq!(dispatch(&mut engine, 2, 4_000), Vec::<String>::new());

    let outcome = engine
        .finish_uncertain_check("e1", "req-e1", true, 4_100)
        .expect("finish");
    assert_eq!(outcome, OutboxUncertainCheckOutcome::Confirmed);
    assert!(engine.get_entry("e1").is_none());
    assert_eq!(
        engine.lookup_idempotent_status("req-e1"),
        Some(("e1".into(), OutboxEntryStatus::Delivered))
    );
    assert_eq!(dispatch(&mut engine, 2, 4_200), ["e2"]);
}

#[test]
fn an_unconfirmed_check_changes_nothing_but_the_busy_state() {
    let mut engine = uncertain(true);
    engine.begin_uncertain_check("e1", 3_100).expect("begin");
    let outcome = engine
        .finish_uncertain_check("e1", "req-e1", false, 4_100)
        .expect("finish");
    let OutboxUncertainCheckOutcome::StillUncertain { delivery } = outcome else {
        panic!("expected still uncertain, got {outcome:?}");
    };
    assert!(!delivery.is_checking);
    assert_eq!(delivery.cause, OutboxUncertainCause::ConnectionLost);
    assert_eq!(dispatch(&mut engine, 2, 900_000), Vec::<String>::new());
}

#[test]
fn a_check_that_lost_its_entry_never_touches_another_one() {
    // The answer arrived during the check.
    let mut engine = uncertain(true);
    engine.begin_uncertain_check("e1", 3_100).expect("begin");
    engine.ack_delivered("req-e1", 3_200).expect("late ack");
    assert_eq!(
        engine.finish_uncertain_check("e1", "req-e1", false, 3_300),
        Ok(OutboxUncertainCheckOutcome::Confirmed)
    );
    // The person discarded it during the check, or picked Resend.
    for discard in [true, false] {
        let mut engine = uncertain(true);
        engine.begin_uncertain_check("e1", 3_100).expect("begin");
        if discard {
            engine.discard_uncertain("e1", 3_200).expect("discard");
        } else {
            engine.resend_uncertain("e1", 3_200).expect("resend");
        }
        assert_eq!(
            engine.finish_uncertain_check("e1", "req-e1", false, 3_300),
            Ok(OutboxUncertainCheckOutcome::NoLongerUncertain)
        );
    }
    // Another request id under the same entry.
    let mut engine = uncertain(true);
    assert_eq!(
        engine.finish_uncertain_check("e1", "req-other", true, 3_300),
        Ok(OutboxUncertainCheckOutcome::NoLongerUncertain)
    );
    assert!(engine.get_entry("e1").is_some());
}

#[test]
fn discard_drops_the_message_and_absorbs_a_late_answer() {
    let mut engine = uncertain(true);
    assert_eq!(
        engine
            .discard_uncertain("e1", 3_100)
            .expect("discard")
            .entry_id,
        "e1"
    );
    assert_eq!(engine.ack_delivered("req-e1", 3_200), Ok(None));
    assert_eq!(dispatch(&mut engine, 2, 4_000), ["e2"]);
}

#[test]
fn the_actions_need_an_uncertain_entry() {
    let mut engine = OutboxDeliveryEngine::default();
    enqueue(&mut engine, "e1", "thr-1", OutboxEntryKind::ThreadMessage);
    assert!(engine.begin_uncertain_check("e1", 2_000).is_err());
    assert!(engine.resend_uncertain("e1", 2_000).is_err());
    assert!(engine.discard_uncertain("e1", 2_000).is_err());
    assert!(matches!(
        engine.resend_uncertain("nope", 2_000),
        Err(OutboxDeliveryError::EntryNotFound { .. })
    ));
    // A client can call a message uncertain that never left. The host cannot have it.
    engine
        .set_wait_reason("e1", Some(OutboxWaitReason::DeliveryUncertain), 2_100)
        .expect("reason");
    assert!(engine.begin_uncertain_check("e1", 2_200).is_err());
    engine.set_wait_reason("e1", None, 2_300).expect("clear");
    assert_eq!(engine.get_entry("e1").expect("entry").last_error, None);
}

#[test]
fn a_restart_ends_a_check_and_reads_older_uncertain_entries() {
    let mut engine = uncertain(true);
    engine.begin_uncertain_check("e1", 3_100).expect("begin");
    let mut stored = serde_json::to_value(engine.to_snapshot()).expect("json");
    let entry = stored["entries"][0].as_object_mut().expect("entry");
    assert_eq!(entry["uncertainCause"], "connection_lost");
    // As an older build wrote it.
    entry.remove("uncertainCause");
    entry.insert(
        "lastError".into(),
        "socket disconnected before delivery ack".into(),
    );
    let snapshot = serde_json::from_value(stored).expect("snapshot");
    let (engine, report) =
        OutboxDeliveryEngine::from_snapshot(snapshot, RetryPolicy::default()).expect("restore");
    assert!(report.mutated_on_restore);
    let view = &engine.list_uncertain(None, None)[0];
    assert_eq!(view.cause, OutboxUncertainCause::ResultUnknown);
    assert!(!view.is_checking && !view.waits_for_person);
    let entry = engine.get_entry("e1").expect("entry");
    assert_eq!(entry.last_error.as_deref(), Some(DELIVERY_UNCERTAIN_ERROR));
}

#[test]
fn no_other_reason_releases_a_held_or_checked_message() {
    let path = "/tmp/a.png".to_owned();
    for hold in [true, false] {
        let mut engine = OutboxDeliveryEngine::default();
        engine.set_hold_uncertain_messages(hold);
        enqueue(&mut engine, "e1", "thr-1", OutboxEntryKind::ThreadMessage);
        engine
            .edit_before_send("e1", "{\"text\":\"hi\"}".into(), vec![path.clone()], 1_100)
            .expect("attach");
        dispatch(&mut engine, 1, 2_000);
        engine
            .on_socket_disconnected(ENV, 1, 3_000)
            .expect("disconnect");
        if !hold {
            engine.begin_uncertain_check("e1", 3_100).expect("begin");
        }
        for reason in [Some(OutboxWaitReason::Offline), None] {
            engine
                .set_wait_reason("e1", reason, 3_200)
                .expect("set reason");
        }
        engine
            .record_attachment_upload_failure(
                "req-e1",
                None,
                vec![path.clone()],
                Vec::new(),
                "upload failed".into(),
                false,
                3_300,
            )
            .expect("late upload failure");
        assert_eq!(cause(&engine), OutboxUncertainCause::ConnectionLost);
        assert_eq!(dispatch(&mut engine, 2, 900_000), Vec::<String>::new());
    }
    // Without a hold or a check the app may still set its own reason.
    let mut engine = uncertain(false);
    let entry = engine
        .set_wait_reason("e1", Some(OutboxWaitReason::Offline), 3_200)
        .expect("set reason");
    assert_eq!(entry.wait_reason, Some(OutboxWaitReason::Offline));
}
