//! mark_read_many holds 1 to MARK_READ_MANY_MAX entries and refuses anything it does not know.

use goat2_contracts::ClientFrame;
use goat2_contracts::limits::MARK_READ_MANY_MAX;
use serde_json::{Value, json};

fn frame(entries: Vec<Value>) -> Value {
    json!({"type": "mark_read_many", "reqId": "r", "clientRequestId": "c", "entries": entries})
}

fn entries(n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| json!({"threadId": format!("t{i}"), "seq": i}))
        .collect()
}

fn accepted(value: Value) -> bool {
    serde_json::from_value::<ClientFrame>(value).is_ok()
}

#[test]
fn the_batch_is_bounded() {
    assert_eq!(MARK_READ_MANY_MAX, 500);
    assert!(!accepted(frame(entries(0))));
    assert!(accepted(frame(entries(1))));
    assert!(accepted(frame(entries(MARK_READ_MANY_MAX))));
    assert!(!accepted(frame(entries(MARK_READ_MANY_MAX + 1))));
}

#[test]
fn an_entry_is_closed_and_needs_a_seq() {
    assert!(!accepted(frame(vec![json!({"threadId": "t"})])));
    assert!(!accepted(frame(vec![
        json!({"threadId": "t", "seq": 1, "extra": true})
    ])));
}
