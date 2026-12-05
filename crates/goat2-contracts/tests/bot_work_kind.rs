//! S1b: `ThreadCard.botWorkKind` / `thread.created` `botWorkKind` (coding | general) and the
//! `botWorkKind` argument of `thread.start` and `ThreadLaunchMcpInput` (owner decision D5: the
//! Threads list's `Bots · N running` row counts a bot's running coding threads only).
use goat2_contracts::*;
use serde_json::{Value, json};

fn card_base() -> Value {
    serde_json::from_str(include_str!("fixtures/thread_card/example.json")).unwrap()
}

fn created_base() -> Value {
    serde_json::from_str(include_str!("fixtures/log_line/thread_created.json")).unwrap()
}

fn validator<T: schemars::JsonSchema>() -> jsonschema::Validator {
    let schema = serde_json::to_value(schemars::schema_for!(T)).unwrap();
    jsonschema::validator_for(&schema).unwrap()
}

/// Cards and `thread.created` lines written before S1b read as unclassified and write no key, so
/// today's bytes are unchanged and an old card never counts as coding.
#[test]
fn legacy_cards_and_created_lines_stay_unclassified_and_byte_identical() {
    let card = card_base();
    assert!(card.get("botWorkKind").is_none());
    let parsed: ThreadCard = serde_json::from_value(card.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), card);

    let line = created_base();
    let parsed: LogLine = serde_json::from_value(line.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), line);
}

/// Both kinds round-trip on the card and on the `thread.created` line and pass the JSON Schema.
#[test]
fn both_kinds_roundtrip_on_card_and_created_line() {
    let card_schema = validator::<ThreadCard>();
    let line_schema = validator::<LogLine>();
    for kind in ["coding", "general"] {
        let mut card = card_base();
        card["botWorkKind"] = json!(kind);
        let parsed: ThreadCard = serde_json::from_value(card.clone()).unwrap();
        let written = serde_json::to_value(&parsed).unwrap();
        assert_eq!(written["botWorkKind"], json!(kind), "card {kind}");
        assert_eq!(written, card, "card {kind}");
        assert!(card_schema.is_valid(&written), "card schema {kind}");

        let mut line = created_base();
        line["botWorkKind"] = json!(kind);
        let parsed: LogLine = serde_json::from_value(line.clone()).unwrap();
        let written = serde_json::to_value(&parsed).unwrap();
        assert_eq!(written["botWorkKind"], json!(kind), "line {kind}");
        assert_eq!(written, line, "line {kind}");
        assert!(line_schema.is_valid(&written), "line schema {kind}");
    }
}

/// A kind written by a newer build reads (and writes back) unchanged; null is invalid.
#[test]
fn a_future_kind_is_kept_and_null_is_refused() {
    let mut card = card_base();
    card["botWorkKind"] = json!("research");
    let parsed: ThreadCard = serde_json::from_value(card.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(&parsed).unwrap()["botWorkKind"],
        json!("research")
    );

    card["botWorkKind"] = Value::Null;
    assert!(serde_json::from_value::<ThreadCard>(card).is_err());
    let mut line = created_base();
    line["botWorkKind"] = Value::Null;
    assert!(serde_json::from_value::<LogLine>(line).is_err());
}

/// `thread.start` takes `botWorkKind` (closed: coding | general) and writes it back.
#[test]
fn thread_start_takes_a_closed_bot_work_kind() {
    for kind in ["coding", "general"] {
        let input = json!({"task": "work", "botWorkKind": kind});
        let parsed: ThreadStartMcpInput = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&parsed).unwrap()["botWorkKind"],
            json!(kind)
        );
    }
    for bad in [json!("chore"), json!("research"), Value::Null, json!(1)] {
        let input = json!({"task": "work", "botWorkKind": bad});
        assert!(
            serde_json::from_value::<ThreadStartMcpInput>(input).is_err(),
            "{bad}"
        );
    }
    let plain: ThreadStartMcpInput = serde_json::from_value(json!({"task": "work"})).unwrap();
    assert!(
        serde_json::to_value(&plain)
            .unwrap()
            .get("botWorkKind")
            .is_none()
    );
}

/// `ThreadLaunchMcpInput` takes `botWorkKind` the same way.
#[test]
fn thread_launch_input_takes_a_closed_bot_work_kind() {
    for kind in ["coding", "general"] {
        let input = json!({"title": "Work", "botWorkKind": kind});
        let parsed: ThreadLaunchMcpInput = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&parsed).unwrap()["botWorkKind"],
            json!(kind)
        );
    }
    for bad in [json!("chore"), Value::Null] {
        let input = json!({"title": "Work", "botWorkKind": bad});
        assert!(
            serde_json::from_value::<ThreadLaunchMcpInput>(input).is_err(),
            "{bad}"
        );
    }
}
