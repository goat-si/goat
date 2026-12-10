use std::sync::{Arc, Mutex};

use goat2_contracts::{
    ContentStreamKind, InputId, RequestKind, ThreadTokenUsageSnapshot, TurnItemStatus,
};
use goat2_engine_api::{SteerStatus, TurnOutcome};
use serde_json::{Value, json};

use super::Projection;
use crate::seam::{LogLevel, Sink};

#[derive(Default)]
struct RecordingSink {
    records: Mutex<Vec<Value>>,
}

impl Sink for RecordingSink {
    fn text_delta(&self, turn: &str, id: &str, text: &str) {
        self.records
            .lock()
            .unwrap()
            .push(json!({"kind":"text","turn":turn,"id":id,"text":text}));
    }
    fn content_delta(&self, turn: &str, id: &str, _: ContentStreamKind, text: &str) {
        self.records
            .lock()
            .unwrap()
            .push(json!({"kind":"reasoning","turn":turn,"id":id,"text":text}));
    }
    fn item_completed(&self, _: &str, item: Value, _: Option<(String, String)>) {
        self.records.lock().unwrap().push(item);
    }
    fn request_opened(
        &self,
        _: &str,
        _: &str,
        _: Option<&str>,
        _: RequestKind,
        _: &str,
        _: Option<Value>,
    ) {
    }
    fn request_closed(&self, _: &str) {}
    fn session_request_opened(
        &self,
        _: &str,
        _: Option<&str>,
        _: RequestKind,
        _: &str,
        _: Option<Value>,
    ) {
    }
    fn continuation_requested(&self, _: &str, _: &str) {}
    fn continuation_withdrawn(&self, _: &str) {}
    fn auth_required(&self, _: Option<&str>, _: Option<&str>, _: &str, _: Option<&str>) {}
    fn token_usage(&self, _: Option<&str>, usage: ThreadTokenUsageSnapshot) {
        self.records
            .lock()
            .unwrap()
            .push(json!({"kind":"usage","value":usage}));
    }
    fn subagent_update(
        &self,
        _: Option<&str>,
        _: &str,
        _: TurnItemStatus,
        _: Option<&str>,
        _: Option<&str>,
    ) {
    }
    fn turn_finished(&self, _: &str, _: TurnOutcome) {}
    fn steer_updated(&self, _: &str, _: Vec<InputId>, _: SteerStatus) {}
    fn exited(&self, _: &str) {}
    fn log(&self, _: LogLevel, _: &str) {}
    fn now(&self) -> String {
        "2026-01-01T00:00:00Z".into()
    }
}

#[test]
fn streams_deduplicates_and_completes_text_on_stable_ids() {
    let sink = Arc::new(RecordingSink::default());
    let mut projection = Projection::new(sink.clone(), "turn".into());
    let event = |id, kind, data| json!({"id":id,"type":kind,"data":data});
    let first = event(
        "e1",
        "session.text.delta",
        json!({"assistantMessageID":"m","ordinal":0,"delta":"hello"}),
    );
    assert!(projection.handle_text(&first).unwrap());
    assert!(projection.handle_text(&first).unwrap());
    assert!(
        projection
            .handle_text(&event(
                "e2",
                "session.text.ended",
                json!({"assistantMessageID":"m","ordinal":0,"text":"hello world"})
            ))
            .unwrap()
    );
    projection.finish_text().unwrap();
    let records = sink.records.lock().unwrap();
    assert_eq!(records.len(), 3);
    assert_eq!(
        records[0],
        json!({"kind":"text","turn":"turn","id":"m:text:0","text":"hello"})
    );
    assert_eq!(records[1]["text"], " world");
    assert_eq!(records[2]["text"], "hello world");
    assert_eq!(records[2]["id"], "m:text:0");
}

#[test]
fn recovery_rejects_conflicting_completed_text() {
    let sink = Arc::new(RecordingSink::default());
    let mut projection = Projection::new(sink, "turn".into());
    projection
        .recover_text("m", true, 0, "first", true)
        .unwrap();
    assert!(
        projection
            .recover_text("m", true, 0, "different", true)
            .is_err()
    );
}

#[test]
fn compaction_clears_prior_usage_and_reports_new_usage() {
    let sink = Arc::new(RecordingSink::default());
    let mut projection = Projection::new(sink.clone(), "turn".into());
    let event = |id, kind, data| json!({"id":id,"type":kind,"data":data});
    let tokens = json!({"input":10,"output":3,"reasoning":2,"cache":{"read":4,"write":5}});
    projection
        .handle(&event("s1", "session.step.ended", json!({"tokens":tokens})))
        .unwrap();
    projection
        .handle(&event("evt_c", "session.compaction.started", json!({})))
        .unwrap();
    projection
        .handle(&event(
            "s2",
            "session.compaction.ended",
            json!({"text":"summary"}),
        ))
        .unwrap();
    projection.finish(Some(100), false).unwrap();
    let records = sink.records.lock().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["type"], "compaction");
    assert_eq!(records[0]["status"], "completed");
    assert_eq!(records[0]["summary"], "summary");
    drop(records);
    projection
        .handle(&event(
            "s3",
            "session.step.ended",
            json!({"tokens":{"input":2,"output":1,"reasoning":0,"cache":{"read":1,"write":0}}}),
        ))
        .unwrap();
    projection.finish(Some(100), false).unwrap();
    let records = sink.records.lock().unwrap();
    assert_eq!(records[1]["kind"], "usage");
    assert_eq!(records[1]["value"]["usedTokens"], 4);
    assert_eq!(records[1]["value"]["maxTokens"], 100);
}

#[test]
fn recovered_compaction_replay_must_match() {
    let sink = Arc::new(RecordingSink::default());
    let mut projection = Projection::new(sink, "turn".into());
    projection.recover_compaction("msg_c", 0, "completed", Some("original"));
    assert!(
        projection
            .handle(&json!({"id":"evt_c","type":"session.compaction.started","data":{}}))
            .unwrap()
    );
    assert!(
        projection
            .handle(
                &json!({"id":"end","type":"session.compaction.ended","data":{"text":"different"}})
            )
            .is_err()
    );
}
