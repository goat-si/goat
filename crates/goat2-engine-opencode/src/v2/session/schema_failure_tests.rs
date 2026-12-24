//! A step or execution that ends because the model could not satisfy its output schema, and what an
//! empty reasoning delta means. Also a retry the account cannot pay for.

use serde_json::{Value, json};

use super::fake::{Fake, input, settings, tick};
use super::session_tests::{me, open, status, steer_status, turn_id};
use crate::seam::Backend;
use crate::v2::test_support::RecordingSink;

fn step(finish: Value) -> Value {
    let mut data = json!({"sessionID": me(), "assistantMessageID": "m"});
    for (key, value) in finish.as_object().unwrap() {
        data[key] = value.clone();
    }
    data
}

fn failure(sink: &RecordingSink) -> Option<Value> {
    sink.of("item_completed")
        .into_iter()
        .find(|e| e["item"]["type"] == "error")
        .map(|e| e["item"]["failure"].clone())
}

fn end(sink: &RecordingSink) -> Value {
    sink.of("turn_finished")[0]["outcome"].clone()
}

#[tokio::test]
async fn a_schema_failure_fails_the_turn_with_its_own_error() {
    let named = "schema_enforcement_failed";
    for (name, partial, step_end, execution_error) in [
        ("finish", false, json!({"finish": named}), None),
        (
            "raw finish",
            true,
            json!({"finish": "unknown", "rawFinish": named}),
            None,
        ),
        (
            "code behind a type",
            false,
            json!({"finish": "error"}),
            Some(json!({"type": "provider", "code": named, "message": "SECRET text"})),
        ),
        (
            "text",
            true,
            json!({"finish": "error"}),
            Some(json!({"type": "unknown", "message": format!("SECRET ({named}); try again")})),
        ),
        (
            "step beside a generic error",
            false,
            json!({"finish": named}),
            Some(json!({"type": "unknown", "message": "SECRET"})),
        ),
    ] {
        let fake = Fake::new().await;
        let (sink, session) = open(&fake).await;
        assert_eq!(
            status(&session.start_turn(input("i", "hold"), settings()).await),
            "accepted"
        );
        tick().await;
        fake.emit("session.execution.started", json!({"sessionID": me()}));
        if partial {
            fake.emit("session.text.delta", json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "delta": "Half"}));
        }
        fake.emit("session.step.ended", step(step_end));
        match execution_error {
            Some(error) => fake.emit(
                "session.execution.failed",
                json!({"sessionID": me(), "error": error}),
            ),
            None => fake.emit("session.execution.succeeded", json!({"sessionID": me()})),
        }
        assert!(
            sink.wait_until(|s| !s.finished().is_empty()).await,
            "{name}"
        );
        let outcome = end(&sink);
        let reason = outcome["reason"].as_str().unwrap_or_default();
        assert_eq!(outcome["type"], "failed", "{name}");
        assert!(
            reason.contains("required output schema"),
            "{name}: {reason}"
        );
        let says = if partial {
            "Ask it to continue"
        } else {
            "Send the message again"
        };
        assert!(reason.contains(says), "{name}: {reason}");
        let failure = failure(&sink).unwrap();
        assert_eq!(failure["class"], "validation_error", "{name}");
        assert_eq!(failure["code"], named, "{name}");
        assert_eq!(failure["retryable"], true, "{name}");
        assert!(!format!("{:?}", sink.events()).contains("SECRET"), "{name}");
        session.shutdown().await;
    }
}

#[tokio::test]
async fn a_step_that_a_steer_moved_past_never_fails_the_turn() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    tick().await;
    assert_eq!(
        steer_status(&session.steer(&turn, input("s", "more")).await),
        "accepted"
    );
    let steer = fake.calls_of("session.prompt").last().unwrap()["id"].clone();
    fake.emit(
        "session.step.ended",
        step(json!({"finish": "schema_enforcement_failed"})),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit(
        "session.inbox.delivered",
        json!({"sessionID": me(), "inboxID": steer}),
    );
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit("session.step.ended", step(json!({"finish": "stop"})));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
    assert_eq!(end(&sink)["type"], "done", "{:?}", sink.events());
    assert!(failure(&sink).is_none());
    session.shutdown().await;
}

#[tokio::test]
async fn an_empty_reasoning_delta_is_a_sign_of_life() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    session.start_turn(input("i", "hold"), settings()).await;
    tick().await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    let part = |text: Value| {
        let mut data = json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0});
        if !text.is_null() {
            data["delta"] = text;
        }
        data
    };
    fake.emit("session.reasoning.started", part(Value::Null));
    fake.emit("session.reasoning.delta", part(json!("")));
    fake.emit("session.text.delta", part(json!("")));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
    let deltas = sink.of("content_delta");
    assert_eq!(deltas.len(), 1, "{deltas:?}");
    assert_eq!(deltas[0]["text"], "");
    assert_eq!(deltas[0]["streamKind"], "reasoning_text");
    assert!(sink.texts().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn only_a_retry_the_account_cannot_pay_for_is_reported() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    session.start_turn(input("i", "hold"), settings()).await;
    tick().await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    let unpaid = json!({"type": "provider", "code": "insufficient_quota", "message": "SECRET"});
    fake.emit("session.step.failed", step(json!({"error": unpaid})));
    fake.emit("session.execution.retrying", json!({"sessionID": me(), "error": {"type": "provider", "status": 429, "message": "upgrade your plan"}}));
    fake.emit(
        "session.execution.retrying",
        json!({"sessionID": me(), "attempt": 4, "error": unpaid}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
    let retries = sink.of("provider_retry");
    assert_eq!(retries.len(), 1, "{retries:?}");
    assert_eq!(retries[0]["failure"]["code"], "insufficient_quota");
    assert_eq!(retries[0]["retry"]["attempt"], 4);
    assert!(!format!("{retries:?}").contains("SECRET"));
    session.shutdown().await;
}

#[tokio::test]
async fn a_new_run_and_recovered_history_replace_what_an_older_step_said() {
    use crate::v2::events::Projection;
    let failed = json!({"id": "e1", "type": "session.step.ended", "data": step(json!({"finish": "schema_enforcement_failed"}))});
    let done = goat2_engine_api::TurnOutcome::Done;
    let history =
        |id: &str, finish: Value| json!({"type": "assistant", "id": id, "finish": finish});
    for (name, fails) in [
        ("kept", true),
        ("new run", false),
        ("newer answer", false),
        ("same answer", true),
        ("same answer, read again as good", false),
    ] {
        let sink = RecordingSink::new();
        let mut projection = Projection::new(sink, "turn");
        assert!(projection.handle(&failed).is_ok());
        match name {
            "new run" => projection.begin_run(),
            "newer answer" => {
                projection.recover_step(&[history("m2", json!(null)), history("m", json!(null))]);
            }
            "same answer" => projection.recover_step(&[history("m", json!(null))]),
            "same answer, read again as good" => {
                projection.recover_step(&[history("m", json!("stop"))]);
            }
            _ => {}
        }
        let (outcome, failure) = projection.settle_step_end(done.clone(), false);
        assert_eq!(outcome != done, fails, "{name}");
        assert_eq!(failure.is_some(), fails, "{name}");
    }
}
