//! C5-34: ThreadCard.createdAt and ThreadCard.latestUserMessageAt (M-B, the mobile list).
use goat2_contracts::*;

/// Cards and checkpoints written before C5-34 read with neither field, and a card without them
/// writes no key, so today's bytes are unchanged.
#[test]
fn older_cards_read_without_the_new_times_and_write_the_same_bytes() {
    let text = include_str!("fixtures/card_file/example.json");
    let file: CardFile = serde_json::from_str(text).unwrap();
    assert!(file.card.created_at.is_none());
    assert!(file.card.latest_user_message_at.is_none());
    let out = serde_json::to_string(&file).unwrap();
    assert!(!out.contains("createdAt"), "{out}");
    assert!(!out.contains("latestUserMessageAt"), "{out}");
    // Byte for byte against the fixture in canonical (compact) form.
    let canonical =
        serde_json::to_string(&serde_json::from_str::<CardFile>(text).unwrap()).unwrap();
    let original: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&canonical).unwrap(),
        original
    );
    assert_eq!(out, canonical);
}

#[test]
fn both_times_are_checked_timestamps() {
    let card: ThreadCard = serde_json::from_str(include_str!(
        "fixtures/thread_card/created_and_latest_user_message_at.json"
    ))
    .unwrap();
    assert_eq!(
        card.created_at.as_ref().map(|t| t.0.as_str()),
        Some("2026-11-28T09:00:00Z")
    );
    assert_eq!(
        card.latest_user_message_at.as_ref().map(|t| t.0.as_str()),
        Some("2026-11-28T09:59:30Z")
    );
}

/// A calendar date that does not exist is refused by serde (the schema pattern checks the shape
/// only).
#[test]
fn an_impossible_date_is_refused_by_serde() {
    for key in ["createdAt", "latestUserMessageAt"] {
        let mut card: serde_json::Value = serde_json::from_str(include_str!(
            "fixtures/thread_card/created_and_latest_user_message_at.json"
        ))
        .unwrap();
        card[key] = "2026-02-30T07:30:00Z".into();
        assert!(serde_json::from_value::<ThreadCard>(card).is_err(), "{key}");
    }
}
