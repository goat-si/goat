//! A new socket that takes over from an attached one costs a message no attempt.

use super::*;

const ENV: &str = "env-1";

fn engine_with(id: &str, kind: OutboxEntryKind) -> OutboxDeliveryEngine {
    let mut engine = OutboxDeliveryEngine::default();
    engine
        .enqueue(
            OutboxEnqueueRequest {
                entry_id: id.into(),
                client_request_id: format!("req-{id}"),
                environment_id: ENV.into(),
                scope_id: "thr-1".into(),
                kind,
                payload_json: "{\"text\":\"hi\"}".into(),
                attachment_paths: Vec::new(),
                tombstone_epoch: Some(5),
            },
            1_000,
        )
        .expect("enqueue");
    engine
}

fn dispatch(engine: &mut OutboxDeliveryEngine, generation: u64) -> Vec<OutboxEntry> {
    engine
        .take_ready_for_dispatch(ENV, generation, 1_000 + generation, 10)
        .expect("dispatch")
}

#[test]
fn six_clean_swaps_leave_the_attempts_alone_and_the_message_is_delivered() {
    let mut engine = engine_with("e1", OutboxEntryKind::ThreadMessage);
    for generation in 1..=6 {
        let sent = dispatch(&mut engine, generation);
        assert_eq!(sent.len(), 1, "socket {generation} sends it");
        assert_eq!(sent[0].client_request_id, "req-e1", "the same request");
        assert_eq!(
            (sent[0].attempt_count, sent[0].lifetime_attempts),
            (1, generation as u32)
        );
        let swapped = engine
            .on_socket_swapped(ENV, generation + 1, 1_000 + generation)
            .expect("swap");
        assert_eq!(swapped.len(), 1);
        assert_eq!(swapped[0].status, OutboxEntryStatus::RetryScheduled);
        assert_eq!(swapped[0].attempt_count, 0);
        assert_eq!(
            swapped[0].uncertain_cause,
            Some(OutboxUncertainCause::ConnectionReplaced),
            "nobody knows whether it arrived"
        );
    }
    // The answer to an earlier send still counts, although the attempts are back at zero.
    engine
        .ack_delivered("req-e1", 9_000)
        .expect("a late answer")
        .expect("entry");
    assert!(dispatch(&mut engine, 8).is_empty());
}

#[test]
fn a_swap_during_the_last_attempt_is_not_final_but_a_lost_connection_is() {
    for swapped in [true, false] {
        let mut engine = engine_with("e1", OutboxEntryKind::ThreadMessage);
        for generation in 1..=4 {
            dispatch(&mut engine, generation);
            engine
                .on_socket_reconnected(ENV, generation + 1, 1_000 + generation)
                .expect("reconnect");
        }
        assert_eq!(dispatch(&mut engine, 5)[0].attempt_count, 5);
        let after = if swapped {
            engine.on_socket_swapped(ENV, 6, 2_000)
        } else {
            engine.on_socket_reconnected(ENV, 6, 2_000)
        }
        .expect("next socket");
        let expected = if swapped {
            (OutboxEntryStatus::RetryScheduled, 4)
        } else {
            (OutboxEntryStatus::FailedPermanent, 5)
        };
        assert_eq!((after[0].status, after[0].attempt_count), expected);
    }
}

#[test]
fn a_message_that_breaks_every_socket_ends_after_twice_the_attempts() {
    let mut engine = engine_with("e1", OutboxEntryKind::ThreadMessage);
    let mut sends = 0;
    for generation in 1..=40 {
        if dispatch(&mut engine, generation).is_empty() {
            break;
        }
        sends += 1;
        engine
            .on_socket_swapped(ENV, generation + 1, 1_000 + generation)
            .expect("swap");
    }
    // Nine sends give their attempt back. The tenth is the first that counts, and four more follow.
    assert_eq!(sends, 14);
}

#[test]
fn a_held_message_stays_held_and_an_older_socket_changes_nothing() {
    let mut engine = engine_with("e1", OutboxEntryKind::ThreadMessage);
    engine.set_hold_uncertain_messages(true);
    dispatch(&mut engine, 3);
    assert!(
        engine.on_socket_swapped(ENV, 2, 2_000).is_err(),
        "an older socket"
    );
    engine.on_socket_swapped(ENV, 4, 2_000).expect("swap");
    assert!(dispatch(&mut engine, 4).is_empty(), "the person decides");
    assert_eq!(engine.list_uncertain(Some(ENV), None).len(), 1);
}
