//! Check, Resend and Discard across the FFI, with the stored file (TS-12).

use std::sync::Arc;

use super::*;

const ENV: &str = "env-1";

fn enqueue(handle: &ComposerOutboxHandle, id: &str) {
    handle
        .enqueue_outbox_entry(
            FfiOutboxEnqueueRequest {
                entry_id: id.into(),
                client_request_id: format!("req-{id}"),
                environment_id: ENV.into(),
                scope_id: "thr-1".into(),
                kind: FfiOutboxEntryKind::ThreadMessage,
                payload_json: "{\"text\":\"hi\"}".into(),
                attachment_paths: Vec::new(),
                tombstone_epoch: None,
            },
            1_000,
        )
        .expect("enqueue");
}

fn dispatch(handle: &ComposerOutboxHandle, generation: u64) -> Vec<String> {
    handle
        .take_ready_for_dispatch(ENV.into(), generation, 900_000, 10)
        .expect("dispatch")
        .into_iter()
        .map(|entry| entry.entry_id)
        .collect()
}

fn uncertain(handle: &ComposerOutboxHandle) -> Vec<FfiOutboxUncertainDelivery> {
    handle
        .list_uncertain_outbox_deliveries(Some(ENV.into()), None)
        .expect("list")
}

fn held() -> Arc<ComposerOutboxHandle> {
    let handle = ComposerOutboxHandle::new();
    handle
        .set_hold_uncertain_outbox_messages(true)
        .expect("hold");
    enqueue(&handle, "e1");
    enqueue(&handle, "e2");
    assert_eq!(dispatch(&handle, 1), ["e1"]);
    handle
        .on_socket_reconnected(ENV.into(), 2, 901_000)
        .expect("reconnect");
    handle
}

#[test]
fn a_held_message_waits_for_check_resend_or_discard() {
    let handle = held();
    let found = uncertain(&handle);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].cause, FfiOutboxUncertainCause::ConnectionReplaced);
    assert!(found[0].waits_for_person && !found[0].is_checking);
    assert!(dispatch(&handle, 2).is_empty());

    let begun = handle
        .begin_uncertain_outbox_check("e1".into(), 902_000)
        .expect("begin");
    assert!(begun.is_checking);
    let outcome = handle
        .finish_uncertain_outbox_check("e1".into(), "req-e1".into(), false, 902_100)
        .expect("finish");
    assert!(matches!(
        outcome,
        FfiOutboxUncertainCheckOutcome::StillUncertain { .. }
    ));

    let resent = handle
        .resend_uncertain_outbox_entry("e1".into(), 902_200)
        .expect("resend");
    assert_eq!(resent.client_request_id, "req-e1");
    assert_eq!(dispatch(&handle, 2), ["e1"]);
    assert!(uncertain(&handle).is_empty());
}

#[test]
fn a_confirmed_check_and_a_discard_let_the_next_message_go() {
    let confirmed = held();
    let outcome = confirmed
        .finish_uncertain_outbox_check("e1".into(), "req-e1".into(), true, 902_000)
        .expect("finish");
    assert_eq!(outcome, FfiOutboxUncertainCheckOutcome::Confirmed);
    assert_eq!(dispatch(&confirmed, 2), ["e2"]);

    let discarded = held();
    assert!(matches!(
        discarded.discard_uncertain_outbox_entry("e2".into(), 902_000),
        Err(FfiOutboxError::Conflict { .. })
    ));
    discarded
        .discard_uncertain_outbox_entry("e1".into(), 902_000)
        .expect("discard");
    assert_eq!(dispatch(&discarded, 2), ["e2"]);
}

#[test]
fn the_cause_survives_a_restart_and_the_check_does_not() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("composer-outbox.json");
    let open = || {
        ComposerOutboxHandle::open_persistent(path.to_string_lossy().into_owned()).expect("open")
    };
    let handle = open();
    enqueue(&handle, "e1");
    assert_eq!(dispatch(&handle, 1), ["e1"]);
    drop(handle);

    let handle = open();
    assert_eq!(
        uncertain(&handle)[0].cause,
        FfiOutboxUncertainCause::AppRestarted
    );
    handle
        .begin_uncertain_outbox_check("e1".into(), 902_000)
        .expect("begin");
    drop(handle);

    let handle = open();
    let found = uncertain(&handle);
    assert_eq!(found[0].cause, FfiOutboxUncertainCause::AppRestarted);
    assert!(!found[0].is_checking);
}
