//! `any_card` and `cards_where`: questions about the cards that copy no more than the matches.

mod common;

use common::{created, notified, open, renamed, tid};

#[test]
fn card_queries_look_at_every_card_and_answer_in_card_seq_order() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    assert!(!store.any_card(|_| true));
    assert!(store.cards_where(|_| true).is_empty());
    for id in ["a", "b", "c", "d"] {
        store
            .create_thread(Some(tid(id)), created(id, "/w"))
            .unwrap();
    }
    // The newest change goes last, whatever the id.
    store.append(&tid("a"), vec![renamed("first")]).unwrap();
    store.append(&tid("c"), vec![notified("hi")]).unwrap();
    let all = store.cards_after(None).cards;
    assert_eq!(store.cards_where(|_| true), all);
    let some = store.cards_where(|card| card.id.as_str() != "b");
    let expected: Vec<_> = all.into_iter().filter(|c| c.id.as_str() != "b").collect();
    assert_eq!(some, expected);

    let mut seen = 0;
    assert!(store.any_card(|_| {
        seen += 1;
        true
    }));
    assert_eq!(seen, 1, "stops at the first match");
    assert!(!store.any_card(|card| card.title == "first" && card.id.as_str() != "a"));
    store.delete_thread(&tid("a")).unwrap();
    assert!(!store.any_card(|card| card.id.as_str() == "a"));
}
