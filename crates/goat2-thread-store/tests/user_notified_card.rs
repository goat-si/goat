//! A `user.notified` line always reaches card subscribers. Channel outbounds (Slack, Discord,
//! Telegram) read a bot thread's replies on its card changes; a run's answer sets the card's
//! excerpt first, so the `user.notified` that repeats the same text a moment after `run.finished`
//! changed nothing on the card and was never announced: its reply sat unposted.

mod common;

use common::*;
use goat2_thread_store::CardUpdate;

#[test]
fn user_notified_repeating_the_answer_still_publishes_a_card() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("thr_slack_race");
    store
        .create_thread(Some(id.clone()), created("Slack DM", "/repo"))
        .unwrap();
    store.append(&id, full_run("r1", "i1", "hi")).unwrap();
    let before = store.card(&id).unwrap().unwrap();
    assert_eq!(
        before.latest_answer_excerpt.as_str(),
        "answer to hi",
        "precondition: the run's answer already set the excerpt"
    );

    let (_, rx) = store.subscribe_cards(None);
    let appended = store.append(&id, vec![notified("answer to hi")]).unwrap();
    let seq = appended.lines.last().unwrap().seq;

    match rx.try_recv() {
        Ok(CardUpdate::Changed(card)) => {
            assert_eq!(card.id, id);
            assert_eq!(
                card.applied_seq, seq,
                "announced after the notification line"
            );
            assert!(card.card_seq > before.card_seq);
        }
        other => panic!("user.notified announced no card: {other:?}"),
    }
}

#[test]
fn a_line_that_changes_nothing_on_the_card_still_stays_quiet() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("thr_quiet");
    store
        .create_thread(Some(id.clone()), created("Quiet", "/repo"))
        .unwrap();
    store.append(&id, vec![renamed("Same")]).unwrap();
    let (_, rx) = store.subscribe_cards(None);
    store.append(&id, vec![renamed("Same")]).unwrap();
    assert!(rx.try_recv().is_err(), "an unchanged card is not announced");
}
