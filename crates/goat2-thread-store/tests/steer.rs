//! A steer the engine accepted and later cancelled comes back as a followup (owner decision
//! 2026-11-29; Fold.steeredInputs, lane C d95d3ec).

mod common;

use common::*;
use goat2_thread_store::StoreError;
use goat2_thread_store::contract::*;

fn ids(queue: &[QueuedInput]) -> Vec<&str> {
    queue.iter().map(|q| q.input_id.as_str()).collect()
}

/// Thread t with run r1 running (input i1 delivered as its turn) and two queued inputs:
/// s1 (a steer) and q1 (a followup).
fn running_with_queue(dir: &std::path::Path) -> goat2_thread_store::Store {
    let (store, _) = open(dir);
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("steer", "/w"))
        .unwrap();
    store
        .append(
            &t,
            vec![
                input("i1", "first"),
                started("r1", &["i1"]),
                accepted("r1"),
                delivered("i1", "r1", DeliveredAs::Turn, DeliveryOutcome::Accepted),
                input_mode("s1", "steer this", InputMode::Steer),
                input_mode("q1", "after that", InputMode::Followup),
            ],
        )
        .unwrap();
    store
}

#[test]
fn an_accepted_steer_the_engine_cancels_goes_to_the_end_of_the_queue_as_a_followup() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let t = tid("t");
    let out = store
        .append(
            &t,
            vec![delivered(
                "s1",
                "r1",
                DeliveredAs::Steer,
                DeliveryOutcome::Accepted,
            )],
        )
        .unwrap();
    assert_eq!(ids(&out.fold.queued_inputs), vec!["q1"]);
    assert_eq!(ids(&out.fold.steered_inputs), vec!["s1"]);
    let out = store
        .append(
            &t,
            vec![delivered(
                "s1",
                "r1",
                DeliveredAs::Steer,
                DeliveryOutcome::Declined,
            )],
        )
        .unwrap();
    assert_eq!(ids(&out.fold.queued_inputs), vec!["q1", "s1"]);
    assert!(out.fold.steered_inputs.is_empty());
    let back = &out.fold.queued_inputs[1];
    assert_eq!(back.mode, InputMode::Followup);
    assert_eq!(back.text, "steer this");
    assert_eq!(back.source, InputSource::User);
    assert_eq!(out.card.status, ThreadStatus::Running);
    let out = store
        .append(&t, vec![finished("r1", RunOutcome::Completed)])
        .unwrap();
    assert_eq!(out.card.status, ThreadStatus::Queued);
    // The live fold, a full replay and a restart agree.
    let live = store.fold(&t).unwrap().unwrap();
    assert_eq!(replay(dir.path(), "t").1, live);
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(store.fold(&t).unwrap().unwrap(), live);
}

#[test]
fn a_cancel_after_run_finished_still_requeues_until_the_next_run_starts() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let t = tid("t");
    store
        .append(
            &t,
            vec![
                delivered("s1", "r1", DeliveredAs::Steer, DeliveryOutcome::Accepted),
                finished("r1", RunOutcome::Completed),
            ],
        )
        .unwrap();
    // The checkpoint written with run.finished carries the accepted steer, and a restart keeps it.
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(
        ids(&store.fold(&t).unwrap().unwrap().steered_inputs),
        vec!["s1"]
    );
    let out = store
        .append(
            &t,
            vec![delivered(
                "s1",
                "r1",
                DeliveredAs::Steer,
                DeliveryOutcome::Declined,
            )],
        )
        .unwrap();
    assert_eq!(ids(&out.fold.queued_inputs), vec!["q1", "s1"]);
    assert!(out.fold.steered_inputs.is_empty());
    assert_eq!(replay(dir.path(), "t").1, out.fold);
}

