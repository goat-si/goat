use super::*;

#[test]
fn lane_d_message_scoped_cache_miss_cause() {
    let (inner, mut events) = tool_redaction_tests::test_inner_with_events("test-value", &[]);
    let mut state = inner.state.lock().unwrap();
    state.turn = Some(Turn::new("turn-cache".into(), None, None, None));
    let mut next = || {
        let EngineEvent::TokenUsage { usage, .. } = events.try_recv().unwrap() else {
            panic!("missing usage")
        };
        serde_json::to_value(usage).unwrap()
    };
    inner.on_stream_event(&mut state, &json!({"event":{"type":"message_start","message":{
        "id":"one","usage":{"input_tokens":20},"diagnostics":{"cache_miss_cause":"messages_changed"}
    }}}));
    assert_eq!(next()["cacheMissCause"], "messages_changed");
    inner.on_stream_event(
        &mut state,
        &json!({"event":{"type":"message_delta","usage":{"output_tokens":3}}}),
    );
    assert_eq!(next()["cacheMissCause"], "messages_changed");
    inner.on_stream_event(
        &mut state,
        &json!({"event":{"type":"message_start","message":{
            "id":"two","usage":{"input_tokens":28}
        }}}),
    );
    assert!(next().get("cacheMissCause").is_none());
    inner.on_assistant(
        &mut state,
        &json!({"message":{"id":"two","usage":{"input_tokens":28},
        "diagnostics":{"cache_miss_reason":{"type":"tools_changed"}}}}),
    );
    assert_eq!(next()["cacheMissCause"], "tools_changed");
    inner.on_assistant(
        &mut state,
        &json!({"message":{"id":"three","usage":{"input_tokens":31},
        "diagnostics":{"cache_miss_reason":"arbitrary private data"}}}),
    );
    assert_eq!(next()["cacheMissCause"], "unknown");
    inner.on_assistant(
        &mut state,
        &json!({"message":{"id":"one","usage":{"input_tokens":20},
        "diagnostics":{"cache_miss_cause":"messages_changed"}}}),
    );
    let last = state.turn.as_ref().unwrap().last_usage.clone().unwrap();
    inner.emit_usage(&mut state, last, None);
    assert_eq!(next()["cacheMissCause"], "unknown");
    assert!(events.try_recv().is_err());
}

#[test]
fn compacted_usage_cannot_recover_a_late_cache_miss() {
    let inner = tool_redaction_tests::test_inner("fixture", &[]);
    let mut state = inner.state.lock().unwrap();
    state.turn = Some(Turn::new("turn".into(), None, None, None));
    inner.on_stream_event(
        &mut state,
        &json!({"event":{"type":"message_start","message":{
            "id":"one","usage":{"input_tokens":20}
        }}}),
    );
    inner.on_system(
        &mut state,
        &json!({"subtype":"compact_boundary","compact_metadata":{"post_tokens":8}}),
    );
    inner.on_assistant(
        &mut state,
        &json!({"message":{"id":"one","usage":{"input_tokens":20},
        "diagnostics":{"cache_miss_cause":"messages_changed"}}}),
    );
    let turn = state.turn.as_ref().unwrap();
    assert!(matches!(turn.last_usage, Some(UsageSample::Count(8))));
    assert!(turn.cache_miss_cause.is_none());
}
