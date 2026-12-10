use super::*;
use crate::wire::{SystemInit, ToolResult, WireUsage};
use serde_json::json;
fn projection() -> Projection {
    Projection::new(TurnContext {
        thread_id: "thread".into(),
        instance_id: "instance".into(),
        engine_ref: "chat".into(),
        turn_id: "turn".into(),
        ordinal: Arc::new(AtomicU32::new(0)),
    })
}
#[test]
fn ordinals_are_shared_across_turns_but_isolated_between_sessions() {
    let counter = Arc::new(AtomicU32::new(0));
    let make = |ordinal| {
        Projection::new(TurnContext {
            thread_id: "thread".into(),
            instance_id: "instance".into(),
            engine_ref: "chat".into(),
            turn_id: "turn".into(),
            ordinal,
        })
    };
    let ordinal = |p: &mut Projection| {
        let events = p.apply(WireEvent::ToolStarted(call("read", json!({}), None)));
        match &events[0] {
            EngineEvent::ItemStarted { item, .. } => item.ordinal,
            _ => unreachable!(),
        }
    };
    assert_eq!(ordinal(&mut make(counter.clone())), 0);
    assert_eq!(ordinal(&mut make(counter)), 1);
    assert_eq!(ordinal(&mut make(Arc::new(AtomicU32::new(0)))), 0);
}
fn call(name: &str, args: serde_json::Value, result: Option<ToolResult>) -> ToolCall {
    ToolCall {
        call_id: "call".into(),
        wire_kind: "test".into(),
        name: name.into(),
        args,
        result,
    }
}
fn exit() -> TurnEnd {
    TurnEnd::Exited {
        exit_code: Some(0),
        stderr_tail: String::new(),
    }
}
#[test]
fn streaming_switches_and_fallback_are_ordered_without_duplicates() {
    let mut p = projection();
    let a = p.apply(WireEvent::AssistantDelta { text: "Hi".into() });
    assert!(matches!(&a[..], [EngineEvent::TextDelta { text, .. }] if text == "Hi"));
    let b = p.apply(WireEvent::ThinkingDelta {
        text: "think".into(),
    });
    assert!(
        matches!(&b[..], [EngineEvent::ItemCompleted { item, .. }, EngineEvent::ContentDelta { .. }] if matches!(&item.body,TurnItemBody::AssistantMessage { text,.. } if text == "Hi"))
    );
    p.apply(WireEvent::AssistantBuffered { text: "Hi".into() });
    p.apply(WireEvent::Result(ResultEvent {
        result: Some("Hi".into()),
        ..Default::default()
    }));
    let end = p.finish(exit());
    assert!(
        matches!(&end[..], [EngineEvent::ItemCompleted { item, .. }, EngineEvent::TurnFinished { outcome: TurnOutcome::Done, .. }] if matches!(item.body,TurnItemBody::Reasoning { .. }))
    );
    assert!(p.finish(exit()).is_empty());
    let mut p = projection();
    p.apply(WireEvent::AssistantBuffered {
        text: "fallback".into(),
    });
    p.apply(WireEvent::Result(ResultEvent::default()));
    let end = p.finish(exit());
    assert!(
        matches!(&end[..], [EngineEvent::TextDelta { text, .. }, EngineEvent::ItemCompleted { .. }, EngineEvent::TurnFinished { .. }] if text == "fallback")
    );
}
#[test]
fn tools_round_trip_and_incomplete_tools_close() {
    let cases = [
        (
            "shell",
            json!({"command":"false"}),
            json!({"stdout":"out","exitCode":1}),
        ),
        (
            "edit",
            json!({"path":"f"}),
            json!({"diffString":"diff","linesAdded":2}),
        ),
        ("write", json!({"path":"f","fileText":"a\n"}), json!({})),
        ("delete", json!({"path":"f"}), json!({})),
        (
            "updateTodos",
            json!({"todos":[{"content":"step","status":"inProgress"}]}),
            json!({}),
        ),
        (
            "task",
            json!({"prompt":"work"}),
            json!({"resultSuffix":"done"}),
        ),
        ("read", json!({"path":"f"}), json!({"content":"x"})),
        (
            "mcp",
            json!({"server":"s","name":"n","args":{}}),
            json!({"content":[]}),
        ),
    ];
    for (name, args, result) in cases {
        let mut p = projection();
        let events = p.apply(WireEvent::ToolCompleted(call(
            name,
            args,
            Some(ToolResult::Success(result)),
        )));
        let item = events
            .iter()
            .find_map(|e| {
                if let EngineEvent::ItemCompleted { item, .. } = e {
                    Some(item)
                } else {
                    None
                }
            })
            .unwrap();
        let json = serde_json::to_value(item).unwrap();
        let round: goat2_contracts::TurnItem = serde_json::from_value(json).unwrap();
        assert_eq!(round, **item);
        if name == "shell" {
            assert_eq!(item.status, TurnItemStatus::Failed);
        }
    }
    let mut p = projection();
    let started = p.apply(WireEvent::ToolStarted(call(
        "shell",
        json!({"command":"x"}),
        None,
    )));
    assert!(
        matches!(&started[..],[EngineEvent::ItemStarted { item,.. }] if item.status == TurnItemStatus::Running)
    );
    let events = p.finish(TurnEnd::Interrupted);
    assert!(
        matches!(&events[..],[EngineEvent::ItemCompleted { item,.. },EngineEvent::TurnFinished { outcome: TurnOutcome::Interrupted,.. }] if item.status == TurnItemStatus::Interrupted)
    );
}
#[test]
fn failure_auth_limits_usage_and_session_id() {
    for (error, auth) in [("not logged in", true), ("usage limit", false)] {
        let mut p = projection();
        p.apply(WireEvent::SystemInit(SystemInit {
            session_id: Some("session".into()),
            ..Default::default()
        }));
        p.apply(WireEvent::Result(ResultEvent {
            is_error: true,
            error: Some(error.into()),
            usage: Some(WireUsage {
                input_tokens: Some(10),
                output_tokens: Some(2),
                ..Default::default()
            }),
            ..Default::default()
        }));
        assert_eq!(p.session_id(), Some("session"));
        let events = p.finish(exit());
        assert!(
            events
                .iter()
                .any(|e| matches!(e,EngineEvent::TokenUsage { usage,.. } if usage.used_tokens==12))
        );
        assert!(events.iter().any(|e| if auth {
            matches!(e, EngineEvent::AuthRequired { .. })
        } else {
            matches!(e, EngineEvent::UsageLimited { .. })
        }));
        assert!(matches!(
            events.last(),
            Some(EngineEvent::TurnFinished {
                outcome: TurnOutcome::Failed { .. },
                ..
            })
        ));
    }
    let mut p = projection();
    let events = p.finish(exit());
    assert!(
        matches!(events.last(),Some(EngineEvent::TurnFinished { outcome:TurnOutcome::Failed { reason }, .. }) if reason=="Cursor ended the turn without a result.")
    );
}
#[test]
fn write_patch_cap_and_result_fallback() {
    let mut p = projection();
    let events = p.apply(WireEvent::ToolCompleted(call(
        "write",
        json!({"path":"/new", "fileText":"x".repeat(65536)}),
        Some(ToolResult::Success(json!({}))),
    )));
    assert!(
        matches!(&events[..], [EngineEvent::ItemCompleted { item, .. }] if matches!(&item.body, TurnItemBody::FileChange { patch: None, patch_omitted: Some(true), additions: Some(1), .. }))
    );
    p.apply(WireEvent::Result(ResultEvent {
        result: Some("result fallback".into()),
        ..Default::default()
    }));
    let events = p.finish(exit());
    assert!(
        matches!(&events[..], [EngineEvent::TextDelta { text, .. }, EngineEvent::ItemCompleted { .. }, EngineEvent::TurnFinished { .. }] if text == "result fallback")
    );
}
#[test]
fn lost_tool_completion_fails_and_preserves_original_arguments() {
    let mut p = projection();
    p.apply(WireEvent::ToolStarted(call(
        "shell",
        json!({"command":"compile"}),
        None,
    )));
    p.apply(WireEvent::Result(ResultEvent::default()));
    let events = p.finish(exit());
    assert!(
        matches!(&events[..], [EngineEvent::ItemCompleted { item, .. }, EngineEvent::TurnFinished { outcome: TurnOutcome::Done, .. }] if item.status == TurnItemStatus::Failed && matches!(&item.body, TurnItemBody::CommandExecution { input, .. } if input == "compile"))
    );
}
