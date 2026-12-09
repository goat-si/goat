use super::*;
use goat2_engine_api::TurnOutcome;
use serde_json::json;

#[test]
fn retry_failure_is_cleared_only_by_compaction_with_a_result_and_retry() {
    for (result, will_retry, failed) in [
        (Value::Null, true, true),
        (json!({"summary":"compacted"}), false, true),
        (json!({"summary":"compacted"}), true, false),
    ] {
        let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
        t.translate(
            &json!({"type":"auto_retry_end","success":false,"finalError":"exhausted"}),
            "turn",
        );
        t.translate(
            &json!({"type":"compaction_end","result":result,"willRetry":will_retry}),
            "turn",
        );
        let events = t.translate(&json!({"type":"agent_settled"}), "turn");
        let actual = events
            .iter()
            .find_map(|event| match event {
                EngineEvent::TurnFinished { outcome, .. } => {
                    Some(matches!(outcome, TurnOutcome::Failed { .. }))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(actual, failed, "events: {events:?}");
    }
}

#[test]
fn retries_surface_recovery_failure_and_interruption() {
    for (end, expected) in [
        ("recovered", "done"),
        ("exhausted", "failed"),
        ("interrupted", "interrupted"),
    ] {
        let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
        t.translate(&json!({"type":"auto_retry_start","attempt":1,"maxAttempts":2,"delayMs":10,"errorMessage":"temporary"}), "turn");
        let mut events = Vec::new();
        match end {
            "recovered" => events.extend(t.translate(&json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"ok"}}), "turn")),
            "exhausted" => events.extend(t.translate(&json!({"type":"auto_retry_end","success":false,"finalError":"exhausted","attempt":2}), "turn")),
            _ => t.interrupt(),
        }
        events.extend(t.translate(&json!({"type":"agent_settled"}), "turn"));
        assert!(events.iter().any(|event| matches!(event, EngineEvent::ItemCompleted {item,..} if matches!(item.body, TurnItemBody::Error { retry: Some(_), .. }))));
        let outcome = events.iter().find_map(|event| match event {
            EngineEvent::TurnFinished { outcome, .. } => Some(match outcome {
                TurnOutcome::Done => "done",
                TurnOutcome::Failed { .. } => "failed",
                TurnOutcome::Interrupted => "interrupted",
            }),
            _ => None,
        });
        assert_eq!(outcome, Some(expected));
    }
}

#[test]
fn tool_end_uses_start_arguments_and_reports_failure() {
    let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
    t.translate(&json!({"type":"tool_execution_start","toolCallId":"call","toolName":"bash","args":{"command":"false"}}), "turn");
    let events = t.translate(&json!({"type":"tool_execution_end","toolCallId":"call","isError":true,"result":{"content":[{"type":"text","text":"failed"}]}}), "turn");
    assert!(events.iter().any(|event| matches!(event, EngineEvent::ItemCompleted { item, .. } if item.status == TurnItemStatus::Failed && matches!(&item.body, TurnItemBody::CommandExecution { input, output, .. } if input == "false" && output.as_deref() == Some("failed")))));
}
