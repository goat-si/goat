//! C5-25: ThreadCard.activeRunStartedAt and Fold.activeRunStartedAt (lane F's "Working 3m").
use goat2_contracts::*;

/// Cards and checkpoints written before C5-25 read with no start time, and a card without one
/// writes no key, so today's bytes are unchanged.
#[test]
fn older_cards_and_folds_read_without_a_start_time() {
    let file: CardFile =
        serde_json::from_str(include_str!("fixtures/card_file/example.json")).unwrap();
    assert!(file.card.active_run_started_at.is_none());
    assert!(file.fold.active_run_started_at.is_none());
    assert!(
        !serde_json::to_string(&file)
            .unwrap()
            .contains("activeRunStartedAt")
    );
}

/// The start time is an RFC 3339 timestamp, checked by serde on read.
#[test]
fn the_start_time_is_a_checked_timestamp() {
    let card: ThreadCard = serde_json::from_str(include_str!(
        "fixtures/thread_card/active_run_started_at.json"
    ))
    .unwrap();
    assert_eq!(
        card.active_run_started_at.as_ref().map(|t| t.0.as_str()),
        Some("2026-11-30T07:30:00Z")
    );
}

/// A calendar date that does not exist is refused by serde (the schema pattern checks the shape
/// only).
#[test]
fn an_impossible_date_is_refused_by_serde() {
    let mut card: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/thread_card/active_run_started_at.json"
    ))
    .unwrap();
    card["activeRunStartedAt"] = "2026-02-30T07:30:00Z".into();
    assert!(serde_json::from_value::<ThreadCard>(card).is_err());
}
