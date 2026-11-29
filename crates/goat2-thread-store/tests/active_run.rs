//! C5-9: ThreadCard.activeRunId follows Fold.activeRunId (persisted, absent when no run is active),
//! live, after a restart and for a card cached with a wrong value.

mod common;

use common::*;
use goat2_thread_store::contract::*;

fn raw_card(dir: &std::path::Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(dir.join("threads/t/card.json")).unwrap()).unwrap()
}

#[test]
fn the_card_names_the_active_run_and_drops_it_when_the_run_ends() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    assert_eq!(store.card(&t).unwrap().unwrap().active_run_id, None);
    assert!(raw_card(dir.path())["card"].get("activeRunId").is_none());
    let cursor = store.cards_after(None).cursor;
    store
        .append(&t, vec![input("i1", "x"), started("r1", &["i1"])])
        .unwrap();
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(card.active_run_id, Some(RunId::new("r1")));
    let fed = store.cards_after(Some(&cursor));
    let fed = fed.cards.iter().find(|c| c.id == t).unwrap();
    assert_eq!(fed.active_run_id, Some(RunId::new("r1")));
    // Persisted with the card (the run start is a status change, so it is written through).
    assert_eq!(raw_card(dir.path())["card"]["activeRunId"], "r1");
    // A thread waiting for a person mid-run still names its run.
    store
        .append(
            &t,
            vec![
                accepted("r1"),
                request("q1", Some("r1"), RequestKind::Question),
            ],
        )
        .unwrap();
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(card.status, ThreadStatus::NeedsYou);
    assert_eq!(card.active_run_id, Some(RunId::new("r1")));
    store
        .append(
            &t,
            vec![
                resolved("q1", RequestOutcome::Accept),
                finished("r1", RunOutcome::Completed),
            ],
        )
        .unwrap();
    assert_eq!(store.card(&t).unwrap().unwrap().active_run_id, None);
    assert!(raw_card(dir.path())["card"].get("activeRunId").is_none());
    let (replayed, _) = replay(dir.path(), "t");
    assert!(same_card(&replayed, &store.card(&t).unwrap().unwrap()));
}

#[test]
fn a_restart_settles_the_run_and_clears_the_active_run() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(tid("t")), created("t", "/w"))
            .unwrap();
        store
            .append(
                &tid("t"),
                vec![input("i1", "x"), started("r1", &["i1"]), accepted("r1")],
            )
            .unwrap();
        goat2_thread_store::testing::crash(store);
    }
    let (store, _) = open(dir.path());
    let card = store.card(&tid("t")).unwrap().unwrap();
    assert_eq!(card.active_run_id, None);
    let fed = store.cards_after(None);
    assert_eq!(
        fed.cards
            .iter()
            .find(|c| c.id == tid("t"))
            .unwrap()
            .active_run_id,
        None
    );
    assert!(raw_card(dir.path())["card"].get("activeRunId").is_none());
}

#[test]
fn a_cached_card_with_a_wrong_active_run_is_corrected_where_it_is_loaded() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(tid("t")), created("t", "/w"))
            .unwrap();
        store.append(&tid("t"), full_run("r1", "i1", "x")).unwrap();
    }
    let ghost = |text: &str| {
        let mut doc: serde_json::Value = serde_json::from_str(text).unwrap();
        doc["card"]["activeRunId"] = serde_json::json!("ghost");
        doc.to_string()
    };
    let path = dir.path().join("threads/t/card.json");
    let old = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, ghost(&old)).unwrap();
    {
        let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
        let doc: String = db
            .query_row("SELECT doc FROM cards WHERE id = ?1", ["t"], |row| {
                row.get(0)
            })
            .unwrap();
        db.execute(
            "UPDATE cards SET doc = ?1 WHERE id = ?2",
            (ghost(&doc), "t"),
        )
        .unwrap();
    }
    let (store, report) = open(dir.path());
    assert_eq!(
        report.logs_opened, 0,
        "a clean row is corrected without a log read"
    );
    assert_eq!(store.card(&tid("t")).unwrap().unwrap().active_run_id, None);
    let fed = store.cards_after(None);
    assert_eq!(
        fed.cards
            .iter()
            .find(|c| c.id == tid("t"))
            .unwrap()
            .active_run_id,
        None
    );
    // Without the index the card comes from card.json and is corrected there too.
    drop(store);
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    let (store, _) = open(dir.path());
    assert_eq!(store.card(&tid("t")).unwrap().unwrap().active_run_id, None);
}
