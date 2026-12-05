use goat2_contracts::ThreadCard;
use serde_json::{Value, json};

#[test]
fn card_goal_survives_serialization() {
    let mut card: Value =
        serde_json::from_str(include_str!("fixtures/thread_card/example.json")).unwrap();
    card["goal"] = json!({"objective":"Ship", "status":"active", "tokensUsed":5, "tokenBudget":null, "timeUsedSeconds":3});
    let parsed: ThreadCard = serde_json::from_value(card.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap()["goal"], card["goal"]);
}

#[test]
fn goal_event_requires_explicit_clear_and_safe_counts() {
    use goat2_contracts::LogLine;
    let base = json!({"v":1,"seq":2,"at":"2026-12-02T00:00:01Z","type":"goal.updated"});
    assert!(serde_json::from_value::<LogLine>(base.clone()).is_err());
    let mut clear = base.clone();
    clear["goal"] = Value::Null;
    assert!(serde_json::from_value::<LogLine>(clear).is_ok());
    let mut invalid = base;
    invalid["goal"] =
        json!({"objective":"Ship","status":"active","tokensUsed":9007199254740992_u64});
    assert!(serde_json::from_value::<LogLine>(invalid).is_err());
}
