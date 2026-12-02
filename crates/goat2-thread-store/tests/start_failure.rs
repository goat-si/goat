//! A run the engine could not start (start failure or a declined start): the host opens
//! resend:<runId> right before run.finished {failed}, and the fold holds the run's still-queued
//! inputs behind it, so the card shows needs_you instead of "queued" forever, and it survives a
//! restart. Logs without that request replay as before.

mod common;

use common::*;
use goat2_thread_store::StoreError;
use goat2_thread_store::contract::*;

const SUMMARY: &str = "The engine could not start. Retry or drop?";

fn start_failed_resend(run: &str) -> LogEvent {
    LogEvent::RequestOpened(RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id: RequestId::new(format!("resend:{run}")),
        run_id: Some(RunId::new(run)),
        item_id: None,
        kind: RequestKind::Resend,
        summary: SUMMARY.into(),
        options: None,
        recommended: None,
        context: None,
        item: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    })
}

fn queued(fold: &Fold) -> Vec<&str> {
    fold.queued_inputs
        .iter()
        .map(|q| q.input_id.as_str())
        .collect()
}

fn held(fold: &Fold) -> Vec<&str> {
    fold.held_inputs
        .iter()
        .flat_map(|h| h.inputs.iter().map(|q| q.input_id.as_str()))
        .collect()
}

#[test]
fn a_run_the_engine_could_not_start_holds_its_inputs_for_resend_or_drop() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("s", "/w"))
            .unwrap();
        let out = store
            .append(
                &t,
                vec![
                    input("i1", "first"),
                    input("i2", "later"),
                    started("r1", &["i1"]),
                    start_failed_resend("r1"),
                    finished("r1", RunOutcome::Failed),
                ],
            )
            .unwrap();
        assert_eq!(held(&out.fold), vec!["i1"]);
        assert_eq!(queued(&out.fold), vec!["i2"]);
        assert_eq!(out.card.status, ThreadStatus::NeedsYou);
        let needs = out.card.needs_you.unwrap();
        assert_eq!(needs.kind, RequestKind::Resend);
        assert_eq!(needs.summary, SUMMARY, "the host's summary is kept");
        // Not a question for a person in the openAsks sense (lane C definition).
        assert_eq!(out.card.open_asks, 0);
    }
    // Survives a restart, and replay agrees.
    let (store, report) = open(dir.path());
    assert!(report.settled.is_empty());
    let fold = store.fold(&t).unwrap().unwrap();
    assert_eq!(held(&fold), vec!["i1"]);
    assert_eq!(replay(dir.path(), "t").1, fold);
    // Resend puts it back at the front of the queue so the host retries the start.
    let out = store
        .append(&t, vec![resolved("resend:r1", RequestOutcome::Resend)])
        .unwrap();
    assert_eq!(queued(&out.fold), vec!["i1", "i2"]);
    assert!(held(&out.fold).is_empty());
    assert_eq!(out.card.status, ThreadStatus::Queued);
}

#[test]
fn dropping_the_hold_discards_the_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    store
        .append(
            &t,
            vec![
                input("i1", "first"),
                started("r1", &["i1"]),
                start_failed_resend("r1"),
                finished("r1", RunOutcome::Failed),
            ],
        )
        .unwrap();
    let out = store
        .append(&t, vec![resolved("resend:r1", RequestOutcome::Dropped)])
        .unwrap();
    assert!(queued(&out.fold).is_empty());
    assert!(held(&out.fold).is_empty());
    assert_ne!(out.card.status, ThreadStatus::NeedsYou);
}

#[test]
fn a_failed_run_without_the_request_replays_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    let out = store
        .append(
            &t,
            vec![
                input("i1", "first"),
                started("r1", &["i1"]),
                finished("r1", RunOutcome::Failed),
            ],
        )
        .unwrap();
    assert_eq!(queued(&out.fold), vec!["i1"]);
    assert!(held(&out.fold).is_empty());
    assert!(out.fold.open_requests.is_empty());
}

#[test]
fn a_run_that_reached_the_engine_keeps_its_inputs_delivered_even_with_a_resend_request() {
    // The host's unknown-steer path opens resend:<runId> mid-run; the turn's own inputs had
    // already reached the engine and must not come back.
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    let out = store
        .append(
            &t,
            vec![
                input("i1", "first"),
                started("r1", &["i1"]),
                accepted("r1"),
                start_failed_resend("r1"),
                finished("r1", RunOutcome::Failed),
            ],
        )
        .unwrap();
    assert!(queued(&out.fold).is_empty());
    assert!(held(&out.fold).is_empty());
}

