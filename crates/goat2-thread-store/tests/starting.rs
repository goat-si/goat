mod common;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::{Store, StoreError, testing};

fn starting_ids(store: &Store, t: &ThreadId) -> Vec<String> {
    store
        .fold(t)
        .unwrap()
        .unwrap()
        .starting_input_ids
        .iter()
        .map(|i| i.to_string())
        .collect()
}

fn count(dir: &std::path::Path, id: &str, needle: &str) -> usize {
    log_text(dir, id).matches(needle).count()
}

#[test]
fn a_start_that_died_with_the_host_is_withdrawn_once_at_restart_and_stays_queued() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("s", "/w"))
            .unwrap();
        // Outside a run the append writes the card and row through: the row is clean.
        store.append(&t, vec![starting("i1", "x")]).unwrap();
        assert_eq!(starting_ids(&store, &t), ["i1"]);
        testing::crash(store);
    }
    {
        let (store, report) = open(dir.path());
        assert!(report.settled.is_empty(), "no run to settle");
        assert!(starting_ids(&store, &t).is_empty());
        let fold = store.fold(&t).unwrap().unwrap();
        assert_eq!(fold.queued_inputs.len(), 1);
        assert_eq!(fold.queued_inputs[0].input_id.as_str(), "i1");
        assert_eq!(
            store.card(&t).unwrap().unwrap().status,
            ThreadStatus::Queued
        );
        assert_eq!(count(dir.path(), "t", "\"startsRun\":false"), 1);
        assert_eq!(replay(dir.path(), "t").1, fold, "replay agrees");
    }
    let len = log_text(dir.path(), "t").len();
    let (store, _) = open(dir.path());
    assert_eq!(
        log_text(dir.path(), "t").len(),
        len,
        "a second restart writes nothing"
    );
    assert!(starting_ids(&store, &t).is_empty());
}

#[test]
fn restart_withdraws_starting_inputs_in_the_same_append_as_the_settled_run() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("s", "/w"))
            .unwrap();
        // i2 is admitted while r1 waits for its Stop to be answered.
        store
            .append(
                &t,
                vec![
                    input("i1", "x"),
                    started("r1", &["i1"]),
                    starting("i2", "y"),
                ],
            )
            .unwrap();
        testing::crash(store);
    }
    let (store, report) = open(dir.path());
    assert_eq!(report.settled.len(), 1);
    assert!(starting_ids(&store, &t).is_empty());
    let lines: Vec<LogLine> = log_text(dir.path(), "t")
        .lines()
        .skip(1)
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let withdraw = lines
        .iter()
        .position(|l| matches!(&l.event, LogEvent::InputChanged(c) if c.starts_run == Some(false)))
        .expect("withdrawn");
    let finished = lines
        .iter()
        .position(|l| matches!(l.event, LogEvent::RunFinished(_)))
        .expect("settled");
    assert_eq!(
        finished,
        withdraw + 1,
        "one append: withdraw, then run.finished"
    );
    assert!(
        store
            .fold(&t)
            .unwrap()
            .unwrap()
            .queued_inputs
            .iter()
            .any(|q| q.input_id.as_str() == "i2")
    );
}

#[test]
fn the_store_refuses_what_it_can_see_is_wrong() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    let refused = |r: goat2_thread_store::Result<_>, field: &str| match r {
        Err(StoreError::InvalidEvent(msg)) => assert!(msg.contains(field), "{msg}"),
        other => panic!("not refused: {:?}", other.map(|_| ())),
    };
    store.append(&t, vec![input("i1", "x")]).unwrap();
    // Withdrawing an input that is not starting, and the reserved true.
    refused(store.append(&t, vec![withdrawn("i1")]), "startsRun");
    let mut readmit = withdrawn("i1");
    if let LogEvent::InputChanged(c) = &mut readmit {
        c.starts_run = Some(true);
    }
    refused(store.append(&t, vec![readmit]), "startsRun");
    // An open resend request holds the queue: nothing may claim to start.
    store
        .append(
            &t,
            vec![
                started("r1", &["i1"]),
                finished("r1", RunOutcome::KnownUnknown),
            ],
        )
        .unwrap();
    assert!(
        store
            .fold(&t)
            .unwrap()
            .unwrap()
            .open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Resend)
    );
    refused(store.append(&t, vec![starting("i2", "y")]), "startsRun");
    store.append(&t, vec![input("i2", "y")]).unwrap();
}

