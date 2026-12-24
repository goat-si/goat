//! `ThreadCard.needsYou.requestId`: optional, additive to the frozen v1 card, never an escalation's.

use goat2_contracts::{NeedsYou, RequestId, ThreadCard};
use serde_json::{Value, json};

const WITH_ID: &str = include_str!("fixtures/thread_card/needs_you_request_id.json");

#[test]
fn needs_you_round_trips_with_and_without_the_id() {
    let with = json!({"kind":"approval","summary":"Run it","requestId":"req-1"});
    let read: NeedsYou = serde_json::from_value(with.clone()).unwrap();
    assert_eq!(read.request_id, Some(RequestId::new("req-1")));
    assert_eq!(serde_json::to_value(&read).unwrap(), with);

    // An older host's card: no id, and none is written back.
    let without = json!({"kind":"approval","summary":"Run it"});
    let read: NeedsYou = serde_json::from_value(without.clone()).unwrap();
    assert_eq!(read.request_id, None);
    assert_eq!(serde_json::to_value(&read).unwrap(), without);
}

#[test]
fn a_card_with_the_id_round_trips() {
    let original: Value = serde_json::from_str(WITH_ID).unwrap();
    let card: ThreadCard = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(
        card.needs_you.as_ref().unwrap().request_id,
        Some(RequestId::new("resend:run-1"))
    );
    assert_eq!(serde_json::to_value(&card).unwrap(), original);
}

/// Owner decision 2026-12-23: full-access escalations are answered only on the machine that asks.
#[test]
fn an_escalation_id_is_never_shared() {
    let escalation = format!("escalation_{}", "a".repeat(64));
    assert_eq!(
        NeedsYou::shared_request_id(&escalation.as_str().into()),
        None
    );
    // A repeat attempt, and a malformed one.
    assert_eq!(
        NeedsYou::shared_request_id(&format!("{escalation}_2").into()),
        None
    );
    assert_eq!(NeedsYou::shared_request_id(&"escalation_x".into()), None);
    assert_eq!(
        NeedsYou::shared_request_id(&"req-1".into()),
        Some("req-1".into())
    );
}