#[test]
fn the_next_run_start_settles_accepted_steers_and_a_late_cancel_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let t = tid("t");
    let out = store
        .append(
            &t,
            vec![
                delivered("s1", "r1", DeliveredAs::Steer, DeliveryOutcome::Accepted),
                finished("r1", RunOutcome::Completed),
                started("r2", &["q1"]),
            ],
        )
        .unwrap();
    assert!(out.fold.steered_inputs.is_empty());
    let late = store.append(
        &t,
        vec![delivered(
            "s1",
            "r1",
            DeliveredAs::Steer,
            DeliveryOutcome::Declined,
        )],
    );
    assert!(matches!(late, Err(StoreError::InvalidEvent(_))), "{late:?}");
}

#[test]
fn a_declined_steer_that_is_still_queued_stays_where_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let t = tid("t");
    let out = store
        .append(
            &t,
            vec![delivered(
                "s1",
                "r1",
                DeliveredAs::Steer,
                DeliveryOutcome::Declined,
            )],
        )
        .unwrap();
    assert_eq!(ids(&out.fold.queued_inputs), vec!["s1", "q1"]);
    assert_eq!(out.fold.queued_inputs[0].mode, InputMode::Steer);
    assert!(out.fold.steered_inputs.is_empty());
}

#[test]
fn a_stray_declined_steer_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let out = store.append(
        &tid("t"),
        vec![delivered(
            "nope",
            "r1",
            DeliveredAs::Steer,
            DeliveryOutcome::Declined,
        )],
    );
    assert!(matches!(out, Err(StoreError::InvalidEvent(_))), "{out:?}");
}

fn steering(input: &str, run: &str) -> LogEvent {
    LogEvent::InputSteering(InputSteering {
        input_id: InputId::new(input),
        run_id: RunId::new(run),
    })
}

fn held(fold: &Fold, run: &str) -> Vec<String> {
    fold.held_inputs
        .iter()
        .filter(|h| h.run_id.as_str() == run)
        .flat_map(|h| h.inputs.iter().map(|q| q.input_id.to_string()))
        .collect()
}

#[test]
fn input_steering_moves_the_input_out_of_the_queue_while_the_run_keeps_running() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let out = store.append(&tid("t"), vec![steering("s1", "r1")]).unwrap();
    assert_eq!(ids(&out.fold.queued_inputs), vec!["q1"]);
    assert_eq!(ids(&out.fold.pending_steers), vec!["s1"]);
    assert!(out.fold.held_inputs.is_empty());
    assert_eq!(out.card.status, ThreadStatus::Running);
    assert_eq!(out.card.open_asks, 0);
}

#[test]
fn each_steer_outcome_settles_a_pending_steer() {
    let cases = [
        (DeliveryOutcome::Accepted, vec!["q1"], vec!["s1"], vec![]),
        (DeliveryOutcome::Declined, vec!["s1", "q1"], vec![], vec![]),
        (DeliveryOutcome::Refused, vec!["q1"], vec![], vec![]),
        (
            DeliveryOutcome::KnownUnknown,
            vec!["q1"],
            vec![],
            vec!["s1"],
        ),
    ];
    for (outcome, queued, steered, on_hold) in cases {
        let dir = tempfile::tempdir().unwrap();
        let store = running_with_queue(dir.path());
        let t = tid("t");
        store.append(&t, vec![steering("s1", "r1")]).unwrap();
        let out = store
            .append(
                &t,
                vec![delivered("s1", "r1", DeliveredAs::Steer, outcome.clone())],
            )
            .unwrap();
        assert!(out.fold.pending_steers.is_empty(), "{outcome:?}");
        assert_eq!(ids(&out.fold.queued_inputs), queued, "{outcome:?}");
        assert_eq!(ids(&out.fold.steered_inputs), steered, "{outcome:?}");
        assert_eq!(held(&out.fold, "r1"), on_hold, "{outcome:?}");
        if outcome == DeliveryOutcome::Declined {
            // Back at the front with its original mode, as if it had never left the queue.
            assert_eq!(out.fold.queued_inputs[0].mode, InputMode::Steer);
            assert_eq!(out.fold.queued_inputs[0].text, "steer this");
        }
        assert_eq!(replay(dir.path(), "t").1, out.fold, "{outcome:?}");
    }
}

