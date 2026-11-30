//! C5-25: Fold.activeRunStartedAt / ThreadCard.activeRunStartedAt copy the active run's
//! `run.started` `at` exactly, clear with the run (also at restart settlement) and stay absent
//! (unknown) when the start time is not known.

mod common;

use common::*;
use goat2_thread_store::contract::*;

fn raw_card(dir: &std::path::Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(dir.join("threads/t/card.json")).unwrap()).unwrap()
}

/// The `at` of the run.started line for `run`, read from the log on disk.
fn started_at(dir: &std::path::Path, run: &str) -> String {
    log_text(dir, "t")
        .lines()
        .skip(1)
        .find_map(|raw| match parse_log_line(raw).unwrap() {
            ParsedLine::Known(line) => match &line.event {
                LogEvent::RunStarted(e) if e.run_id.as_str() == run => Some(line.at.clone()),
                _ => None,
            },
            ParsedLine::Unknown { .. } => None,
        })
        .expect("run.started line")
}

fn at_of(card: &ThreadCard) -> Option<&str> {
    card.active_run_started_at.as_ref().map(|t| t.0.as_str())
}

#[test]
fn the_start_time_is_the_run_started_line_at_and_clears_with_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    assert_eq!(at_of(&store.card(&t).unwrap().unwrap()), None);
    let cursor = store.cards_after(None).cursor;
    store
        .append(&t, vec![input("i1", "x"), started("r1", &["i1"])])
        .unwrap();
    let at = started_at(dir.path(), "r1");
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(at_of(&card), Some(at.as_str()));
    let fold = store.fold(&t).unwrap().unwrap();
    assert_eq!(
        fold.active_run_started_at.as_ref().map(|t| t.0.as_str()),
        Some(at.as_str())
    );
    let fed = store.cards_after(Some(&cursor));
    let fed = fed.cards.iter().find(|c| c.id == t).unwrap();
    assert_eq!(at_of(fed), Some(at.as_str()));
    // Persisted in card.json's card and fold (the run start is written through).
    let raw = raw_card(dir.path());
    assert_eq!(raw["card"]["activeRunStartedAt"], at.as_str());
    assert_eq!(raw["fold"]["activeRunStartedAt"], at.as_str());
    // Later lines in the run do not move it.
    store
        .append(
            &t,
            vec![
                accepted("r1"),
                request("q1", Some("r1"), RequestKind::Question),
            ],
        )
        .unwrap();
    assert_eq!(at_of(&store.card(&t).unwrap().unwrap()), Some(at.as_str()));
    store
        .append(
            &t,
            vec![
                resolved("q1", RequestOutcome::Accept),
                finished("r1", RunOutcome::Completed),
            ],
        )
        .unwrap();
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(at_of(&card), None);
    assert_eq!(store.fold(&t).unwrap().unwrap().active_run_started_at, None);
    let raw = raw_card(dir.path());
    assert!(raw["card"].get("activeRunStartedAt").is_none());
    assert!(raw["fold"].get("activeRunStartedAt").is_none());
    // A second run gets its own start.
    store
        .append(&t, vec![input("i2", "y"), started("r2", &["i2"])])
        .unwrap();
    let at2 = started_at(dir.path(), "r2");
    assert_eq!(at_of(&store.card(&t).unwrap().unwrap()), Some(at2.as_str()));
    let (replayed, replayed_fold) = replay(dir.path(), "t");
    assert!(same_card(&replayed, &store.card(&t).unwrap().unwrap()));
    assert_eq!(replayed_fold, store.fold(&t).unwrap().unwrap());
}

#[test]
fn a_restart_settles_the_run_and_clears_its_start_time() {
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
        assert!(at_of(&store.card(&tid("t")).unwrap().unwrap()).is_some());
        goat2_thread_store::testing::crash(store);
    }
    let (store, _) = open(dir.path());
    let card = store.card(&tid("t")).unwrap().unwrap();
    assert_eq!(card.active_run_id, None);
    assert_eq!(at_of(&card), None);
    let fed = store.cards_after(None);
    assert_eq!(
        at_of(fed.cards.iter().find(|c| c.id == tid("t")).unwrap()),
        None
    );
    assert_eq!(
        store
            .fold(&tid("t"))
            .unwrap()
            .unwrap()
            .active_run_started_at,
        None
    );
    let raw = raw_card(dir.path());
    assert!(raw["card"].get("activeRunStartedAt").is_none());
    assert!(raw["fold"].get("activeRunStartedAt").is_none());
    let (replayed, _) = replay(dir.path(), "t");
    assert!(same_card(&replayed, &card));
}

fn fresh() -> (ThreadCard, Fold) {
    goat2_thread_store::fold::initial(
        &tid("t"),
        &created("t", "/w"),
        &Epoch::new("e"),
        1,
        "2026-11-30T01:00:00.000Z",
    )
}

