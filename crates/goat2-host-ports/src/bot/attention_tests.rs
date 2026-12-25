use std::cell::Cell;

use super::*;

#[test]
fn a_thread_deleted_while_it_is_marked_leaves_no_mark_and_is_reported_missing() {
    let dir = tempfile::tempdir().unwrap();
    let kept: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/attention.json"
    ))
    .unwrap();
    let mut gone = kept.clone();
    gone.id = ThreadId::new("gone");
    let attention = Mutex::new(Attention::default());
    // The deletion lands after the first read of the card and before the second.
    let reads_of_gone = Cell::new(0);
    let card_of = |id: &ThreadId| {
        if *id != gone.id {
            return Some(kept.clone());
        }
        reads_of_gone.set(reads_of_gone.get() + 1);
        (reads_of_gone.get() == 1).then(|| gone.clone())
    };
    let marks = [&kept, &gone].map(|card| ReadMark {
        thread_id: card.id.clone(),
        seq: 5,
    });

    let (found, missing) = mark_found_by(
        dir.path(),
        &attention,
        &card_of,
        &|_| 9,
        Reading {
            marks: marks.to_vec(),
            attended: true,
        },
    );

    assert_eq!(reads_of_gone.get(), 2);
    assert_eq!(missing, vec![gone.id.clone()]);
    let found: Vec<_> = found.into_iter().map(|(card, _)| card.id).collect();
    assert_eq!(found, vec![kept.id.clone()]);
    let a = attention.lock().unwrap();
    assert_eq!(a.read.get(&kept.id), Some(&5));
    assert!(!a.read.contains_key(&gone.id));
}