#[test]
fn a_run_that_ends_with_a_pending_steer_holds_it_behind_its_resend_request() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let t = tid("t");
    let out = store
        .append(
            &t,
            vec![steering("s1", "r1"), finished("r1", RunOutcome::Completed)],
        )
        .unwrap();
    assert!(out.fold.pending_steers.is_empty());
    assert_eq!(ids(&out.fold.queued_inputs), vec!["q1"]);
    assert_eq!(held(&out.fold, "r1"), vec!["s1"]);
    assert_eq!(out.card.status, ThreadStatus::NeedsYou);
    assert_eq!(
        out.card.needs_you.as_ref().unwrap().kind,
        RequestKind::Resend
    );
    // Resend puts it back at the front of the queue, like any held input.
    let out = store
        .append(&t, vec![resolved("resend:r1", RequestOutcome::Resend)])
        .unwrap();
    assert_eq!(ids(&out.fold.queued_inputs), vec!["s1", "q1"]);
}

#[test]
fn a_host_that_dies_in_the_send_window_gets_a_resend_request_after_restart() {
    for flushed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let t = tid("t");
        {
            let store = running_with_queue(dir.path());
            store.append(&t, vec![steering("s1", "r1")]).unwrap();
            if flushed {
                // card.json and the index row now cache a fold with the pending steer.
                store.flush().unwrap();
                let cached =
                    std::fs::read_to_string(dir.path().join("threads/t/card.json")).unwrap();
                assert!(cached.contains("\"pendingSteers\""), "{cached}");
            }
            goat2_thread_store::testing::crash(store);
        }
        let (store, report) = open(dir.path());
        assert_eq!(report.settled.len(), 1, "flushed={flushed}");
        let fold = store.fold(&t).unwrap().unwrap();
        assert!(fold.pending_steers.is_empty(), "flushed={flushed}");
        assert_eq!(held(&fold, "r1"), vec!["s1"], "flushed={flushed}");
        assert_eq!(ids(&fold.queued_inputs), vec!["q1"], "flushed={flushed}");
        let card = store.card(&t).unwrap().unwrap();
        assert_eq!(card.status, ThreadStatus::NeedsYou);
        assert_eq!(card.needs_you.unwrap().kind, RequestKind::Resend);
        assert_eq!(replay(dir.path(), "t").1, fold, "flushed={flushed}");
        // A second clean start agrees with the first.
        drop(store);
        let (store, report) = open(dir.path());
        assert!(report.settled.is_empty());
        assert_eq!(store.fold(&t).unwrap().unwrap(), fold);
    }
}

#[test]
fn steering_and_settling_are_validated() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let t = tid("t");
    let refused = |events: Vec<LogEvent>| {
        let out = store.append(&t, events);
        assert!(matches!(out, Err(StoreError::InvalidEvent(_))), "{out:?}");
    };
    refused(vec![steering("nope", "r1")]);
    refused(vec![steering("s1", "other-run")]);
    store.append(&t, vec![steering("s1", "r1")]).unwrap();
    // Already pending: not queued any more.
    refused(vec![steering("s1", "r1")]);
    // Only a steer outcome settles a pending steer.
    refused(vec![delivered(
        "s1",
        "r1",
        DeliveredAs::Turn,
        DeliveryOutcome::Accepted,
    )]);
    // An outcome naming another run never settles the active run's pending steer, whatever it says.
    for outcome in [
        DeliveryOutcome::Declined,
        DeliveryOutcome::Accepted,
        DeliveryOutcome::Refused,
        DeliveryOutcome::KnownUnknown,
    ] {
        refused(vec![delivered(
            "s1",
            "r0",
            DeliveredAs::Steer,
            outcome.clone(),
        )]);
    }
    let fold = store.fold(&t).unwrap().unwrap();
    assert_eq!(ids(&fold.pending_steers), vec!["s1"]);
    assert_eq!(ids(&fold.queued_inputs), vec!["q1"]);
}
