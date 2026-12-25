//! `Fold.lastSettledTurnId` and the interaction mode of a chat with no live engine session: both are
//! read back from disk after a restart.
mod common;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::testing;
use serde_json::{Value, json};

fn finished(run: &str, outcome: &str) -> LogEvent {
    serde_json::from_value(json!({"type": "run.finished", "runId": run, "outcome": outcome}))
        .unwrap()
}

fn settled(fold: &Fold) -> Value {
    serde_json::to_value(fold).unwrap()["lastSettledTurnId"].clone()
}

fn disk_fold(dir: &std::path::Path) -> Value {
    let bytes = std::fs::read(dir.join("threads/t/card.json")).unwrap();
    serde_json::from_slice::<Value>(&bytes).unwrap()["fold"].clone()
}

#[test]
fn a_finished_run_is_the_last_settled_turn_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    let plan: ThreadChanged = serde_json::from_value(json!({"interactionMode": "plan"})).unwrap();
    store
        .append(&t, vec![LogEvent::ThreadChanged(Box::new(plan))])
        .unwrap();
    let running = store
        .append(
            &t,
            vec![input("i1", "x"), started("r1", &["i1"]), accepted("r1")],
        )
        .unwrap();
    assert_eq!(
        settled(&running.fold),
        Value::Null,
        "nothing has settled yet"
    );
    let done = store.append(&t, vec![finished("r1", "completed")]).unwrap();
    assert_eq!(settled(&done.fold), "r1");
    let next = store
        .append(&t, vec![input("i2", "y"), started("r2", &["i2"])])
        .unwrap();
    assert_eq!(settled(&next.fold), "r1", "a running turn has not settled");
    assert!(
        store.append(&t, vec![finished("r1", "failed")]).is_err(),
        "a second end of an older run is refused"
    );
    let done = store.append(&t, vec![finished("r2", "failed")]).unwrap();
    assert_eq!(settled(&done.fold), "r2", "a failed turn has settled too");
    drop(store);

    let (store, report) = open(dir.path());
    assert!(report.settled.is_empty());
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(&card).unwrap()["engine"]["interactionMode"],
        "plan"
    );
    assert_eq!(disk_fold(dir.path())["lastSettledTurnId"], "r2");
    assert_eq!(settled(&replay(dir.path(), "t").1), "r2");
}

#[test]
fn a_run_the_restart_settles_is_the_last_settled_turn() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    store
        .append(
            &t,
            vec![input("i1", "x"), started("r1", &["i1"]), accepted("r1")],
        )
        .unwrap();
    testing::crash(store);
    let (_store, report) = open(dir.path());
    assert_eq!(report.settled.len(), 1);
    assert_eq!(settled(&replay(dir.path(), "t").1), "r1");
}
