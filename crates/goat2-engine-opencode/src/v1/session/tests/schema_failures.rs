//! A step that ends because the model could not satisfy its output schema, and what an empty
//! reasoning delta means. Also a retry the account cannot pay for.

use serde_json::{Value, json};

use super::*;

impl Harness {
    async fn finish_step(&self, id: &str, message: &str, reason: Value) {
        let session = self.engine_ref();
        let mut part = json!({"id": id, "sessionID": session, "messageID": message, "type": "step-finish", "cost": 0, "tokens": {"input": 1, "output": 1, "reasoning": 0, "cache": {"read": 0, "write": 0}}});
        for (key, value) in reason.as_object().unwrap() {
            part[key] = value.clone();
        }
        self.send(
            "message.part.updated",
            json!({"sessionID": session, "part": part}),
        )
        .await;
    }

    async fn answer(&self, id: &str, parent: &str) {
        let session = self.engine_ref();
        self.send("message.updated", json!({"sessionID": session, "info": {"id": id, "sessionID": session, "role": "assistant", "parentID": parent, "time": {}}})).await;
    }

    async fn stream(&self, id: &str, message: &str, kind: &str, text: &str) {
        let session = self.engine_ref();
        self.send("message.part.updated", json!({"sessionID": session, "part": {"id": id, "sessionID": session, "messageID": message, "type": kind, "text": text}})).await;
    }

    async fn stream_delta(&self, id: &str, message: &str, delta: &str) {
        self.send("message.part.delta", json!({"sessionID": self.engine_ref(), "messageID": message, "partID": id, "field": "text", "delta": delta})).await;
    }
}

