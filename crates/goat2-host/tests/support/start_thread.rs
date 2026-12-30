//! The `start_thread` frame that opens most tests, sent as a person's window sends it.

use goat2_contracts::ClientFrame;
use serde_json::{Value, json};

/// Starts a person's thread titled `key` on the fake Codex engine in `/tmp`. `fields` adds to or replaces
/// these wire fields. A null leaves a field out.
pub fn start_thread(key: &str, fields: Value) -> ClientFrame {
    let mut frame = json!({
        "type": "start_thread", "reqId": "start", "clientRequestId": key, "kind": "user", "title": key,
        "modelSelection": {"instanceId": "codex", "model": "test-model"}, "cwd": "/tmp"
    });
    let wire = frame.as_object_mut().unwrap();
    wire.extend(fields.as_object().unwrap().clone());
    wire.retain(|_, value| !value.is_null());
    serde_json::from_value(frame).unwrap()
}
