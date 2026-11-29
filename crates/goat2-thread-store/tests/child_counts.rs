mod common;

use common::*;
use goat2_thread_store::contract::*;

fn kids(store: &goat2_thread_store::Store, id: &str) -> (u32, u32, u32, u32, u32) {
    let c = store.card(&tid(id)).unwrap().unwrap().children;
    (c.running, c.total, c.needs_you, c.done, c.failed)
}

fn archived(at: Option<&str>) -> LogEvent {
    LogEvent::ThreadChanged(Box::new(ThreadChanged {
        archived_at: Some(at.map(str::to_owned)),
        ..Default::default()
    }))
}

/// Lane C C5-6 semantics, derived by the store from local child threads (all five, wire-only).
#[test]
fn a_parent_counts_its_local_children_from_their_state() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let p = tid("p");
    store
        .create_thread(Some(p.clone()), created("p", "/w"))
        .unwrap();
    for c in ["a", "b", "c", "d"] {
        store
            .create_thread(Some(tid(c)), child_created(c, "p"))
            .unwrap();
    }
    assert_eq!(kids(&store, "p"), (0, 4, 0, 0, 0));
    // a: running; b: completed; c: failed; d: completed but a follow-up is queued (not done).
    store
        .append(&tid("a"), vec![input("ia", "x"), started("ra", &["ia"])])
        .unwrap();
    for (c, outcome) in [
        ("b", RunOutcome::Completed),
        ("c", RunOutcome::Failed),
        ("d", RunOutcome::Completed),
    ] {
        let (i, r) = (format!("i{c}"), format!("r{c}"));
        let mut run = full_run(&r, &i, "x");
        *run.last_mut().unwrap() = finished(&r, outcome);
        store.append(&tid(c), run).unwrap();
    }
    store
        .append(&tid("d"), vec![input("id2", "later")])
        .unwrap();
    assert_eq!(kids(&store, "p"), (1, 4, 0, 1, 1));
    // a running child that asks counts in both running and needsYou; usage limits don't count.
    store
        .append(
            &tid("a"),
            vec![request("q1", Some("ra"), RequestKind::Question)],
        )
        .unwrap();
    assert_eq!(kids(&store, "p"), (1, 4, 1, 1, 1));
    // Archived: kept in total and done/failed, left out of running and needsYou.
    store
        .append(&tid("a"), vec![archived(Some("2026-11-30T00:00:00Z"))])
        .unwrap();
    store
        .append(&tid("b"), vec![archived(Some("2026-11-30T00:00:00Z"))])
        .unwrap();
    assert_eq!(kids(&store, "p"), (0, 4, 0, 1, 1));
    // Deleting a child takes it out of every count.
    store.delete_thread(&tid("c")).unwrap();
    assert_eq!(kids(&store, "p"), (0, 3, 0, 1, 0));
    // The cards feed carries the same counts as card().
    let fed = store
        .find(&goat2_thread_store::CardFilter::default())
        .into_iter()
        .find(|c| c.id == p)
        .unwrap();
    assert_eq!(fed.children, store.card(&p).unwrap().unwrap().children);
}

#[test]
fn a_parent_is_republished_only_when_its_counts_change() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let p = tid("p");
    store
        .create_thread(Some(p.clone()), created("p", "/w"))
        .unwrap();
    store
        .create_thread(Some(tid("a")), child_created("a", "p"))
        .unwrap();
    store
        .append(&tid("a"), vec![input("ia", "x"), started("ra", &["ia"])])
        .unwrap();
    let cursor = store.cards_after(None).cursor;
    // Lines that don't change the child's counted state don't touch the parent.
    store
        .append(&tid("a"), vec![accepted("ra"), renamed("busy")])
        .unwrap();
    let read = store.cards_after(Some(&cursor));
    assert!(
        read.cards.iter().all(|c| c.id != p),
        "parent republished without a change"
    );
    // The run finishing changes running and done: the parent comes again, at a new cardSeq.
    store
        .append(&tid("a"), vec![finished("ra", RunOutcome::Completed)])
        .unwrap();
    let read = store.cards_after(Some(&cursor));
    let parent = read
        .cards
        .iter()
        .find(|c| c.id == p)
        .expect("parent republished");
    assert_eq!((parent.children.running, parent.children.done), (0, 1));
    assert!(parent.card_seq > cursor.card_seq);
}