fn reason_of(outcome: TurnOutcome) -> String {
    match outcome {
        TurnOutcome::Failed { reason } => reason,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_schema_failure_fails_the_turn_with_its_own_error() {
    for (key, partial, says) in [
        ("reason", false, "Send the message again"),
        ("rawFinish", true, "Ask it to continue"),
    ] {
        let h = start().await;
        h.turn("hold").await;
        h.busy().await;
        h.answer("a1", &h.last_prompt_id()).await;
        if partial {
            h.stream("t1", "a1", "text", "Half an ans").await;
        }
        let mut reason = json!({"reason": "unknown"});
        reason[key] = json!("schema_enforcement_failed");
        h.finish_step("s1", "a1", reason).await;
        h.idle().await;
        let reason = reason_of(h.sink.finished().await);
        assert!(reason.contains("required output schema"), "{reason}");
        assert!(reason.contains(says), "{reason}");
        let failure = &h.sink.items("error")[0]["failure"];
        assert_eq!(failure["class"], "validation_error");
        assert_eq!(failure["code"], "schema_enforcement_failed");
        assert_eq!(failure["retryable"], true);
        assert_eq!(
            h.sink.items("assistant_message").len(),
            usize::from(partial)
        );
        h.shutdown().await;
    }
}

#[tokio::test]
async fn a_step_that_ended_with_an_error_never_ends_the_turn_as_done() {
    let h = start().await;
    h.turn("hold").await;
    h.busy().await;
    h.answer("a1", &h.last_prompt_id()).await;
    h.finish_step("s1", "a1", json!({"reason": "error"})).await;
    h.idle().await;
    let reason = reason_of(h.sink.finished().await);
    assert!(
        reason.contains("ended its answer with an error"),
        "{reason}"
    );
    let failure = &h.sink.items("error")[0]["failure"];
    assert_eq!(failure["class"], "provider_error");
    assert_eq!(failure["code"], Value::Null);
    h.shutdown().await;
}

#[tokio::test]
async fn only_the_turns_last_own_step_decides() {
    for scenario in ["recovered", "foreign", "next step open"] {
        let h = start().await;
        h.turn("hold").await;
        h.busy().await;
        let parent = if scenario == "foreign" {
            "someone-else".to_owned()
        } else {
            h.last_prompt_id()
        };
        let failed = json!({"reason": "schema_enforcement_failed"});
        h.finish_step("s1", "a1", failed).await;
        h.answer("a1", &parent).await;
        match scenario {
            "recovered" => {
                h.answer("a2", &parent).await;
                h.finish_step("s2", "a2", json!({"reason": "stop"})).await;
            }
            "next step open" => {
                let session = h.engine_ref();
                h.answer("a2", &parent).await;
                h.send("message.part.updated", json!({"sessionID": session, "part": {"id": "s2", "sessionID": session, "messageID": "a2", "type": "step-start"}})).await;
            }
            _ => {}
        }
        h.idle().await;
        assert_eq!(h.sink.finished().await, TurnOutcome::Done, "{scenario}");
        assert!(h.sink.items("error").is_empty(), "{scenario}");
        h.shutdown().await;
    }
}

#[tokio::test]
async fn a_person_who_stops_the_turn_still_stopped_it() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.busy().await;
    h.answer("a1", &h.last_prompt_id()).await;
    h.finish_step("s1", "a1", json!({"reason": "schema_enforcement_failed"}))
        .await;
    h.session.interrupt(&turn).await.unwrap();
    assert_eq!(h.sink.finished().await, TurnOutcome::Interrupted);
    assert!(h.sink.items("error").is_empty());
    h.shutdown().await;
}

#[tokio::test]
async fn an_empty_reasoning_delta_is_a_sign_of_life_and_a_replayed_part_is_not() {
    let h = start().await;
    h.turn("hold").await;
    h.busy().await;
    h.answer("a1", &h.last_prompt_id()).await;
    h.stream("r1", "a1", "reasoning", "").await;
    h.stream("t1", "a1", "text", "").await;
    let signs = || {
        h.sink.count(|event| {
            matches!(event, Ev::Content { item, kind, text, .. }
                if item == "r1" && *kind == ContentStreamKind::ReasoningText && text.is_empty())
        })
    };
    assert_eq!(signs(), 0, "a part snapshot is no delta");
    h.stream_delta("r1", "a1", "").await;
    h.stream_delta("r1", "a1", "").await;
    assert_eq!(signs(), 2);
    // The role again replays the stored parts: nothing new was said.
    h.answer("a1", &h.last_prompt_id()).await;
    h.stream("r1", "a1", "reasoning", "").await;
    h.stream_delta("t1", "a1", "").await;
    assert_eq!(signs(), 2);
    assert_eq!(h.sink.count(|event| matches!(event, Ev::Text { .. })), 0);
    h.shutdown().await;
}

#[tokio::test]
async fn only_a_retry_the_account_cannot_pay_for_is_reported() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.busy().await;
    for status in [
        json!({"type": "retry", "attempt": 1, "message": "Rate limit reached. Add a payment method.", "next": 1}),
        json!({"type": "retry", "attempt": 2, "message": "x", "next": 1, "statusCode": 402}),
    ] {
        h.send(
            "session.status",
            json!({"sessionID": h.engine_ref(), "status": status}),
        )
        .await;
    }
    let retries: Vec<_> = h
        .sink
        .events()
        .into_iter()
        .filter_map(|event| match event {
            Ev::Retry { turn, code } => Some((turn, code)),
            _ => None,
        })
        .collect();
    assert_eq!(retries, [(turn, Some("payment_required".to_owned()))]);
    h.shutdown().await;
}

#[tokio::test]
async fn an_error_event_that_names_the_failure_is_typed_and_knows_earlier_work() {
    for (worked, says) in [
        (false, "Send the message again"),
        (true, "Ask it to continue"),
    ] {
        let h = start().await;
        h.turn("hold").await;
        h.busy().await;
        let session = h.engine_ref();
        if worked {
            // An earlier step ran a tool; the failing one said nothing yet.
            h.answer("a1", &h.last_prompt_id()).await;
            h.send("message.part.updated", json!({"sessionID": session, "part": {"id": "t1", "sessionID": session, "messageID": "a1", "type": "tool", "callID": "c1", "tool": "bash", "state": {"status": "completed", "input": {"command": "make deploy"}, "output": "", "title": "x", "time": {"start": 1, "end": 2}}}})).await;
            h.answer("a2", &h.last_prompt_id()).await;
        }
        h.send("session.error", json!({"sessionID": session, "error": {"name": "UnknownError", "data": {"message": "SECRET: the model stopped (schema_enforcement_failed)"}}})).await;
        let reason = reason_of(h.sink.finished().await);
        assert!(reason.contains(says), "{reason}");
        let errors = h.sink.items("error");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0]["failure"]["code"], "schema_enforcement_failed");
        assert!(!errors[0].to_string().contains("SECRET"));
        h.shutdown().await;
    }
}
