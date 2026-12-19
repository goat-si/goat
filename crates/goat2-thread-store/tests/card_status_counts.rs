//! The store's thread status counts (what a peer's host status reports) move with every card
//! change, so reading them copies no card; they always equal a walk over the card set.

mod common;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::{CardStatusCounts, Store};

fn archived(at: Option<&str>) -> LogEvent {
    LogEvent::ThreadChanged(Box::new(ThreadChanged {
        archived_at: Some(at.map(str::to_owned)),
        ..Default::default()
    }))
}

fn counts(store: &Store) -> (u32, u32, u32, u32) {
    let kept = store.card_status_counts();
    let walked = CardStatusCounts::of_cards(&store.cards_after(None).cards);
    assert_eq!(kept, walked, "kept counts drifted from the card set");
    (
        kept.running,
        kept.waiting,
        kept.queued,
        kept.subagents_running,
    )
}

#[test]
fn status_counts_follow_every_card_change_without_a_walk() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    assert_eq!(counts(&store), (0, 0, 0, 0));
    for name in ["run", "ask", "queue", "idle"] {
        store
            .create_thread(Some(tid(name)), created(name, "/w"))
            .unwrap();
    }
    store
        .create_thread(Some(tid("kid")), child_created("kid", "run"))
        .unwrap();
    assert_eq!(counts(&store), (0, 0, 0, 0));

    store
        .append(
            &tid("run"),
            vec![
                input("i1", "go"),
                started("r1", &["i1"]),
                accepted("r1"),
                delivered("i1", "r1", DeliveredAs::Turn, DeliveryOutcome::Accepted),
            ],
        )
        .unwrap();
    store
        .append(&tid("ask"), vec![input("i1", "go"), started("r1", &["i1"])])
        .unwrap();
    store
        .append(
            &tid("ask"),
            vec![request("q1", Some("r1"), RequestKind::Question)],
        )
        .unwrap();
    store
        .append(&tid("queue"), vec![input("i1", "later")])
        .unwrap();
    store
        .append(&tid("kid"), vec![input("i1", "go"), started("r1", &["i1"])])
        .unwrap();
    assert_eq!(counts(&store), (1, 1, 1, 1));

    // A finished run leaves the running count; an archived thread leaves every count.
    store
        .append(&tid("run"), vec![finished("r1", RunOutcome::Completed)])
        .unwrap();
    store
        .append(&tid("queue"), vec![archived(Some("2026-11-30T00:00:00Z"))])
        .unwrap();
    assert_eq!(counts(&store), (0, 1, 0, 1));

    // Deleting a thread takes it out; a reopen (which settles runs left active) loads the cards
    // through the same set, so its counts again equal a walk (checked inside counts()).
    store.delete_thread(&tid("kid")).unwrap();
    assert_eq!(counts(&store), (0, 1, 0, 0));
    store.flush().unwrap();
    drop(store);
    let (store, _) = open(dir.path());
    counts(&store);
    assert_eq!(store.card_count(), 4);
}