#[test]
fn child_counts_are_never_persisted_and_come_back_from_the_index_at_open() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(tid("p")), created("p", "/w"))
            .unwrap();
        store
            .create_thread(Some(tid("a")), child_created("a", "p"))
            .unwrap();
        store
            .append(
                &tid("a"),
                vec![
                    input("ia", "x"),
                    started("ra", &["ia"]),
                    finished("ra", RunOutcome::Failed),
                ],
            )
            .unwrap();
        assert_eq!(kids(&store, "p"), (0, 1, 0, 0, 1));
        store.flush().unwrap();
    }
    let raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("threads/p/card.json")).unwrap())
            .unwrap();
    assert_eq!(
        raw["card"]["children"],
        serde_json::json!({"running": 0, "total": 0})
    );
    let (store, report) = open(dir.path());
    assert_eq!(report.logs_opened, 0, "clean rows: no log read at open");
    assert_eq!(kids(&store, "p"), (0, 1, 0, 0, 1));
}

fn fed(store: &goat2_thread_store::Store, id: &str) -> ThreadCard {
    store
        .find(&goat2_thread_store::CardFilter::default())
        .into_iter()
        .find(|c| c.id == tid(id))
        .unwrap()
}

/// Review child-counts-1 P1: a parent inside a run keeps its slot card (batched), a child's change
/// republishes it in the card set only; a later flush must not write the slot card back over it.
#[test]
fn a_flush_never_puts_a_parents_older_counts_or_card_seq_back() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(tid("p")), created("p", "/w"))
        .unwrap();
    store
        .create_thread(Some(tid("a")), child_created("a", "p"))
        .unwrap();
    store
        .append(&tid("p"), vec![input("ip", "x"), started("rp", &["ip"])])
        .unwrap();
    // An in-run line that keeps the status: the parent's card write is batched (slot stale).
    store
        .append(&tid("p"), vec![accepted("rp"), renamed("busy")])
        .unwrap();
    store.append(&tid("a"), full_run("ra", "ia", "x")).unwrap();
    let before = fed(&store, "p");
    assert_eq!((before.children.total, before.children.done), (1, 1));
    store.flush().unwrap();
    let after = fed(&store, "p");
    assert_eq!(
        after.children,
        store.card(&tid("p")).unwrap().unwrap().children
    );
    assert_eq!((after.children.total, after.children.done), (1, 1));
    assert!(after.card_seq >= before.card_seq, "cardSeq went down");
    let read = store.cards_after(None);
    let listed = read.cards.iter().find(|c| c.id == tid("p")).unwrap();
    assert_eq!(listed.children, after.children);
}

/// Review child-counts-1 P1: dirty rows recovered at open (a parent whose cache missed a line, a
/// child whose cache missed its run.finished) end with the counts the logs say, in find() too.
#[test]
fn counts_follow_dirty_rows_recovered_at_open() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(tid("p")), created("p", "/w"))
            .unwrap();
        store
            .create_thread(Some(tid("a")), child_created("a", "p"))
            .unwrap();
        let mut run = full_run("ra", "ia", "x");
        let last = run.pop().unwrap();
        store.append(&tid("a"), run).unwrap();
        goat2_thread_store::testing::set_faults(
            &store,
            goat2_thread_store::Faults {
                fail_cache_writes: true,
                ..Default::default()
            },
        );
        store.append(&tid("p"), vec![renamed("parent")]).unwrap();
        store.append(&tid("a"), vec![last]).unwrap();
        goat2_thread_store::testing::crash(store);
    }
    let (store, _) = open(dir.path());
    assert_eq!(kids(&store, "p"), (0, 1, 0, 1, 0));
    assert_eq!(
        fed(&store, "p").children,
        store.card(&tid("p")).unwrap().unwrap().children
    );
    assert_eq!(fed(&store, "p").title, "parent");
}
