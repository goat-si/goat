mod common;
use common::*;
use goat2_thread_store::{StoreError, contract::*, fold};
use serde_json::{Value, json};

fn finish(outcome: &str, stopped_by: Option<&str>) -> LogEvent {
    let mut v = json!({"runId":"r", "outcome":outcome});
    if let Some(s) = stopped_by {
        v["stoppedBy"] = json!(s);
    }
    LogEvent::RunFinished(serde_json::from_value(v).unwrap())
}
fn outcome(card: &ThreadCard) -> Value {
    serde_json::to_value(card).unwrap()["latestRunOutcome"].clone()
}

#[test]
fn fold_outcomes_and_person_stop() {
    for (end, by, expected) in [
        ("completed", None, "completed"),
        ("failed", None, "failed"),
        ("interrupted", None, "interrupted"),
        ("interrupted", Some("person"), "stopped_by_person"),
        ("interrupted", Some("host"), "interrupted"),
        ("interrupted", Some("engine"), "interrupted"),
        ("interrupted", Some("future"), "interrupted"),
        ("unknown", None, "unknown"),
        ("future", None, "unknown"),
    ] {
        let (mut card, mut state) = fold::initial(
            &tid("t"),
            &created("x", "/w"),
            &Epoch::new("e"),
            1,
            "2026-01-01T00:00:00Z",
        );
        assert!(
            serde_json::to_value(&card)
                .unwrap()
                .get("latestRunOutcome")
                .is_none()
        );
        fold::apply(
            &mut card,
            &mut state,
            &LogLine::new(2, "2026-01-01T00:00:01Z", started("r", &[])),
        );
        let event = finish(end, by);
        if by.is_none() {
            let LogEvent::RunFinished(ref e) = event else {
                unreachable!()
            };
            assert!(serde_json::to_value(e).unwrap().get("stoppedBy").is_none());
        }
        fold::apply(
            &mut card,
            &mut state,
            &LogLine::new(3, "2026-01-01T00:00:02Z", event),
        );
        assert_eq!(outcome(&card), expected, "{end} {by:?}");
    }
}

#[test]
fn rejects_invalid_stop_sources() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("x", "/w"))
        .unwrap();
    store.append(&t, vec![started("r", &[])]).unwrap();
    let invalid: RunFinished =
        serde_json::from_str(include_str!("fixtures/invalid_stopped_by_completed.json")).unwrap();
    for event in [
        LogEvent::RunFinished(invalid),
        finish("failed", Some("person")),
        finish("unknown", Some("person")),
        finish("interrupted", Some("future")),
    ] {
        let err = store.append(&t, vec![event]).unwrap_err();
        assert!(
            matches!(&err, StoreError::InvalidEvent(message) if message.contains("stoppedBy")),
            "{err:?}"
        );
    }
}

#[test]
fn replay_restart_checkpoint_and_cache_agree() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("x", "/w"))
        .unwrap();
    store
        .append(
            &t,
            vec![started("r", &[]), finish("interrupted", Some("person"))],
        )
        .unwrap();
    let live = store.card(&t).unwrap().unwrap();
    assert_eq!(outcome(&live), "stopped_by_person");
    assert_eq!(outcome(&replay(dir.path(), "t").0), outcome(&live));
    store.flush().unwrap();
    let cached: CardFile = serde_json::from_slice(
        &std::fs::read(log_path(dir.path(), "t").with_file_name("card.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(outcome(&cached.card), outcome(&live));
    let snap = store.read(&t, None).unwrap().snapshot.unwrap();
    assert_eq!(outcome(&snap.card), outcome(&live));
    goat2_thread_store::testing::crash(store);
    let (store, _) = open(dir.path());
    assert_eq!(outcome(&store.card(&t).unwrap().unwrap()), outcome(&live));
}

#[test]
fn restart_settlement_sets_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("x", "/w"))
        .unwrap();
    store
        .append(&t, vec![started("r", &[]), accepted("r")])
        .unwrap();
    goat2_thread_store::testing::crash(store);
    let (store, report) = open(dir.path());
    assert_eq!(report.settled.len(), 1);
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(outcome(&card), "interrupted");
    assert_eq!(outcome(&replay(dir.path(), "t").0), outcome(&card));
}