#[test]
fn a_malformed_legacy_at_leaves_the_start_unknown() {
    let (mut card, mut fold) = fresh();
    for (seq, at, event) in [
        (2, "2026-11-30T01:00:01.000Z", input("i1", "x")),
        (3, "not a time", started("r1", &["i1"])),
    ] {
        goat2_thread_store::fold::apply(&mut card, &mut fold, &LogLine::new(seq, at, event));
    }
    assert_eq!(card.status, ThreadStatus::Running);
    assert_eq!(card.active_run_id, Some(RunId::new("r1")));
    assert_eq!(at_of(&card), None);
    assert_eq!(fold.active_run_started_at, None);
    // An impossible calendar date is malformed too.
    goat2_thread_store::fold::apply(
        &mut card,
        &mut fold,
        &LogLine::new(
            4,
            "2026-11-30T01:00:02.000Z",
            finished("r1", RunOutcome::Completed),
        ),
    );
    goat2_thread_store::fold::apply(
        &mut card,
        &mut fold,
        &LogLine::new(5, "2026-02-30T01:00:03.000Z", started("r2", &[])),
    );
    assert_eq!(card.active_run_id, Some(RunId::new("r2")));
    assert_eq!(at_of(&card), None);
    // A well-formed one is copied exactly, offset and fraction included.
    goat2_thread_store::fold::apply(
        &mut card,
        &mut fold,
        &LogLine::new(
            6,
            "2026-11-30T01:00:04.000Z",
            finished("r2", RunOutcome::Completed),
        ),
    );
    goat2_thread_store::fold::apply(
        &mut card,
        &mut fold,
        &LogLine::new(7, "2026-11-30T10:00:05.123+09:00", started("r3", &[])),
    );
    assert_eq!(at_of(&card), Some("2026-11-30T10:00:05.123+09:00"));
    // The serialized fold and card stay valid contract JSON.
    let card_json = serde_json::to_string(&card).unwrap();
    let back: ThreadCard = serde_json::from_str(&card_json).unwrap();
    assert_eq!(at_of(&back), Some("2026-11-30T10:00:05.123+09:00"));
}

#[test]
fn an_active_run_resumed_from_an_older_checkpoint_stays_unknown() {
    let (mut card, mut fold) = fresh();
    for (seq, event) in [(2, input("i1", "x")), (3, started("r1", &["i1"]))] {
        goat2_thread_store::fold::apply(
            &mut card,
            &mut fold,
            &LogLine::new(seq, "2026-11-30T01:00:01.000Z", event),
        );
    }
    assert!(fold.active_run_started_at.is_some());
    // A checkpoint written before C5-25 has the active run but not its start.
    let mut old = serde_json::to_value(&fold).unwrap();
    old.as_object_mut().unwrap().remove("activeRunStartedAt");
    let mut fold: Fold = serde_json::from_value(old).unwrap();
    let mut card = card.clone();
    goat2_thread_store::fold::apply(
        &mut card,
        &mut fold,
        &LogLine::new(4, "2026-11-30T01:00:02.000Z", accepted("r1")),
    );
    assert_eq!(card.active_run_id, Some(RunId::new("r1")));
    assert_eq!(at_of(&card), None, "unknown, never the resume time");
    goat2_thread_store::fold::apply(
        &mut card,
        &mut fold,
        &LogLine::new(
            5,
            "2026-11-30T01:00:03.000Z",
            finished("r1", RunOutcome::Completed),
        ),
    );
    assert_eq!(at_of(&card), None);
}

#[test]
fn a_cached_card_with_a_stale_start_time_is_corrected_where_it_is_loaded() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(tid("t")), created("t", "/w"))
            .unwrap();
        store.append(&tid("t"), full_run("r1", "i1", "x")).unwrap();
    }
    let stale = |text: &str| {
        let mut doc: serde_json::Value = serde_json::from_str(text).unwrap();
        doc["card"]["activeRunStartedAt"] = serde_json::json!("2026-11-30T01:00:00.000Z");
        doc.to_string()
    };
    let path = dir.path().join("threads/t/card.json");
    let old = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, stale(&old)).unwrap();
    {
        let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
        let doc: String = db
            .query_row("SELECT doc FROM cards WHERE id = ?1", ["t"], |row| {
                row.get(0)
            })
            .unwrap();
        db.execute(
            "UPDATE cards SET doc = ?1 WHERE id = ?2",
            (stale(&doc), "t"),
        )
        .unwrap();
    }
    let (store, _) = open(dir.path());
    assert_eq!(at_of(&store.card(&tid("t")).unwrap().unwrap()), None);
    let fed = store.cards_after(None);
    assert_eq!(
        at_of(fed.cards.iter().find(|c| c.id == tid("t")).unwrap()),
        None
    );
    drop(store);
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    let (store, _) = open(dir.path());
    assert_eq!(at_of(&store.card(&tid("t")).unwrap().unwrap()), None);
}
