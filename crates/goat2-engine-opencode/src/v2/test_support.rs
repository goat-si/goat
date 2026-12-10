//! Test doubles for the OpenCode 2 backend: a [RecordingSink] that records every event as the
//! helper's JSON event line (`apps/engine-helper/PROTOCOL.md`), so assertions read like the TS tests.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{
    ContentStreamKind, InputId, RequestKind, ThreadTokenUsageSnapshot, TurnItemStatus,
};
use goat2_engine_api::{SteerStatus, TurnOutcome};
use serde_json::{Value, json};

use crate::seam::{LogLevel, Sink};

#[derive(Default)]
pub(crate) struct RecordingSink {
    events: Mutex<Vec<Value>>,
    failures: Mutex<Vec<String>>,
    logs: Mutex<Vec<(LogLevel, String)>>,
    secrets: Mutex<Vec<String>>,
}

fn to_json<T: serde::Serialize>(value: T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

impl RecordingSink {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn push(&self, event: Value) {
        self.events.lock().unwrap().push(event);
    }

    pub(crate) fn events(&self) -> Vec<Value> {
        self.events.lock().unwrap().clone()
    }

    pub(crate) fn failures(&self) -> Vec<String> {
        self.failures.lock().unwrap().clone()
    }

    pub(crate) fn logs(&self) -> Vec<(LogLevel, String)> {
        self.logs.lock().unwrap().clone()
    }

    pub(crate) fn secrets(&self) -> Vec<String> {
        self.secrets.lock().unwrap().clone()
    }

    /// Events of one type.
    pub(crate) fn of(&self, kind: &str) -> Vec<Value> {
        self.events()
            .into_iter()
            .filter(|event| event["type"] == kind)
            .collect()
    }

    /// How many events satisfy `predicate`.
    pub(crate) fn count(&self, predicate: impl Fn(&Value) -> bool) -> usize {
        self.events()
            .iter()
            .filter(|event| predicate(event))
            .count()
    }

    /// Index of the first event satisfying `predicate`.
    pub(crate) fn position(&self, predicate: impl Fn(&Value) -> bool) -> Option<usize> {
        self.events().iter().position(predicate)
    }

    /// All `text_delta` texts joined.
    pub(crate) fn text(&self) -> String {
        self.of("text_delta")
            .iter()
            .filter_map(|event| event["text"].as_str().map(str::to_owned))
            .collect()
    }

    /// The `text_delta` texts one by one.
    pub(crate) fn texts(&self) -> Vec<String> {
        self.of("text_delta")
            .iter()
            .filter_map(|event| event["text"].as_str().map(str::to_owned))
            .collect()
    }

    /// `turn_finished` outcome types in order.
    pub(crate) fn finished(&self) -> Vec<String> {
        self.of("turn_finished")
            .iter()
            .filter_map(|event| event["outcome"]["type"].as_str().map(str::to_owned))
            .collect()
    }

    /// Wait (bounded) until `predicate` holds over the recorded events; false on timeout.
    pub(crate) async fn wait_until(&self, predicate: impl Fn(&RecordingSink) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < deadline {
            if predicate(self) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        predicate(self)
    }
}

impl Sink for RecordingSink {
    fn text_delta(&self, turn_id: &str, item_id: &str, text: &str) {
        self.push(
            json!({"type": "text_delta", "turnId": turn_id, "itemId": item_id, "text": text}),
        );
    }
    fn content_delta(&self, turn_id: &str, item_id: &str, kind: ContentStreamKind, text: &str) {
        self.push(json!({"type": "content_delta", "turnId": turn_id, "itemId": item_id, "streamKind": to_json(kind), "text": text}));
    }
    fn item_completed(&self, turn_id: &str, item: Value, locator: Option<(String, String)>) {
        let locator = locator.map(|(turn, item)| json!({"turnId": turn, "itemId": item}));
        self.push(
            json!({"type": "item_completed", "turnId": turn_id, "item": item, "locator": locator}),
        );
    }
    fn request_opened(
        &self,
        turn_id: &str,
        key: &str,
        item_id: Option<&str>,
        kind: RequestKind,
        summary: &str,
        item: Option<Value>,
    ) {
        self.push(json!({"type": "request_opened", "turnId": turn_id, "key": key, "itemId": item_id, "kind": to_json(kind), "summary": summary, "item": item}));
    }
    fn request_closed(&self, key: &str) {
        self.push(json!({"type": "request_closed", "key": key}));
    }
    fn session_request_opened(
        &self,
        key: &str,
        item_id: Option<&str>,
        kind: RequestKind,
        summary: &str,
        item: Option<Value>,
    ) {
        self.push(json!({"type": "session_request_opened", "key": key, "itemId": item_id, "kind": to_json(kind), "summary": summary, "item": item}));
    }
    fn continuation_requested(&self, key: &str, text: &str) {
        self.push(json!({"type": "continuation_requested", "key": key, "text": text}));
    }
    fn continuation_withdrawn(&self, key: &str) {
        self.push(json!({"type": "continuation_withdrawn", "key": key}));
    }
    fn auth_required(
        &self,
        turn_id: Option<&str>,
        url: Option<&str>,
        message: &str,
        key: Option<&str>,
    ) {
        self.push(json!({"type": "auth_required", "turnId": turn_id, "url": url, "message": message, "key": key}));
    }
    fn token_usage(&self, turn_id: Option<&str>, usage: ThreadTokenUsageSnapshot) {
        self.push(json!({"type": "token_usage", "turnId": turn_id, "usage": to_json(usage)}));
    }
    fn subagent_update(
        &self,
        turn_id: Option<&str>,
        subagent_id: &str,
        status: TurnItemStatus,
        title: Option<&str>,
        progress: Option<&str>,
    ) {
        self.push(json!({"type": "subagent_update", "turnId": turn_id, "subagentId": subagent_id, "status": to_json(status), "title": title, "progress": progress}));
    }
    fn turn_finished(&self, turn_id: &str, outcome: TurnOutcome) {
        let outcome = match outcome {
            TurnOutcome::Done => json!({"type": "done"}),
            TurnOutcome::Interrupted => json!({"type": "interrupted"}),
            TurnOutcome::Failed { reason } => json!({"type": "failed", "reason": reason}),
        };
        self.push(json!({"type": "turn_finished", "turnId": turn_id, "outcome": outcome}));
    }
    fn steer_updated(&self, turn_id: &str, input_ids: Vec<InputId>, status: SteerStatus) {
        let status = match status {
            SteerStatus::Completed => json!({"type": "completed"}),
            SteerStatus::Cancelled { reason } => json!({"type": "cancelled", "reason": reason}),
        };
        self.push(json!({"type": "steer_updated", "turnId": turn_id, "inputIds": to_json(input_ids), "status": status}));
    }
    fn exited(&self, reason: &str) {
        self.failures.lock().unwrap().push(reason.to_owned());
    }
    fn log(&self, level: LogLevel, message: &str) {
        self.logs.lock().unwrap().push((level, message.to_owned()));
    }
    fn add_secrets(&self, secrets: &[String]) {
        self.secrets.lock().unwrap().extend(secrets.iter().cloned());
    }
    fn now(&self) -> String {
        "2026-01-01T00:00:00Z".into()
    }
}