#[test]
fn starting_ids_stay_a_subset_of_the_queue_through_every_transition() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    let steering = |id: &str, run: &str| {
        LogEvent::InputSteering(InputSteering {
            input_id: InputId::new(id),
            run_id: RunId::new(run),
        })
    };
    let mut cancel = withdrawn("c");
    if let LogEvent::InputChanged(e) = &mut cancel {
        e.starts_run = None;
        e.cancelled = Some(true);
    }
    let sequence: Vec<(LogEvent, &[&str])> = vec![
        (starting("a", "a"), &["a"]),
        (starting("b", "b"), &["a", "b"]),
        (started("r1", &["a"]), &["b"]),
        (steering("b", "r1"), &[]),
        (
            delivered("b", "r1", DeliveredAs::Steer, DeliveryOutcome::Accepted),
            &[],
        ),
        (starting("c", "c"), &["c"]),
        (cancel, &[]),
        (starting("d", "d"), &["d"]),
        (
            delivered("d", "r1", DeliveredAs::Turn, DeliveryOutcome::Accepted),
            &[],
        ),
        (starting("e", "e"), &["e"]),
        (withdrawn("e"), &[]),
        (finished("r1", RunOutcome::Completed), &[]),
        (starting("f", "f"), &["f"]),
    ];
    for (event, want) in sequence {
        let tag = event.type_tag();
        store
            .append(&t, vec![event])
            .unwrap_or_else(|e| panic!("{tag} refused: {e}"));
        let fold = store.fold(&t).unwrap().unwrap();
        assert_eq!(starting_ids(&store, &t), want, "after {tag}");
        for id in &fold.starting_input_ids {
            assert!(
                fold.queued_inputs.iter().any(|q| &q.input_id == id),
                "{id} not queued after {tag}"
            );
        }
    }
    // A duplicate input.accepted is refused by the store and changes nothing.
    assert!(matches!(
        store.append(&t, vec![input("f", "f")]),
        Err(StoreError::InvalidEvent(_))
    ));
    assert_eq!(starting_ids(&store, &t), ["f"]);
    // After a withdrawal, a duplicate accept with startsRun is refused and never re-adds the id.
    store.append(&t, vec![withdrawn("f")]).unwrap();
    assert!(matches!(
        store.append(&t, vec![starting("f", "f")]),
        Err(StoreError::InvalidEvent(_))
    ));
    assert!(starting_ids(&store, &t).is_empty());
    assert_eq!(replay(dir.path(), "t").1, store.fold(&t).unwrap().unwrap());
}

#[test]
fn a_declined_delivery_ends_the_start_and_the_input_waits_in_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("s", "/w"))
            .unwrap();
        // x is admitted while r1 waits for its Stop to be answered, then the engine declines it.
        store
            .append(
                &t,
                vec![input("i1", "x"), started("r1", &["i1"]), starting("x", "x")],
            )
            .unwrap();
        assert_eq!(starting_ids(&store, &t), ["x"]);
        store
            .append(
                &t,
                vec![delivered(
                    "x",
                    "r1",
                    DeliveredAs::Turn,
                    DeliveryOutcome::Declined,
                )],
            )
            .unwrap();
        let fold = store.fold(&t).unwrap().unwrap();
        assert!(
            fold.queued_inputs
                .iter()
                .any(|q| q.input_id.as_str() == "x"),
            "back in the queue"
        );
        assert!(fold.starting_input_ids.is_empty(), "not starting");
        assert_eq!(replay(dir.path(), "t").1, fold, "replay agrees");
        store
            .append(&t, vec![finished("r1", RunOutcome::Completed)])
            .unwrap();
        testing::crash(store);
    }
    let (store, _) = open(dir.path());
    let fold = store.fold(&t).unwrap().unwrap();
    assert!(fold.starting_input_ids.is_empty(), "restart agrees");
    assert!(
        fold.queued_inputs
            .iter()
            .any(|q| q.input_id.as_str() == "x")
    );
    assert_eq!(
        count(dir.path(), "t", "\"startsRun\":false"),
        0,
        "nothing to withdraw at restart"
    );
}