#[test]
fn a_resend_request_must_name_the_active_run_under_its_id() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    // No active run.
    let out = store.append(&t, vec![start_failed_resend("r1")]);
    assert!(matches!(out, Err(StoreError::InvalidEvent(_))), "{out:?}");
    store
        .append(&t, vec![input("i1", "x"), started("r1", &["i1"])])
        .unwrap();
    // Another run's id.
    let out = store.append(&t, vec![start_failed_resend("r0")]);
    assert!(matches!(out, Err(StoreError::InvalidEvent(_))), "{out:?}");
    // The right run under a different request id.
    let out = store.append(&t, vec![request("other", Some("r1"), RequestKind::Resend)]);
    assert!(matches!(out, Err(StoreError::InvalidEvent(_))), "{out:?}");
    store.append(&t, vec![start_failed_resend("r1")]).unwrap();
    // The host repeats the store's own unknown-run request right after run.finished {unknown}: a
    // no-op, accepted.
    store
        .append(
            &t,
            vec![
                finished("r1", RunOutcome::KnownUnknown),
                start_failed_resend("r1"),
            ],
        )
        .unwrap();
    // A finished run without an open resend request cannot get one afterwards.
    store
        .append(
            &t,
            vec![
                input("i2", "y"),
                started("r2", &["i2"]),
                finished("r2", RunOutcome::Completed),
            ],
        )
        .unwrap();
    let out = store.append(&t, vec![start_failed_resend("r2")]);
    assert!(matches!(out, Err(StoreError::InvalidEvent(_))), "{out:?}");
}

#[test]
fn a_declined_start_holds_its_inputs_and_drop_empties_the_queue() {
    // Host contract for a declined start: the request and run.finished {failed}, no per-input
    // declined deliveries. Either order of declined lines plus the request is refused, so no log
    // can end with an empty hold while the inputs stay queued (review 20).
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    store
        .append(
            &t,
            vec![
                input("i1", "first"),
                input("i2", "second"),
                started("r1", &["i1", "i2"]),
            ],
        )
        .unwrap();
    // Declined lines first, then the request: nothing left to hold.
    let out = store.append(
        &t,
        vec![
            delivered("i1", "r1", DeliveredAs::Turn, DeliveryOutcome::Declined),
            delivered("i2", "r1", DeliveredAs::Turn, DeliveryOutcome::Declined),
            start_failed_resend("r1"),
            finished("r1", RunOutcome::Failed),
        ],
    );
    assert!(matches!(out, Err(StoreError::InvalidEvent(_))), "{out:?}");
    // The request first, then declined lines: refused too.
    let out = store.append(
        &t,
        vec![
            start_failed_resend("r1"),
            delivered("i1", "r1", DeliveredAs::Turn, DeliveryOutcome::Declined),
            finished("r1", RunOutcome::Failed),
        ],
    );
    assert!(matches!(out, Err(StoreError::InvalidEvent(_))), "{out:?}");
    // The contract: request, then run.finished {failed}.
    let out = store
        .append(
            &t,
            vec![
                start_failed_resend("r1"),
                finished("r1", RunOutcome::Failed),
            ],
        )
        .unwrap();
    assert_eq!(held(&out.fold), vec!["i1", "i2"]);
    assert!(queued(&out.fold).is_empty());
    let out = store
        .append(&t, vec![resolved("resend:r1", RequestOutcome::Dropped)])
        .unwrap();
    assert!(
        queued(&out.fold).is_empty(),
        "drop must not leave the inputs queued"
    );
    assert!(held(&out.fold).is_empty());
    assert_eq!(replay(dir.path(), "t").1, out.fold);
}

#[test]
fn a_start_failure_with_a_pending_steer_holds_both_behind_one_request() {
    // Review 22: the host's start-failure request and a steer still in its send window end in one
    // resend:<runId> hold with both inputs.
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    let out = store
        .append(
            &t,
            vec![
                input("i1", "first"),
                input_mode("i2", "steer", InputMode::Steer),
                started("r1", &["i1"]),
                LogEvent::InputSteering(InputSteering {
                    input_id: InputId::new("i2"),
                    run_id: RunId::new("r1"),
                }),
                start_failed_resend("r1"),
                finished("r1", RunOutcome::Failed),
            ],
        )
        .unwrap();
    assert_eq!(held(&out.fold), vec!["i1", "i2"]);
    assert!(queued(&out.fold).is_empty());
    assert!(out.fold.pending_steers.is_empty());
    let resend: Vec<_> = out
        .fold
        .open_requests
        .iter()
        .filter(|r| r.kind == RequestKind::Resend)
        .collect();
    assert_eq!(resend.len(), 1);
    assert_eq!(resend[0].summary, SUMMARY);
    assert_eq!(replay(dir.path(), "t").1, out.fold);
}
