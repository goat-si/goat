use super::test_support::*;
use super::*;

#[test]
fn provider_catalog_event_preserves_session_instance_epoch_and_empty_updates() {
    let instance = goat2_contracts::ProviderInstanceId::new("acp-one");
    let event = provider_catalog_event(
        &instance,
        "session-one",
        7,
        &[json!({"name":"$review"}), json!({"name":"compact"})],
    );
    let EngineEvent::ProviderCatalog {
        instance_id,
        session_id,
        config_epoch,
        slash_commands,
        skills,
    } = event
    else {
        panic!("wrong event")
    };
    assert_eq!(instance_id, instance);
    assert_eq!(session_id, "session-one");
    assert_eq!(config_epoch, 7);
    assert_eq!(slash_commands[0].name, "compact");
    assert_eq!(skills[0].path, "acp://skill/review");
    let EngineEvent::ProviderCatalog {
        slash_commands,
        skills,
        ..
    } = provider_catalog_event(&instance, "session-two", 7, &[])
    else {
        panic!("wrong event")
    };
    assert!(slash_commands.is_empty() && skills.is_empty());
}

/// Review R1 P3: an answer that fails before the writer's verdict leaves the prompt unknown
/// unless the writer already said it was never written. With no verdict yet the writer may be
/// mid-write (the agent may read the prompt), and a write that failed part way may have
/// reached it: both are Unknown (`Failed`), never a decline that resends.
#[test]
fn a_prompt_whose_answer_fails_before_the_verdict_is_unknown_unless_never_written() {
    use crate::send_gate::Sent;
    use tokio::sync::oneshot::error::TryRecvError;
    assert!(failed_before_verdict(Ok(Sent::Written)).is_none());
    assert!(matches!(
        failed_before_verdict(Ok(Sent::Refused)),
        Some(PromptNotSent::Refused)
    ));
    assert!(matches!(
        failed_before_verdict(Ok(Sent::Withdrawn)),
        Some(PromptNotSent::Stopped)
    ));
    assert!(matches!(
        failed_before_verdict(Err(TryRecvError::Closed)),
        Some(PromptNotSent::NotWritten)
    ));
    assert!(
        matches!(
            failed_before_verdict(Err(TryRecvError::Empty)),
            Some(PromptNotSent::Failed(_))
        ),
        "no verdict yet: the writer may be mid-write, so the turn is Unknown"
    );
    assert!(
        matches!(
            failed_before_verdict(Ok(Sent::WriteFailed)),
            Some(PromptNotSent::Failed(_))
        ),
        "a write that failed part way may have reached the agent"
    );
}

#[test]
fn live_capabilities_are_unknown_until_initialize_answers() {
    let (shared, _rx) = test_shared();
    let session = AcpSession {
        shared: shared.clone(),
    };
    assert!(session.live_capabilities().is_none());
    shared.init.set(InitializeInfo::default()).unwrap();
    assert!(session.live_capabilities().is_some());
}

#[tokio::test]
async fn registry_agents_settle_and_offer_post_settle_output() {
    for agy in [false, true] {
        let (mut shared, mut events) = if agy {
            test_shared()
        } else {
            registry_shared()
        };
        if agy {
            Arc::get_mut(&mut shared).unwrap().flavor =
                Arc::new(crate::registry::RegistryAgentFlavor::new(
                    "mock",
                    crate::LaunchCommand::new("agy", Vec::<String>::new()),
                    true,
                ));
            shared
                .init
                .set(InitializeInfo {
                    agent_name: Some("mock".into()),
                    ..Default::default()
                })
                .unwrap();
        }
        let mut turn = active_turn(1, "");
        turn.projector =
            TurnProjector::new("thread-1".into(), "acpRegistry", "sess-1", "turn-1", 0)
                .with_flavor(Arc::clone(&shared.flavor), Vec::new());
        shared.state.lock().unwrap().turn = Some(turn);
        shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"bg-1","title":"Terminal","kind":"execute","status":"pending","rawInput":{"command":"build"}}}));
        shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"bg-1","status":"completed","rawOutput":{"type":"BackgroundTaskStarted","task_id":"call-1-0"}}}));
        {
            let state = shared.state.lock().unwrap();
            assert!(
                !deferred_work(&state, state.turn.as_ref().unwrap()),
                "registry does not track this background payload"
            );
        }
        while events.try_recv().is_ok() {}
        assert!(shared.settle("turn-1", 1, Ok(json!({"stopReason":"end_turn"}))));
        assert!(shared.state.lock().unwrap().turn.is_none());
        let finished: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        assert!(
            finished
                .iter()
                .any(|e| matches!(e, EngineEvent::TurnFinished { .. }))
        );
        shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"background result"}}}));
        assert!(matches!(
            events.try_recv(),
            Ok(EngineEvent::ContinuationRequested { .. })
        ));
        shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":" more"}}}));
        assert!(events.try_recv().is_err(), "one offer for streamed result");
    }
}

/// ACP `usage_update.size` is the session's context window: the next usage snapshot carries
/// it as `max_tokens`, ahead of the model table; without one the selected model's documented
/// window fills it in.
#[test]
fn usage_update_size_becomes_the_snapshots_max_tokens() {
    let usage = |used: u64| -> ThreadTokenUsageSnapshot {
        serde_json::from_value(json!({ "usedTokens": used })).unwrap()
    };
    let (shared, _events) = test_shared();
    shared.state.lock().unwrap().model_selection = Some(ModelSelection {
        instance_id: "antigravity".into(),
        model: "gemini-4-hydrogen".into(),
        options: None,
    });
    shared.state.lock().unwrap().turn = Some(active_turn(1, "go"));
    let mut out = Vec::new();
    shared
        .state
        .lock()
        .unwrap()
        .emit_turn_token_usage("turn-1", Some(usage(150_000)), &mut out);
    let Some(EngineEvent::TokenUsage { usage: first, .. }) = out.pop() else {
        panic!("expected TokenUsage");
    };
    assert_eq!(first.max_tokens, Some(1_048_576), "the model's window");

    let mut turn = active_turn(1, "again");
    turn.turn_id = "turn-2".into();
    shared.state.lock().unwrap().turn = Some(turn);
    shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"usage_update","used":150_000,"size":400_000}}));
    let mut out = Vec::new();
    shared
        .state
        .lock()
        .unwrap()
        .emit_turn_token_usage("turn-2", Some(usage(160_000)), &mut out);
    let Some(EngineEvent::TokenUsage { usage: second, .. }) = out.pop() else {
        panic!("expected TokenUsage");
    };
    assert_eq!(
        second.max_tokens,
        Some(400_000),
        "the agent's own size wins"
    );
}

#[tokio::test]
async fn registry_quiet_window_ignores_non_wake_for_finalization() {
    let (shared, mut events) = registry_shared();
    let mut turn = active_turn(1, "");
    turn.prompt_settled = Some(Ok(json!({"stopReason":"end_turn"})));
    shared.state.lock().unwrap().turn = Some(turn);
    shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"usage_update","used":1,"size":100}}));
    assert!(
        shared.state.lock().unwrap().turn.is_some(),
        "usage must not finalize"
    );
    shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"late"}}}));
    let collected: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert!(
        collected
            .iter()
            .any(|e| matches!(e, EngineEvent::TextDelta { text, .. } if text == "late"))
    );
    assert!(
        !collected
            .iter()
            .any(|e| matches!(e, EngineEvent::ContinuationRequested { .. }))
    );
}

#[test]
fn registry_wake_reoffers_only_after_long_quiet_and_is_capped() {
    let (shared, mut events) = registry_shared();
    let frame = |text| json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}});
    let age = |seconds| {
        shared
            .state
            .lock()
            .unwrap()
            .wake
            .as_mut()
            .unwrap()
            .last_generic_frame = Some(std::time::Instant::now() - Duration::from_secs(seconds));
    };
    shared.on_session_update(&frame("first"));
    let EngineEvent::ContinuationRequested { key: mut last, .. } = events.try_recv().unwrap()
    else {
        panic!("first offer")
    };
    for seconds in [3, 10, 3, 10] {
        age(seconds);
        shared.on_session_update(&frame("slow chunk"));
        assert!(
            events.try_recv().is_err(),
            "slow chunk must not replace offer"
        );
    }
    for _ in 0..2 {
        age(31);
        shared.on_session_update(&frame("new cycle"));
        let EngineEvent::ContinuationRequested { key, .. } =
            events.try_recv().expect("replacement")
        else {
            panic!("replacement")
        };
        assert_ne!(key, last);
        last = key;
    }
    age(31);
    shared.on_session_update(&frame("after cap"));
    assert!(events.try_recv().is_err(), "replacement cap");
    let frames = shared
        .state
        .lock()
        .unwrap()
        .wake
        .take()
        .unwrap()
        .buffer
        .into_frames();
    assert_eq!(frames.len(), 8, "all admitted results remain buffered");
}

#[test]
fn unrelated_flavor_does_not_offer_generic_wake() {
    let (mut shared, mut events) = test_shared();
    Arc::get_mut(&mut shared).unwrap().flavor = Arc::new(crate::agents::fx::Fx::default());
    shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ordinary"}}}));
    assert!(events.try_recv().is_err());
}

#[test]
fn copilot_does_not_offer_generic_wake() {
    let (mut shared, mut events) = registry_shared();
    Arc::get_mut(&mut shared).unwrap().flavor =
        Arc::new(crate::registry::RegistryAgentFlavor::new(
            "github-copilot-cli",
            crate::LaunchCommand::new("mock", Vec::<String>::new()),
            false,
        ));
    shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ordinary"}}}));
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn stale_debounce_does_not_finalize_after_a_live_frame() {
    let (shared, mut events) = test_shared();
    let mut turn = active_turn(1, "");
    turn.continuation = true;
    turn.prompt_settled = Some(Ok(json!({"stopReason":"end_turn"})));
    turn.finalize_generation = 1;
    shared.state.lock().unwrap().turn = Some(turn);
    // The timer already validated generation 1. A live frame wins before it finalizes.
    shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"late"}}}));
    shared.rearm_deferred_finalize();
    assert!(!shared.finalize_deferred("turn-1", 1, 1, Ok(json!({"stopReason":"end_turn"}))));
    assert!(shared.state.lock().unwrap().turn.is_some());
    assert!(
        std::iter::from_fn(|| events.try_recv().ok())
            .any(|e| matches!(e, EngineEvent::TextDelta { text, .. } if text == "late"))
    );
}

#[test]
fn quarantine_keeps_child_session_progress() {
    let (shared, mut events) = test_shared();
    shared.state.lock().unwrap().turn = Some(active_turn(1, ""));
    shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"spawn-1","title":"Task","status":"pending","rawInput":{"prompt":"count","description":"Counter"}}}));
    shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"spawn-1","status":"completed","rawOutput":{"text":"Subagent started in background.\nsubagent_id: 11111111-2222-3333-4444-555555555555"}}}));
    while events.try_recv().is_ok() {}
    shared.state.lock().unwrap().stopped_wake_quarantine = true;
    shared.on_session_update(&json!({"sessionId":"11111111-2222-3333-4444-555555555555","_meta":{"promptId":"task-completed-child"},"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"child progress"}}}));
    assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|e| matches!(e, EngineEvent::SubagentUpdate { progress: Some(text), .. } if text.contains("child progress"))));
}

#[test]
fn streamed_wake_chunks_do_not_replace_offer_until_a_new_wake() {
    let (shared, mut events) = test_shared();
    let frame = |text: &str, wake: bool| {
        let mut value = json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}});
        if wake {
            value["_meta"] = json!({"promptId":"task-completed-task"});
        }
        value
    };
    shared.on_session_update(&frame("first", true));
    let EngineEvent::ContinuationRequested { key: old, .. } = events.try_recv().unwrap() else {
        panic!("first offer")
    };
    for text in [" second", " third", " fourth"] {
        shared.on_session_update(&frame(text, false));
    }
    assert!(
        events.try_recv().is_err(),
        "streamed chunks must not re-offer"
    );
    shared.on_session_update(&frame("next wake", true));
    let EngineEvent::ContinuationRequested { key: new, .. } = events.try_recv().unwrap() else {
        panic!("replacement offer")
    };
    assert_ne!(old, new);
    assert!(events.try_recv().is_err());
}

#[test]
fn new_wake_reoffers_when_result_buffer_is_full() {
    let (shared, mut events) = test_shared();
    let frame = |text: &str, wake: bool| {
        let mut value = json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}});
        if wake {
            value["_meta"] = json!({"promptId":"task-completed-task"});
        }
        value
    };
    shared.on_session_update(&frame("first", true));
    let EngineEvent::ContinuationRequested { key: old, .. } = events.try_recv().unwrap() else {
        panic!("first offer")
    };
    for _ in 0..127 {
        shared.on_session_update(&frame("chunk", false));
    }
    assert!(events.try_recv().is_err());
    shared.on_session_update(&frame("new wake", true));
    let EngineEvent::ContinuationRequested { key: new, .. } = events
        .try_recv()
        .expect("full buffer must not suppress the replacement offer")
    else {
        panic!("replacement offer")
    };
    assert_ne!(old, new);
    let wake = shared.state.lock().unwrap().wake.take().unwrap();
    let frames = wake.buffer.into_frames();
    assert_eq!(frames.len(), 128);
    assert_eq!(
        frames[0]
            .pointer("/update/content/text")
            .and_then(Value::as_str),
        Some("first")
    );
}

#[test]
fn prompt_rpc_probe_handles_nested_method_in_error_data_and_prevents_false_completion() {
    // Notification with top-level "method" is ignored.
    assert_eq!(
        factory_start::probe_prompt_rpc_response(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"result":{"stopReason":"end_turn"}}}"#
        ),
        None
    );
    // Error response whose nested `data` carries `"method"` must still be parsed as failed.
    let err_line = r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"failed","data":{"method":"session/prompt"}}}"#;
    assert_eq!(
        factory_start::probe_prompt_rpc_response(err_line),
        Some(("2".to_owned(), false))
    );
    assert_eq!(
        factory_start::probe_prompt_rpc_response(
            r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}"#
        ),
        Some(("3".to_owned(), false))
    );
    assert_eq!(
        factory_start::probe_prompt_rpc_response(
            r#"{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}"#
        ),
        Some(("4".to_owned(), true))
    );

    // Deterministic wire-order test: error response for Steer 2 arrives before async settle(),
    // followed immediately by an assistant update from Steer 3 -> Steer 2 must NOT complete,
    // while Steer 3 completes cleanly.
    let mut turn = active_turn(1, "go");
    turn.prompt_seq = 3;
    turn.add_pending_steer(2, vec![InputId::from("in-s2")]);
    turn.mark_steer_sent(2);
    turn.register_prompt_rpc_id("2".into(), 2);
    turn.add_pending_steer(3, vec![InputId::from("in-s3")]);
    turn.mark_steer_sent(3);
    turn.register_prompt_rpc_id("3".into(), 3);

    let (rpc_id, succeeded) =
        factory_start::probe_prompt_rpc_response(err_line).expect("parsed error");
    turn.note_prompt_response_by_rpc_id(&rpc_id, succeeded);

    let completed = turn.take_steers_consumed_by_reply();
    assert_eq!(completed, vec![InputId::from("in-s3")]);
    assert_eq!(turn.steered_inputs.len(), 1);
    assert_eq!(turn.steered_inputs[0].prompt_seq, 2);
}

#[test]
fn protocol_version_above_offered_is_rejected() {
    for ok in [1, 2] {
        let init = InitializeInfo {
            protocol_version: ok,
            ..Default::default()
        };
        assert!(
            unsupported_protocol_version(&init).is_none(),
            "version {ok}"
        );
    }
    for bad in [3, 99] {
        let init = InitializeInfo {
            protocol_version: bad,
            ..Default::default()
        };
        let msg = unsupported_protocol_version(&init).expect("must reject");
        assert!(
            msg.contains(&format!("unsupported ACP protocol version {bad}")),
            "{msg}"
        );
    }
}

#[test]
fn v2_echoed_prompt_is_consumed_and_v1_is_untouched() {
    // v1 never tracks or drops echoed prompts.
    let mut v1 = active_turn(1, "hello");
    assert!(!v1.consumes_echoed_prompt(
        "user_message",
        &json!({"sessionUpdate": "user_message", "messageId": "m1", "content": [{"type": "text", "text": "hello"}]}),
    ));
    assert!(!v1.consumes_echoed_prompt(
        "user_message_chunk",
        &json!({"sessionUpdate": "user_message_chunk", "messageId": "m1", "content": {"type": "text", "text": "hello"}}),
    ));

    // v2 correlates full `user_message` echo by content and drops matching `messageId` chunks,
    // while keeping chunks with other messageIds or no messageId.
    let mut v2 = active_turn(2, "hello");
    assert!(v2.consumes_echoed_prompt(
        "user_message",
        &json!({"sessionUpdate": "user_message", "messageId": "m1", "content": [{"type": "text", "text": "hello"}]}),
    ));
    assert!(v2.consumes_echoed_prompt(
        "user_message_chunk",
        &json!({"sessionUpdate": "user_message_chunk", "messageId": "m1", "content": {"type": "text", "text": "hello"}}),
    ));
    assert!(!v2.consumes_echoed_prompt(
        "user_message_chunk",
        &json!({"sessionUpdate": "user_message_chunk", "messageId": "m2", "content": {"type": "text", "text": "hello"}}),
    ));
    assert!(!v2.consumes_echoed_prompt(
        "user_message_chunk",
        &json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "injected"}}),
    ));

    // Single-block echo without messageId is dropped once, never swallowing later updates.
    let mut no_id = active_turn(2, "ping");
    assert!(no_id.consumes_echoed_prompt(
        "user_message_chunk",
        &json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "ping"}}),
    ));
    assert!(!no_id.consumes_echoed_prompt(
        "user_message_chunk",
        &json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "ping"}}),
    ));

    // Steering resets tracking for the new prompt.
    let init = InitializeInfo {
        protocol_version: 2,
        ..Default::default()
    };
    v2.set_outgoing_prompt(outgoing_v2_prompt(
        Some(&init),
        &[ContentBlock::Text(TextContent::new("steer text"))],
    ));
    assert!(!v2.consumes_echoed_prompt(
        "user_message_chunk",
        &json!({"sessionUpdate": "user_message_chunk", "messageId": "m1", "content": {"type": "text", "text": "hello"}}),
    ));
    assert!(v2.consumes_echoed_prompt(
        "user_message",
        &json!({"sessionUpdate": "user_message", "messageId": "m3", "content": [{"type": "text", "text": "steer text"}]}),
    ));
}

#[test]
fn acp_tool_fallback_hint_appends_only_when_mcp_and_orchestration_are_active() {
    let orchestration = "## GOAT orchestration\n\nFind GOAT paths with `goat_describe`.";
    // Grok (tool search) with the bridge: the whole v1 fallback.
    let (append, preamble) =
        with_acp_tool_fallback(Some(orchestration.into()), None, true, true, true);
    let text = append.expect("append");
    assert!(text.ends_with(GOAT_ACP_TOOL_FALLBACK), "{text}");
    assert!(preamble.is_none());

    // Grok without `$GOAT_ACP_MCP_CALL`: only the `search_tool` hint, so agents are never
    // told to run an unset env var.
    let (search_only, _) =
        with_acp_tool_fallback(Some(orchestration.into()), None, true, true, false);
    let search_only = search_only.expect("search_only");
    assert!(search_only.ends_with(GOAT_ACP_SEARCH_TOOL_HINT));
    assert!(!search_only.contains("acp-mcp-call"));

    // An agent without tool search (Antigravity, fx, registry agents) never hears of
    // `search_tool`: the bridge hint alone, or nothing without the bridge.
    let (bridge_only, _) =
        with_acp_tool_fallback(Some(orchestration.into()), None, true, false, true);
    let bridge_only = bridge_only.expect("bridge_only");
    assert!(
        bridge_only.ends_with(GOAT_ACP_BRIDGE_CALL_HINT),
        "{bridge_only}"
    );
    assert!(!bridge_only.contains("search_tool"), "{bridge_only}");
    assert_eq!(
        with_acp_tool_fallback(Some(orchestration.into()), None, true, false, false),
        (Some(orchestration.into()), None)
    );

    // Omitted when MCP is inactive.
    assert_eq!(
        with_acp_tool_fallback(Some(orchestration.into()), None, false, true, true),
        (Some(orchestration.into()), None)
    );

    // Each sentence is deduplicated on its own when already present in append or preamble.
    assert_eq!(
        with_acp_tool_fallback(Some(text.clone()), None, true, true, true),
        (Some(text.clone()), None)
    );
    assert_eq!(
        with_acp_tool_fallback(Some(bridge_only.clone()), None, true, false, true),
        (Some(bridge_only.clone()), None)
    );
    // Grok whose instructions already carry the bridge sentence still gets the search hint.
    assert_eq!(
        with_acp_tool_fallback(Some(bridge_only.clone()), None, true, true, true),
        (
            Some(format!("{bridge_only}\n\n{GOAT_ACP_SEARCH_TOOL_HINT}")),
            None
        )
    );
    // Instructions that already name `search_tool` still get the bridge hint.
    assert_eq!(
        with_acp_tool_fallback(
            Some(orchestration.into()),
            Some("Already uses search_tool".into()),
            true,
            true,
            true
        ),
        (
            Some(format!("{orchestration}\n\n{GOAT_ACP_BRIDGE_CALL_HINT}")),
            Some("Already uses search_tool".into())
        )
    );

    // Custom / empty instructions without GOAT orchestration stay untouched.
    assert_eq!(
        with_acp_tool_fallback(Some("Custom rules".into()), None, true, true, true),
        (Some("Custom rules".into()), None)
    );
    assert_eq!(
        with_acp_tool_fallback(None, None, true, true, true),
        (None, None)
    );
}

#[test]
fn startup_metadata_updates_allow_usage_and_session_info_during_session_load() {
    let allowed = [
        "current_mode_update",
        "config_option_update",
        "available_commands_update",
        "usage_update",
        "session_info_update",
    ];
    for kind in allowed {
        let params = json!({
            "sessionId": "s-1",
            "update": { "sessionUpdate": kind },
        });
        assert!(
            is_startup_metadata_update(&params),
            "{kind} must be classified as a startup metadata update"
        );
        assert!(
            !should_drop_session_update(&params, true),
            "{kind} must pass through during session/load (pre_turn = true)"
        );
        assert!(
            !should_drop_session_update(&params, false),
            "{kind} must pass through during active turns"
        );
    }

    // Explicit replay flags still suppress updates even for metadata kinds.
    for replay in [
        json!({
            "sessionId": "s-1",
            "_meta": { "isReplay": true },
            "update": { "sessionUpdate": "usage_update" },
        }),
        json!({
            "sessionId": "s-1",
            "update": { "sessionUpdate": "session_info_update", "isReplay": true },
        }),
        json!({
            "sessionId": "s-1",
            "update": { "sessionUpdate": "usage_update", "_meta": { "isReplay": true } },
        }),
    ] {
        assert!(
            should_drop_session_update(&replay, true),
            "explicit replay metadata frame must be dropped during session/load: {replay}"
        );
        assert!(
            should_drop_session_update(&replay, false),
            "explicit replay metadata frame must be dropped mid-turn: {replay}"
        );
    }

    // Non-metadata replay frames remain dropped during session/load and allowed during active turns.
    let non_metadata = [
        "agent_message_chunk",
        "agent_message",
        "agent_thought_chunk",
        "user_message_chunk",
        "tool_call",
        "tool_call_update",
        "plan",
        "notice",
    ];
    for kind in non_metadata {
        let params = json!({
            "sessionId": "s-1",
            "update": { "sessionUpdate": kind },
        });
        assert!(
            !is_startup_metadata_update(&params),
            "{kind} must not be classified as startup metadata"
        );
        assert!(
            should_drop_session_update(&params, true),
            "{kind} must be dropped during session/load (pre_turn = true)"
        );
        assert!(
            !should_drop_session_update(&params, false),
            "{kind} must be allowed once a live turn starts"
        );
    }

    // Malformed frames without update/sessionUpdate are not startup metadata.
    for malformed in [
        json!({}),
        json!({ "sessionId": "s-1" }),
        json!({ "sessionId": "s-1", "update": {} }),
        json!({ "sessionId": "s-1", "update": { "sessionUpdate": 123 } }),
    ] {
        assert!(!is_startup_metadata_update(&malformed));
        assert!(should_drop_session_update(&malformed, true));
    }
}

#[test]
fn fast_done_is_blocked_while_native_schedule_tool_is_active() {
    let policy = TranscriptSettlementPolicy {
        settle_delay: Duration::from_millis(20),
        poll_interval: Duration::from_millis(20),
        ceiling: Duration::from_millis(80),
    };
    let state = State::default();
    let mut turn = active_turn(1, "remind me");
    turn.transcript_baseline = Some(Default::default());
    turn.transcript_settle_armed = true;

    assert_eq!(
        can_fast_settle_from_transcript(Some(policy), &state, &turn),
        Some(policy)
    );

    turn.schedule_tool_calls.insert("sched-1".into());
    assert_eq!(
        can_fast_settle_from_transcript(Some(policy), &state, &turn),
        None,
        "fast DONE must not preempt a turn holding a native schedule tool"
    );

    turn.schedule_tool_calls.remove("sched-1");
    assert_eq!(
        can_fast_settle_from_transcript(Some(policy), &state, &turn),
        Some(policy)
    );
}

#[test]
fn token_usage_cumulative_fields_never_regress_on_truncated_tail() {
    let mut state = State::default();

    // Turn 1: full transcript totals before hitting the 8 MiB tail window.
    let mut turn1 = active_turn(1, "turn 1");
    turn1.pending_token_usage = Some(ThreadTokenUsageSnapshot {
        used_tokens: 1_200,
        total_processed_tokens: Some(12_000),
        max_tokens: None,
        input_tokens: Some(9_000),
        cached_input_tokens: Some(4_000),
        output_tokens: Some(3_000),
        reasoning_output_tokens: Some(600),
        last_used_tokens: Some(1_200),
        last_input_tokens: Some(1_000),
        last_cached_input_tokens: Some(500),
        last_output_tokens: Some(200),
        last_reasoning_output_tokens: Some(80),
        tool_uses: None,
        duration_ms: None,
        auto_compact_threshold: None,
        compacts_automatically: None,
        cost: None,
    });
    state.turn = Some(turn1);
    let mut out1 = Vec::new();
    state.emit_turn_token_usage("turn-1", None, &mut out1);
    assert_eq!(out1.len(), 1);

    // Turn 2: transcript exceeded 8 MiB so older steps fell out of the tail window, yielding
    // smaller cumulative totals and omitting reasoning_output_tokens altogether.
    let mut turn2 = active_turn(1, "turn 2");
    turn2.turn_id = "turn-2".into();
    turn2.pending_token_usage = Some(ThreadTokenUsageSnapshot {
        used_tokens: 450,
        total_processed_tokens: Some(5_000),
        max_tokens: None,
        input_tokens: Some(3_800),
        cached_input_tokens: Some(1_200),
        output_tokens: Some(1_200),
        reasoning_output_tokens: None,
        last_used_tokens: Some(450),
        last_input_tokens: Some(350),
        last_cached_input_tokens: Some(150),
        last_output_tokens: Some(100),
        last_reasoning_output_tokens: None,
        tool_uses: None,
        duration_ms: None,
        auto_compact_threshold: None,
        compacts_automatically: None,
        cost: None,
    });
    state.turn = Some(turn2);
    let mut out2 = Vec::new();
    state.emit_turn_token_usage("turn-2", None, &mut out2);
    let EngineEvent::TokenUsage { usage, .. } = out2.pop().expect("token usage emitted") else {
        panic!("expected TokenUsage event");
    };
    // Context-fill gauge (`used_tokens`) reflects the latest step (can drop after compaction),
    // while cumulative fields stay at their monotonic high-water marks.
    assert_eq!(usage.used_tokens, 450);
    assert_eq!(usage.total_processed_tokens, Some(12_000));
    assert_eq!(usage.input_tokens, Some(9_000));
    assert_eq!(usage.cached_input_tokens, Some(4_000));
    assert_eq!(usage.output_tokens, Some(3_000));
    assert_eq!(usage.reasoning_output_tokens, Some(600));
    // `last_*` fields preserve the latest step's actual values.
    assert_eq!(usage.last_used_tokens, Some(450));
    assert_eq!(usage.last_input_tokens, Some(350));
    assert_eq!(usage.last_cached_input_tokens, Some(150));
    assert_eq!(usage.last_output_tokens, Some(100));
    assert_eq!(usage.last_reasoning_output_tokens, None);

    // Turn 3: cumulative totals exceed the previous floor and advance cleanly.
    let mut turn3 = active_turn(1, "turn 3");
    turn3.turn_id = "turn-3".into();
    let override_usage = ThreadTokenUsageSnapshot {
        used_tokens: 1_500,
        total_processed_tokens: Some(15_000),
        max_tokens: None,
        input_tokens: Some(11_000),
        cached_input_tokens: Some(5_000),
        output_tokens: Some(4_000),
        reasoning_output_tokens: Some(900),
        last_used_tokens: Some(1_500),
        last_input_tokens: Some(1_200),
        last_cached_input_tokens: Some(700),
        last_output_tokens: Some(300),
        last_reasoning_output_tokens: Some(90),
        tool_uses: None,
        duration_ms: None,
        auto_compact_threshold: None,
        compacts_automatically: None,
        cost: None,
    };
    state.turn = Some(turn3);
    let mut out3 = Vec::new();
    state.emit_turn_token_usage("turn-3", Some(override_usage), &mut out3);
    let EngineEvent::TokenUsage { usage, .. } = out3.pop().expect("token usage emitted") else {
        panic!("expected TokenUsage event");
    };
    assert_eq!(usage.used_tokens, 1_500);
    assert_eq!(usage.total_processed_tokens, Some(15_000));
    assert_eq!(usage.input_tokens, Some(11_000));
    assert_eq!(usage.cached_input_tokens, Some(5_000));
    assert_eq!(usage.output_tokens, Some(4_000));
    assert_eq!(usage.reasoning_output_tokens, Some(900));
    assert_eq!(usage.last_used_tokens, Some(1_500));
    assert_eq!(usage.last_reasoning_output_tokens, Some(90));
}

/// T3Code #49409: unexpected runtime exit releases held tools, clears background command
/// trackers, and interrupts carryover subagents cleanly before TurnFinished and Exited.
#[test]
fn on_exit_clears_background_trackers_and_releases_held_tools() {
    let (shared, mut rx) = registry_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state
            .subagents
            .configure(ThreadId::new("thread-1"), "acpRegistry", "test");
        state.subagents.set_session("sess-1");
        let mut turn = active_turn(1, "run work");
        turn.background_command_tasks.insert("sess-1/task-1".into());
        turn.unnamed_background_command_tasks
            .insert("tool-unnamed".into());
        turn.schedule_tool_calls.insert("sched-1".into());
        turn.projector.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "bg-1",
                "kind": "execute",
                "status": "in_progress",
                "title": "cargo test"
            }),
            &mut Vec::new(),
        );
        state.turn = Some(turn);
    }
    shared.on_exit("the agent exited (exit status: 9)".into());
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(events.iter().any(|ev| matches!(
        ev,
        EngineEvent::ItemCompleted { item, .. }
            if item.status == TurnItemStatus::Failed
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        EngineEvent::TurnFinished {
            outcome: TurnOutcome::Failed { reason },
            ..
        } if reason.contains("exit status: 9")
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        EngineEvent::Exited { reason } if reason.contains("exit status: 9")
    )));
    assert!(shared.state.lock().expect("state").turn.is_none());
}

/// T3Code #49409: settled-turn Stop (`!preserve`) clears background trackers and interrupts
/// carryover subagents from earlier turns.
#[tokio::test]
async fn settled_turn_interrupt_clears_background_work_and_carryover_subagents() {
    let (shared, mut rx) = registry_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state
            .subagents
            .configure(ThreadId::new("thread-1"), "acpRegistry", "test");
        state.subagents.set_session("sess-1");
        // Create a carryover subagent owned by an earlier completed turn-0.
        let mut prev_projector = TurnProjector::new(
            ThreadId::new("thread-1"),
            "acpRegistry",
            "sess-1",
            "turn-0",
            0,
        );
        let mut prev_out = Vec::new();
        let flavor = crate::registry::RegistryAgentFlavor::new(
            "claude-acp",
            crate::LaunchCommand::new("claude-acp", Vec::<String>::new()),
            false,
        );
        {
            let mut turn0 = Some(crate::subagents::TurnRef {
                turn_id: "turn-0",
                projector: &mut prev_projector,
            });
            let spawn = json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "task-carry",
                "name": "Agent",
                "title": "Agent",
                "kind": "other",
                "status": "in_progress",
                "rawInput": {"prompt": "background worker", "description": "Worker", "run_in_background": true}
            });
            state
                .subagents
                .root_tool(&flavor, true, &spawn, &mut turn0, &mut prev_out);
        }
        state
            .subagents
            .turn_settled(&flavor, "turn-0", true, false, &mut prev_out);
        assert!(
            state.subagents.blocks_turn("turn-0"),
            "carryover subagent should still be running"
        );

        // Now install turn-1 whose prompt already settled and is held open for background work.
        let mut turn1 = active_turn(1, "wait");
        turn1.turn_id = "turn-1".into();
        turn1.prompt_settled = Some(Ok(json!({"stopReason": "end_turn"})));
        turn1
            .background_command_tasks
            .insert("sess-1/task-2".into());
        turn1.schedule_tool_calls.insert("sched-2".into());
        state.turn = Some(turn1);
    }

    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    session
        .interrupt("turn-1")
        .await
        .expect("interrupt succeeds");

    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            EngineEvent::ItemCompleted { turn_id, item, .. }
                if turn_id == "turn-0"
                    && item.status == TurnItemStatus::Interrupted
                    && matches!(item.body, TurnItemBody::Subagent { .. })
        )),
        "carryover subagent must be interrupted on settled-turn Stop: {events:?}"
    );
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            EngineEvent::TurnFinished {
                turn_id,
                outcome: TurnOutcome::Interrupted
            } if turn_id == "turn-1"
        )),
        "settled turn must finish as Interrupted: {events:?}"
    );
    let state = shared.state.lock().expect("state");
    assert!(state.turn.is_none());
    assert!(!state.subagents.blocks_turn("turn-0"));
}

fn antigravity_steering_shared() -> (Arc<Shared>, mpsc::UnboundedReceiver<EngineEvent>) {
    let (mut shared, rx) = test_shared();
    let shared_mut = Arc::get_mut(&mut shared).unwrap();
    shared_mut.flavor = Arc::new(crate::agents::antigravity::Antigravity::default());
    shared_mut
        .init
        .set(InitializeInfo {
            protocol_version: 2,
            agent_version: Some("1.5.25".into()),
            ..Default::default()
        })
        .unwrap();
    (shared, rx)
}

fn steer_input(id: &str, text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        input_id: InputId::new(id),
        text: text.into(),
        authored_text: None,
        authored_range: None,
        attachments: Vec::new(),
        kind: goat2_engine_api::EngineInputKind::Prompt,
        source_range: None,
        native_skills: None,
    }]
}

#[tokio::test]
async fn steer_declines_while_turn_is_interrupted_instead_of_refusing_unowned() {
    let (shared, _rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        let mut turn = active_turn(1, "initial");
        turn.turn_id = "turn-1".into();
        turn.interrupted = true;
        state.turn = Some(turn);
    }
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    let res = session
        .steer("turn-1", steer_input("in-2", "after stop"))
        .await;
    assert!(
        matches!(res, SteerResult::Declined { .. }),
        "steer during interrupt must return Declined (requeue), not RefusedUnowned (drop), got {res:?}"
    );
}

#[tokio::test]
async fn steer_send_failure_rolls_back_prompt_seq_so_original_prompt_still_settles() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 1;
        let mut turn = active_turn(1, "initial");
        turn.turn_id = "turn-1".into();
        turn.prompt_seq = 1;
        state.turn = Some(turn);
    }
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    // No conn is set on `shared`, so `send_prompt` returns `Err(PromptNotSent::Failed(..))`.
    let res = session
        .steer("turn-1", steer_input("in-2", "cannot send"))
        .await;
    assert!(
        matches!(
            res,
            SteerResult::Unknown { .. } | SteerResult::Declined { .. }
        ),
        "got {res:?}"
    );
    {
        let state = shared.state.lock().expect("state");
        assert_eq!(
            state.turn.as_ref().expect("turn").prompt_seq,
            1,
            "prompt_seq must roll back to 1 after send_prompt error"
        );
    }
    assert!(
        shared.settle("turn-1", 1, Ok(json!({"stopReason": "end_turn"}))),
        "original prompt seq 1 must still settle the turn after steer send failure"
    );
    let mut saw_done = false;
    while let Ok(ev) = rx.try_recv() {
        if matches!(
            ev,
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Done,
                ..
            }
        ) {
            saw_done = true;
        }
    }
    assert!(saw_done, "original prompt must emit TurnFinished::Done");
}

#[tokio::test]
async fn steered_prompt_rpc_error_rolls_back_to_prior_prompt_and_cancels_only_steer() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let mut turn = active_turn(1, "initial");
        turn.turn_id = "turn-1".into();
        turn.prompt_seq = 2;
        // Simulate stdout probe already clearing in_flight_prompts for prompt 1 & 2,
        // while prompt 1 has not yet run note_prompt_finished (remains in active_prompts).
        turn.in_flight_prompts.clear();
        turn.active_prompts.insert(1);
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
        turn.in_flight_prompts.remove(&2);
        state.turn = Some(turn);
    }
    let settled = shared.settle(
        "turn-1",
        2,
        Err("Can't add this prompt: waiting for permission answer".into()),
    );
    assert!(
        !settled,
        "steered prompt error while prior prompt is still active must not fail the whole turn"
    );
    {
        let mut state = shared.state.lock().expect("state");
        let turn = state.turn.as_mut().expect("turn must stay open");
        assert_eq!(
            turn.prompt_seq, 1,
            "prompt_seq must roll back to prior prompt 1"
        );
        // Simulate a fast steer-2 settling before its abort handle push, then steer-3 erroring:
        // rollback must still skip settled seq 2 and return to live seq 1.
        let dummy2 = tokio::spawn(std::future::pending::<()>());
        turn.prompt_aborts.push((2, dummy2.abort_handle()));
        turn.prompt_seq = 3;
        turn.add_pending_steer(3, vec![InputId::new("in-3")]);
        turn.mark_steer_sent(3);
    }
    assert!(
        !shared.settle("turn-1", 3, Err("still waiting on permission".into())),
        "second rejected steer must also stay non-fatal"
    );
    {
        let state = shared.state.lock().expect("state");
        let turn = state.turn.as_ref().expect("turn must stay open");
        assert_eq!(
            turn.prompt_seq, 1,
            "rollback must ignore settled prompt 2 and return to live prompt 1"
        );
    }
    let mut cancelled = false;
    while let Ok(ev) = rx.try_recv() {
        if matches!(
            ev,
            EngineEvent::SteerUpdated {
                ref input_ids,
                status: SteerStatus::Cancelled { .. },
                ..
            } if input_ids == &[InputId::new("in-2")]
        ) {
            cancelled = true;
        }
        assert!(
            !matches!(ev, EngineEvent::TurnFinished { .. }),
            "must not emit TurnFinished on non-fatal steer refusal: {ev:?}"
        );
    }
    assert!(cancelled, "rejected steer must emit SteerStatus::Cancelled");
    // Prompt 1 still settles the turn cleanly as Done.
    assert!(shared.settle("turn-1", 1, Ok(json!({"stopReason": "end_turn"}))));
}

#[test]
fn transcript_fast_done_is_blocked_while_earlier_prompt_is_still_in_flight() {
    let (shared, _rx) = antigravity_steering_shared();
    let policy = Some(crate::flavor::TranscriptSettlementPolicy {
        settle_delay: Duration::from_millis(50),
        poll_interval: Duration::from_millis(50),
        ceiling: Duration::from_secs(5),
    });
    let state = shared.state.lock().expect("state");
    let mut turn = active_turn(1, "initial");
    turn.prompt_seq = 2;
    turn.in_flight_prompts.insert(1);
    turn.in_flight_prompts.insert(2);
    turn.transcript_baseline = Some(crate::agents::antigravity_transcript::TranscriptBaseline {
        file_len: 0,
        last_step_index: None,
        step_count: 0,
    });
    turn.transcript_settle_armed = true;
    assert!(
        can_fast_settle_from_transcript(policy, &state, &turn).is_none(),
        "fast-DONE must be blocked while prompt 1 (< prompt_seq 2) is still in flight"
    );
    // Once prompt 1 finishes, only prompt 2 (== prompt_seq) remains in flight -> allowed.
    turn.in_flight_prompts.remove(&1);
    assert!(
        can_fast_settle_from_transcript(policy, &state, &turn).is_some(),
        "fast-DONE must stay enabled when only current prompt_seq is in flight"
    );
}

#[test]
fn steer_closes_open_assistant_reply_as_final_answer_and_preserves_commentary() {
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "sess-1",
        "turn-1",
        0,
    );
    let mut out = Vec::new();
    // 1. Pre-tool commentary must remain phase: None when closed by a tool call.
    projector.apply(
        &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Checking files."}}),
        &mut out,
    );
    projector.apply(
        &json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read", "kind": "read", "status": "completed"}),
        &mut out,
    );
    let commentary = out
        .iter()
        .find_map(|ev| match ev {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, phase, .. } if text == "Checking files." => {
                    Some(phase.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("commentary assistant item");
    assert_eq!(commentary, None, "pre-tool commentary must stay unphased");

    // 2. Reply after tool completes, then steer boundary closes it as FinalAnswer.
    out.clear();
    projector.apply(
        &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Here is the answer."}}),
        &mut out,
    );
    let no_ignored = HashSet::new();
    projector.close_segments_for_prompt_boundary(&no_ignored, &mut out);
    let reply_phase = out
        .iter()
        .find_map(|ev| match ev {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, phase, .. }
                    if text == "Here is the answer." =>
                {
                    Some(phase.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("steer-boundary reply item");
    assert_eq!(
        reply_phase,
        Some(goat2_contracts::AssistantMessagePhase::FinalAnswer),
        "completed reply before steer must be stamped FinalAnswer so it is not swallowed into turn-fold"
    );

    // 3. Unfinished markdown mid-stream stays unphased (never falsely FinalAnswer).
    out.clear();
    projector.apply(
        &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "```rust\nfn x()"}}),
        &mut out,
    );
    projector.close_segments_for_prompt_boundary(&no_ignored, &mut out);
    let midstream_phase = out
        .iter()
        .find_map(|ev| match ev {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { phase, .. } => Some(phase.clone()),
                _ => None,
            },
            _ => None,
        })
        .expect("mid-stream assistant item");
    assert_eq!(
        midstream_phase, None,
        "unfinished markdown closed at steer boundary must stay unphased"
    );

    // 4. Final reply on clean finish(Completed) also gets FinalAnswer.
    out.clear();
    projector.apply(
        &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Post-steer final."}}),
        &mut out,
    );
    projector.finish(TurnItemStatus::Completed, &mut out);
    let final_phase = out
        .iter()
        .find_map(|ev| match ev {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, phase, .. }
                    if text == "Post-steer final." =>
                {
                    Some(phase.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("final assistant item");
    assert_eq!(
        final_phase,
        Some(goat2_contracts::AssistantMessagePhase::FinalAnswer)
    );
}

// ---- steered step boundaries (ACP `usage_update` ends each model step) ----------------------

fn session_update(shared: &Arc<Shared>, update: Value) {
    shared.on_session_update(&json!({"sessionId": "sess-1", "update": update}));
}

fn drain(rx: &mut mpsc::UnboundedReceiver<EngineEvent>) -> Vec<EngineEvent> {
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    events
}

/// Every completed assistant message in `events`: its text and phase, in order.
fn assistant_messages(
    events: &[EngineEvent],
) -> Vec<(String, Option<goat2_contracts::AssistantMessagePhase>)> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, phase, .. } => {
                    Some((text.clone(), phase.clone()))
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn steer_statuses(events: &[EngineEvent]) -> Vec<(Vec<InputId>, SteerStatus)> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::SteerUpdated {
                input_ids, status, ..
            } => Some((input_ids.clone(), status.clone())),
            _ => None,
        })
        .collect()
}

fn text_chunk(text: &str) -> Value {
    json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}})
}

fn thought_chunk(text: &str) -> Value {
    json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": text}})
}

fn usage_update() -> Value {
    json!({"sessionUpdate": "usage_update", "used": 1200, "size": 1_000_000})
}

fn tool_call(id: &str, status: &str) -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": "Read", "kind": "read",
        "status": status, "rawInput": {"path": "src/lib.rs"}})
}

fn tool_call_update(id: &str, status: &str) -> Value {
    json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": status})
}

const FINAL: Option<goat2_contracts::AssistantMessagePhase> =
    Some(goat2_contracts::AssistantMessagePhase::FinalAnswer);

/// An Antigravity turn as a session starts it: its step state follows the flavor
/// ([AcpFlavor::reply_ends_with_usage_update]).
fn antigravity_turn(shared: &Arc<Shared>) -> ActiveTurn {
    let mut turn = active_turn(2, "initial");
    turn.steps = SteerSteps::for_flavor(shared.flavor.as_ref());
    turn
}

/// A turn on an Antigravity session whose first prompt (1) is still running when `steer`
/// (prompt 2) is written to the agent.
fn steered_turn_with_prompt_one_in_flight(shared: &Arc<Shared>, steer: &str) {
    let mut state = shared.state.lock().expect("state");
    state.prompt_counter = 2;
    let mut turn = antigravity_turn(shared);
    turn.in_flight_prompts.insert(1);
    turn.active_prompts.insert(1);
    turn.prompt_seq = 2;
    turn.add_pending_steer(2, vec![InputId::new(steer)]);
    turn.mark_steer_sent(2);
    state.turn = Some(turn);
}

fn prompt_one_answered(shared: &Arc<Shared>) {
    let mut state = shared.state.lock().expect("state");
    let turn = state.turn.as_mut().expect("turn");
    turn.in_flight_prompts.remove(&1);
    turn.succeeded_prompts.insert(1);
}

#[test]
fn a_thought_closes_a_substantive_reply_as_final_answer_and_leaves_narration_unphased() {
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "sess-1",
        "turn-1",
        0,
    );
    let mut out = Vec::new();
    projector.apply(&text_chunk("Checking files."), &mut out);
    projector.apply(&thought_chunk("Looking closer."), &mut out);
    let report = "Here is what I found:\n- the cache is stale\n- the lock is never released";
    projector.apply(&text_chunk(report), &mut out);
    projector.apply(&thought_chunk("The person changed the request."), &mut out);
    // A substantive reply while a tool still runs is not a finished answer.
    projector.apply(&tool_call("t1", "in_progress"), &mut out);
    projector.apply(&text_chunk("# Partial\nStill reading."), &mut out);
    projector.apply(&thought_chunk("Waiting on the read."), &mut out);
    assert_eq!(
        assistant_messages(&out),
        vec![
            ("Checking files.".to_owned(), None),
            (report.to_owned(), FINAL),
            ("# Partial\nStill reading.".to_owned(), None),
        ]
    );
}

#[tokio::test]
async fn a_steered_step_boundary_splits_the_pre_steer_reply_from_the_answer_to_the_steer() {
    let (shared, mut rx) = antigravity_steering_shared();
    steered_turn_with_prompt_one_in_flight(&shared, "in-2");
    // The rest of the step the steer arrived in, then the agent answers prompt 1 and ends the step.
    session_update(&shared, text_chunk("Pre-steer reply."));
    prompt_one_answered(&shared);
    session_update(&shared, usage_update());
    // The next step reads the steer and answers it.
    session_update(&shared, text_chunk("Answer to the steer."));
    assert!(shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let events = drain(&mut rx);
    assert_eq!(
        assistant_messages(&events),
        vec![
            ("Pre-steer reply.".to_owned(), FINAL),
            ("Answer to the steer.".to_owned(), FINAL),
        ]
    );
    assert_eq!(
        steer_statuses(&events),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn usage_update_finalizes_the_answer_to_a_steer_before_a_later_wakeup_tool() {
    let (shared, mut rx) = antigravity_steering_shared();
    steered_turn_with_prompt_one_in_flight(&shared, "in-2");
    prompt_one_answered(&shared);
    session_update(&shared, text_chunk("Answer to the steer."));
    session_update(&shared, usage_update());
    // A later step schedules a wakeup: it must not downgrade the answer to unphased.
    session_update(&shared, tool_call("t-wake", "in_progress"));
    let events = drain(&mut rx);
    assert_eq!(
        assistant_messages(&events),
        vec![("Answer to the steer.".to_owned(), FINAL)]
    );
}

#[tokio::test]
async fn an_unsteered_turns_text_before_a_later_tool_stays_unphased() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, text_chunk("Checking files."));
    session_update(&shared, usage_update());
    session_update(&shared, tool_call("t1", "in_progress"));
    assert_eq!(
        assistant_messages(&drain(&mut rx)),
        vec![("Checking files.".to_owned(), None)]
    );
}

#[tokio::test]
async fn a_tool_only_step_after_the_steer_leaves_it_pending_so_a_later_failure_cancels_it() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, tool_call("t1", "in_progress"));
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    // The step the steer was written in ends; the next step only calls a tool. Without a reply
    // (or its prompt's clean end) nothing proves the agent read the steer.
    session_update(&shared, tool_call_update("t1", "completed"));
    session_update(&shared, usage_update());
    session_update(&shared, tool_call("t2", "in_progress"));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    // A quota failure on the steered prompt cancels it, so the host can requeue it.
    assert!(shared.settle("turn-1", 2, Err("quota exceeded".into())));
    let after = steer_statuses(&drain(&mut rx));
    assert!(
        matches!(
            after.as_slice(),
            [(ids, SteerStatus::Cancelled { .. })] if ids == &[InputId::new("in-2")]
        ),
        "{after:?}"
    );
}

#[tokio::test]
async fn reasoning_and_calls_after_a_step_end_never_read_a_steer_only_a_reply_does() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, text_chunk("Working on it."));
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    session_update(&shared, usage_update());
    // A delayed call (it may belong to the step before the steer) and reasoning prove nothing.
    session_update(&shared, tool_call("t-delayed", "in_progress"));
    session_update(&shared, thought_chunk("Looking at the new request."));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    session_update(&shared, text_chunk("Answer to the steer."));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn a_superseded_prompt_finishing_cleanly_closes_its_reply_before_completing_its_steer() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 3;
        let mut turn = antigravity_turn(&shared);
        turn.in_flight_prompts.insert(1);
        turn.active_prompts.insert(1);
        turn.prompt_seq = 3;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
        turn.add_pending_steer(3, vec![InputId::new("in-3")]);
        turn.mark_steer_sent(3);
        state.turn = Some(turn);
    }
    session_update(&shared, text_chunk("Answer to the second message."));
    assert!(!shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let events = drain(&mut rx);
    let closed = events
        .iter()
        .position(|event| matches!(event, EngineEvent::ItemCompleted { .. }))
        .expect("the reply closes at the superseded prompt's end");
    let steered = events
        .iter()
        .position(|event| matches!(event, EngineEvent::SteerUpdated { .. }))
        .expect("its steer completes");
    assert!(closed < steered, "{events:?}");
    assert_eq!(
        assistant_messages(&events),
        vec![("Answer to the second message.".to_owned(), FINAL)]
    );
    assert_eq!(
        steer_statuses(&events),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn a_superseded_prompt_never_splits_text_that_arrived_after_its_answer_on_the_wire() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 3;
        let mut turn = antigravity_turn(&shared);
        turn.in_flight_prompts.insert(1);
        turn.active_prompts.insert(1);
        turn.prompt_seq = 3;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.register_prompt_rpc_id("7".into(), 2);
        turn.mark_steer_sent(2);
        turn.add_pending_steer(3, vec![InputId::new("in-3")]);
        turn.mark_steer_sent(3);
        state.turn = Some(turn);
    }
    session_update(&shared, text_chunk("Answer to the second message."));
    // Prompt 2's answer is read off the wire, then more text arrives before its settle runs.
    shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_mut()
        .expect("turn")
        .note_prompt_response_by_rpc_id("7", true);
    session_update(&shared, text_chunk(" And the third."));
    assert!(!shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    assert!(assistant_messages(&drain(&mut rx)).is_empty());
}

#[tokio::test]
async fn a_usage_update_from_an_agent_that_does_not_end_steps_with_it_ends_nothing() {
    // Grok reports usage mid-stream: its usage_update is not a step boundary.
    let (shared, mut rx) = test_shared();
    assert!(!shared.flavor.reply_ends_with_usage_update());
    assert!(crate::agents::antigravity::Antigravity::default().reply_ends_with_usage_update());
    let grok_turn = |shared: &Arc<Shared>| {
        let mut turn = active_turn(2, "initial");
        turn.steps = SteerSteps::for_flavor(shared.flavor.as_ref());
        turn.in_flight_prompts.insert(1);
        turn.active_prompts.insert(1);
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
        turn
    };
    // Partial text, a usage report, more text: one reply, never closed early as an answer.
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        state.turn = Some(grok_turn(&shared));
    }
    session_update(&shared, text_chunk("Partial answer"));
    session_update(&shared, usage_update());
    session_update(&shared, text_chunk(" continues here."));
    session_update(&shared, tool_call("t1", "in_progress"));
    let events = drain(&mut rx);
    assert_eq!(
        assistant_messages(&events),
        vec![("Partial answer continues here.".to_owned(), None)]
    );
    assert!(steer_statuses(&events).is_empty(), "{events:?}");
    // A tool-only update after a usage report does not read a steer either.
    {
        let mut state = shared.state.lock().expect("state");
        state.turn = Some(grok_turn(&shared));
    }
    prompt_one_answered(&shared);
    session_update(&shared, usage_update());
    session_update(&shared, tool_call("t2", "in_progress"));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
}

#[tokio::test]
async fn a_steer_written_mid_step_is_read_only_after_that_step_ends() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let mut turn = antigravity_turn(&shared);
        turn.in_flight_prompts.insert(1);
        turn.active_prompts.insert(1);
        state.turn = Some(turn);
    }
    // The step is producing output when the steer is written.
    session_update(&shared, text_chunk("Working on it"));
    {
        let mut state = shared.state.lock().expect("state");
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    prompt_one_answered(&shared);
    // That step's trailing text and a call it made late are not the agent reading the steer.
    session_update(&shared, text_chunk(" (still the step before the steer)."));
    session_update(&shared, tool_call("t-late", "in_progress"));
    session_update(&shared, tool_call_update("t-late", "completed"));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    // Once the step ends, the next step's reply reads it.
    session_update(&shared, usage_update());
    session_update(&shared, text_chunk("Answer to the steer."));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn a_steer_written_between_steps_is_read_by_the_next_reply() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        state.turn = Some(antigravity_turn(&shared));
    }
    session_update(&shared, text_chunk("First step."));
    session_update(&shared, usage_update());
    {
        let mut state = shared.state.lock().expect("state");
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    session_update(&shared, text_chunk("Answer to the steer."));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn a_completed_post_steer_tool_only_step_settles_steer_read_at_usage_update() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, tool_call("t1", "in_progress"));
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    // Pre-steer step finishes.
    session_update(&shared, tool_call_update("t1", "completed"));
    session_update(&shared, usage_update());
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    // Post-steer step runs a tool cleanly and ends on usage_update with no text.
    session_update(&shared, tool_call("t2", "in_progress"));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    session_update(&shared, tool_call_update("t2", "completed"));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    session_update(&shared, usage_update());
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn a_post_steer_tool_only_step_completes_steer_only_after_all_parallel_tools_succeed() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, text_chunk("Initial step."));
    session_update(&shared, usage_update());
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    // Two parallel tools start in the post-steer step, then usage_update arrives while both run.
    session_update(&shared, tool_call("t-read", "in_progress"));
    session_update(&shared, tool_call("t-exec", "in_progress"));
    session_update(&shared, usage_update());
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    // First tool finishes while t-exec is still running (approval may still arrive & be declined).
    session_update(&shared, tool_call_update("t-read", "completed"));
    assert!(
        steer_statuses(&drain(&mut rx)).is_empty(),
        "must not mark steer_read while sibling tool t-exec is still in progress"
    );
    // Second tool finishes cleanly -> all tools in the post-steer step succeeded.
    session_update(&shared, tool_call_update("t-exec", "completed"));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn a_pre_steer_tool_completing_after_between_steps_steer_never_falsely_marks_steer_read() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    // Step 0 starts t1 and emits usage_update while t1 is still executing.
    session_update(&shared, tool_call("t1", "in_progress"));
    session_update(&shared, usage_update());
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    // Pre-steer t1 finishes now, followed by a usage_update without any new post-steer tool.
    session_update(&shared, tool_call_update("t1", "completed"));
    session_update(&shared, usage_update());
    assert!(
        steer_statuses(&drain(&mut rx)).is_empty(),
        "pre-steer tool completion must never satisfy a steer sent while it was running"
    );
}

#[tokio::test]
async fn a_later_steer_is_not_completed_by_an_earlier_steers_awaiting_tool() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, text_chunk("Step 0."));
    session_update(&shared, usage_update());
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    session_update(&shared, tool_call("t2", "in_progress"));
    session_update(&shared, usage_update());
    // Steer 3 arrives while t2 (from Steer 2's step) is still executing.
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 3;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 3;
        turn.add_pending_steer(3, vec![InputId::new("in-3")]);
        turn.mark_steer_sent(3);
    }
    session_update(&shared, tool_call_update("t2", "completed"));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)],
        "t2 finishing must complete only in-2, never in-3"
    );
    // Once prompt 2 has finished, Step 2's subsequent reply MUST settle in-3 (not strand it
    // waiting for an extra step boundary).
    shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_mut()
        .expect("turn")
        .note_prompt_finished(2, true);
    session_update(&shared, text_chunk("Now answering Steer 3."));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-3")], SteerStatus::Completed)],
        "Step 2 reply after t2 finished must settle in-3"
    );
}

#[tokio::test]
async fn schedule_tool_between_steps_reopens_step_boundary_before_trailing_text() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, text_chunk("Step 0."));
    session_update(&shared, usage_update());
    // Step 1 starts from BetweenSteps with a schedule tool (not a normal completing tool).
    session_update(
        &shared,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "sched-1",
            "title": "Schedule reminder",
            "kind": "other",
            "status": "in_progress",
            "rawInput": { "prompt": "check build", "durationSeconds": 30 },
            "_meta": { "toolName": "schedule" }
        }),
    );
    // Steer arrives while Step 1 is already open (before Step 1 emits trailing text + usage_update).
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    // Step 1's trailing text must NOT prematurely complete in-2.
    session_update(&shared, text_chunk("Scheduled."));
    assert!(
        steer_statuses(&drain(&mut rx)).is_empty(),
        "pre-steer step opened by a schedule tool must not satisfy in-2 before usage_update"
    );
    session_update(&shared, usage_update());
    // Step 2's reply after usage_update DOES satisfy in-2.
    session_update(&shared, text_chunk("Read in-2."));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn interrupted_turn_quota_error_does_not_emit_usage_limited() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut turn = antigravity_turn(&shared);
        turn.interrupted = true;
        shared.state.lock().expect("state").turn = Some(turn);
    }
    assert!(shared.settle_with_options(
        "turn-1",
        1,
        Err("RESOURCE_EXHAUSTED".into()),
        false,
        Some((
            "Antigravity quota reached".into(),
            Some("2026-12-13T06:00:00Z".into()),
        )),
    ));
    let events = drain(&mut rx);
    assert!(
        !events
            .iter()
            .any(|ev| matches!(ev, EngineEvent::UsageLimited { .. })),
        "interrupted turn must never emit spurious UsageLimited: {events:?}"
    );
    assert!(events.iter().any(|ev| matches!(
        ev,
        EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        }
    )));
}

#[tokio::test]
async fn a_failed_post_steer_tool_never_marks_steer_read() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, text_chunk("Step 0."));
    session_update(&shared, usage_update());
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    session_update(&shared, tool_call("t2", "in_progress"));
    session_update(&shared, tool_call_update("t2", "failed"));
    session_update(&shared, usage_update());
    assert!(
        steer_statuses(&drain(&mut rx)).is_empty(),
        "a failed tool call must never prove steer_read"
    );
}

/// Opens a permission the person must answer (approval-required mode) and returns its key and the
/// lines the agent receives back.
async fn open_permission(
    shared: &Arc<Shared>,
    tool_call_id: &str,
) -> (String, futures::channel::mpsc::UnboundedReceiver<String>) {
    shared.policy.lock().expect("policy").runtime_mode =
        goat2_contracts::RuntimeMode::ApprovalRequired;
    let params = json!({
        "sessionId": "sess-1",
        "toolCall": {"toolCallId": tool_call_id, "title": "Run shell", "kind": "execute",
            "rawInput": {"command": "ls"}},
        "options": [
            {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "deny", "name": "Reject", "kind": "reject_once"}
        ]
    });
    let (responder, answers) = test_responder("session/request_permission", params.clone()).await;
    shared.on_permission(params, responder);
    let key = shared
        .state
        .lock()
        .expect("state")
        .pending
        .keys()
        .next()
        .cloned()
        .expect("an open permission");
    (key, answers)
}

/// An Antigravity turn whose prompt `prompt_seq` carries the sent steer `steer`.
fn steered_antigravity_turn(shared: &Arc<Shared>, prompt_seq: u64, steer: &str) {
    let mut state = shared.state.lock().expect("state");
    state.prompt_counter = prompt_seq;
    let mut turn = antigravity_turn(shared);
    turn.prompt_seq = prompt_seq;
    turn.add_pending_steer(prompt_seq, vec![InputId::new(steer)]);
    turn.mark_steer_sent(prompt_seq);
    state.turn = Some(turn);
}

#[tokio::test]
async fn a_steer_written_before_the_first_output_is_read_only_after_the_first_step_ends() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        // The first prompt is dispatched with the turn: inference is under way, no output yet.
        let mut turn = antigravity_turn(&shared);
        turn.in_flight_prompts.insert(1);
        turn.active_prompts.insert(1);
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
        assert!(turn.steered_inputs[0].needs_step_end);
        state.turn = Some(turn);
    }
    // The first prompt answers, then the first step's delayed words arrive: not a reply to the
    // steer.
    prompt_one_answered(&shared);
    session_update(&shared, text_chunk("First words of the first step."));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    session_update(&shared, usage_update());
    session_update(&shared, text_chunk("Answer to the steer."));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn an_open_request_keeps_a_cleanly_finished_superseded_prompts_steer_pending() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 3;
        let mut turn = antigravity_turn(&shared);
        turn.prompt_seq = 3;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
        turn.add_pending_steer(3, vec![InputId::new("in-3")]);
        turn.mark_steer_sent(3);
        state.turn = Some(turn);
    }
    let (_key, _answers) = open_permission(&shared, "perm-open").await;
    drain(&mut rx);
    // Prompt 2 ends cleanly while the permission still waits for the person.
    assert!(!shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    let state = shared.state.lock().expect("state");
    assert_eq!(state.turn.as_ref().expect("turn").steered_inputs.len(), 2);
}

#[tokio::test]
async fn a_turn_that_ends_while_a_request_is_open_cancels_its_steer() {
    let (shared, mut rx) = antigravity_steering_shared();
    steered_antigravity_turn(&shared, 2, "in-2");
    let (_key, _answers) = open_permission(&shared, "perm-open").await;
    drain(&mut rx);
    assert!(shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let statuses = steer_statuses(&drain(&mut rx));
    assert!(
        matches!(
            statuses.as_slice(),
            [(ids, SteerStatus::Cancelled { .. })] if ids == &[InputId::new("in-2")]
        ),
        "{statuses:?}"
    );
}

#[tokio::test]
async fn a_declined_permission_leaves_pending_and_taints_the_steer_in_one_critical_section() {
    let (shared, mut rx) = antigravity_steering_shared();
    steered_antigravity_turn(&shared, 2, "in-2");
    // The critical section of answer_request: the request leaves `pending` and the decline is
    // resolved under one guard, so nothing can observe an empty `pending` with no decline.
    let (key, _answers) = open_permission(&shared, "perm-1").await;
    {
        let mut guard = shared.state.lock().expect("state");
        let state = &mut *guard;
        let Some(Pending::Permission {
            options,
            identity,
            suppress_session,
            ..
        }) = state.pending.remove(&key)
        else {
            panic!("an open permission");
        };
        let mut out = Vec::new();
        let answer = shared.resolve_permission_answer(
            state,
            &RequestOutcome::Decline,
            &options,
            identity.as_ref(),
            suppress_session,
            &mut out,
        );
        assert!(answer.refusal.is_none());
        assert!(state.pending.is_empty());
        let turn = state.turn.as_ref().expect("turn");
        assert!(turn.permission_decline_without_reply().is_some());
        assert!(turn.steered_inputs.iter().all(|s| s.had_unresolved_decline));
    }
    // Through the session: the agent hears the decline and the turn's end cancels the steer.
    let (key, mut answers) = open_permission(&shared, "perm-2").await;
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            },
        )
        .await
        .expect("answer");
    {
        let state = shared.state.lock().expect("state");
        assert!(state.pending.is_empty());
        assert!(
            state
                .turn
                .as_ref()
                .expect("turn")
                .permission_decline_without_reply()
                .is_some()
        );
    }
    let line = tokio::time::timeout(
        Duration::from_secs(10),
        futures::StreamExt::next(&mut answers),
    )
    .await
    .expect("the agent hears the answer")
    .expect("answer line");
    assert!(line.contains("\"deny\""), "{line}");
    drain(&mut rx);
    assert!(shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let statuses = steer_statuses(&drain(&mut rx));
    assert!(
        matches!(
            statuses.as_slice(),
            [(ids, SteerStatus::Cancelled { .. })] if ids == &[InputId::new("in-2")]
        ),
        "{statuses:?}"
    );
}

#[tokio::test]
async fn a_refused_permission_taints_the_steer_before_the_agent_hears_the_refusal() {
    let (shared, mut rx) = antigravity_steering_shared();
    steered_antigravity_turn(&shared, 2, "in-2");
    shared.policy.lock().expect("policy").runtime_mode =
        goat2_contracts::RuntimeMode::ApprovalRequired;
    // A screen call without a complete tool identity: GOAT refuses it on its own.
    let params = json!({
        "sessionId": "sess-1",
        "toolCall": {"toolCallId": "bad-screen", "title": "Run screen.run?", "rawInput": {"code": "x"}},
        "options": [
            {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
        ]
    });
    let (responder, mut answers) =
        test_responder("session/request_permission", params.clone()).await;
    shared.on_permission(params, responder);
    let line = tokio::time::timeout(
        Duration::from_secs(10),
        futures::StreamExt::next(&mut answers),
    )
    .await
    .expect("the agent hears the refusal")
    .expect("answer line");
    assert!(line.contains("\"reject\""), "{line}");
    // The refusal was recorded with the decision: no request waits, the steer is tainted.
    {
        let state = shared.state.lock().expect("state");
        assert!(state.pending.is_empty());
        let turn = state.turn.as_ref().expect("turn");
        assert!(turn.permission_decline_without_reply().is_some());
        assert!(turn.steered_inputs.iter().all(|s| s.had_unresolved_decline));
    }
    let events = drain(&mut rx);
    assert!(
        events.iter().any(|event| matches!(
            event,
            EngineEvent::ItemCompleted { item, .. }
                if matches!(&item.body, TurnItemBody::SystemNotice { message, .. }
                    if message.contains("could not confirm which tool"))
        )),
        "{events:?}"
    );
    // The prompt then ends with no reply: the steer is cancelled, never completed.
    assert!(shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let statuses = steer_statuses(&drain(&mut rx));
    assert!(
        matches!(
            statuses.as_slice(),
            [(ids, SteerStatus::Cancelled { .. })] if ids == &[InputId::new("in-2")]
        ),
        "{statuses:?}"
    );
}

/// A flavor whose permission policy denies every tool. Each time it decides, it notes whether the
/// engine's state lock was held: a denial is decided in the critical section that records it, so
/// no reply or prompt settle can see the request handled before the decline is recorded.
#[derive(Default)]
struct DenyingFlavor {
    shared: OnceLock<std::sync::Weak<Shared>>,
    decided_under_state_lock: Mutex<Vec<bool>>,
}

impl AcpFlavor for DenyingFlavor {
    fn driver(&self) -> &str {
        "denying"
    }
    fn engine_driver(&self) -> goat2_contracts::EngineDriver {
        goat2_contracts::EngineDriver::Antigravity
    }
    fn launch(&self, _spec: &SessionSpec) -> Result<crate::flavor::LaunchCommand, EngineError> {
        Ok(crate::flavor::LaunchCommand::new("denying", ["--acp"]))
    }
    fn permission_disposition(&self, _policy: &RuntimePolicy, _request: &Value) -> Disposition {
        let held = self
            .shared
            .get()
            .and_then(std::sync::Weak::upgrade)
            .is_some_and(|shared| {
                matches!(
                    shared.state.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                )
            });
        self.decided_under_state_lock
            .lock()
            .expect("probe")
            .push(held);
        Disposition::Deny
    }
}

#[tokio::test]
async fn a_policy_denial_is_recorded_under_the_lock_that_decides_it() {
    let (mut shared, mut rx) = test_shared();
    let flavor = Arc::new(DenyingFlavor::default());
    Arc::get_mut(&mut shared).expect("unique").flavor = flavor.clone();
    assert!(flavor.shared.set(Arc::downgrade(&shared)).is_ok());
    steered_antigravity_turn(&shared, 2, "in-2");
    let params = json!({
        "sessionId": "sess-1",
        "toolCall": {"toolCallId": "edit-1", "title": "Edit src/lib.rs", "kind": "edit",
            "rawInput": {"path": "src/lib.rs"}},
        "options": [
            {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
        ]
    });
    let (responder, mut answers) =
        test_responder("session/request_permission", params.clone()).await;
    shared.on_permission(params, responder);
    let line = tokio::time::timeout(
        Duration::from_secs(10),
        futures::StreamExt::next(&mut answers),
    )
    .await
    .expect("the agent hears the denial")
    .expect("answer line");
    assert!(line.contains("\"reject\""), "{line}");
    // The policy decided while the state lock was held, and the same critical section recorded
    // the decline: no moment where the request is neither open nor declined.
    assert_eq!(
        *flavor.decided_under_state_lock.lock().expect("probe"),
        [true]
    );
    {
        let state = shared.state.lock().expect("state");
        assert!(state.pending.is_empty());
        let turn = state.turn.as_ref().expect("turn");
        assert_eq!(
            turn.permission_decline_without_reply()
                .and_then(|decline| decline.refusal_reason.as_deref()),
            Some("policy denied the tool permission")
        );
        assert!(turn.steered_inputs.iter().all(|s| s.had_unresolved_decline));
    }
    // The prompt then ends with no reply: the steer is cancelled, never completed.
    drain(&mut rx);
    assert!(shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let statuses = steer_statuses(&drain(&mut rx));
    assert!(
        matches!(
            statuses.as_slice(),
            [(ids, SteerStatus::Cancelled { .. })] if ids == &[InputId::new("in-2")]
        ),
        "{statuses:?}"
    );
}

#[tokio::test]
async fn a_strict_sandbox_refusal_taints_the_steer_before_the_agent_hears_it() {
    let (mut shared, mut rx) = antigravity_steering_shared();
    Arc::get_mut(&mut shared)
        .expect("unique")
        .strict_mcp_only_tools = Some(vec!["memory_read".into()]);
    steered_antigravity_turn(&shared, 2, "in-2");
    // An ordinary tool in a sandbox that permits only its memory MCP tools.
    let params = json!({
        "sessionId": "sess-1",
        "toolCall": {"toolCallId": "edit-1", "title": "Edit src/lib.rs", "kind": "edit",
            "rawInput": {"path": "src/lib.rs"}},
        "options": [
            {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
        ]
    });
    let (responder, mut answers) =
        test_responder("session/request_permission", params.clone()).await;
    shared.on_permission(params, responder);
    let line = tokio::time::timeout(
        Duration::from_secs(10),
        futures::StreamExt::next(&mut answers),
    )
    .await
    .expect("the agent hears the refusal")
    .expect("answer line");
    assert!(line.contains("\"reject\""), "{line}");
    {
        let state = shared.state.lock().expect("state");
        assert!(state.pending.is_empty());
        let turn = state.turn.as_ref().expect("turn");
        assert_eq!(
            turn.permission_decline_without_reply()
                .and_then(|decline| decline.refusal_reason.as_deref()),
            Some("only sandboxed memory MCP tools are permitted")
        );
        assert!(turn.steered_inputs.iter().all(|s| s.had_unresolved_decline));
    }
    drain(&mut rx);
    assert!(shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let statuses = steer_statuses(&drain(&mut rx));
    assert!(
        matches!(
            statuses.as_slice(),
            [(ids, SteerStatus::Cancelled { .. })] if ids == &[InputId::new("in-2")]
        ),
        "{statuses:?}"
    );
}

#[test]
fn usage_update_does_not_bump_deferred_finalize_generation() {
    let (shared, _rx) = test_shared();
    {
        let mut state = shared.state.lock().expect("state");
        let (settled_tx, _) = tokio::sync::watch::channel(false);
        state.turn = Some(ActiveTurn {
            turn_id: "turn-1".into(),
            continuation: false,
            projector: TurnProjector::new(
                ThreadId::new("t-1"),
                "antigravity",
                "sess-1",
                "turn-1",
                1,
            ),
            prompt_seq: 1,
            interrupted: false,
            settled_tx,
            work_accepted: true,
            prompt_settled: Some(Ok(json!({"stopReason": "end_turn"}))),
            finalize_generation: 7,
            last_deferred_update: std::time::Instant::now(),
            background_hold_armed: false,
            preserve_runtime: false,
            outgoing_prompt: None,
            consumed_prompt_message_id: None,
            consumed_prompt_without_id: false,
            schedule_tool_calls: HashSet::new(),
            schedule_settle_ready: false,
            background_command_tasks: HashSet::new(),
            unnamed_background_command_tasks: HashSet::new(),
            processed_task_kills: HashSet::new(),
            background_only_deferral: false,
            idle_generation: 0,
            idle_timer: None,
            transcript_baseline: None,
            transcript_settle_armed: false,
            transcript_generation: 0,
            transcript_timer: None,
            token_usage_emitted: false,
            pending_token_usage: None,
            prompt_aborts: Vec::new(),
            in_flight_prompts: BTreeSet::new(),
            active_prompts: BTreeSet::new(),
            succeeded_prompts: HashSet::new(),
            prompt_rpc_ids: HashMap::new(),
            steered_inputs: Vec::new(),
            permission_decline: None,
            last_message_id: None,
            steps: SteerSteps::default(),
        });
    }
    let active = shared.on_session_update(&json!({
        "sessionId": "sess-1",
        "update": {"sessionUpdate": "usage_update", "used": 1200, "size": 1_000_000}
    }));
    assert!(!active);
    let gen_after_usage = shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_ref()
        .expect("turn")
        .finalize_generation;
    assert_eq!(
        gen_after_usage, 7,
        "non-activity usage_update must not invalidate pending deferred finalize timer"
    );
}

#[tokio::test]
async fn usage_notification_does_not_rearm_deferred_finalize() {
    let (shared, _rx) = test_shared();
    let mut turn = active_turn(1, "hello");
    turn.prompt_settled = Some(Ok(json!({"stopReason": "end_turn"})));
    shared.state.lock().expect("state").turn = Some(turn);
    shared.rearm_deferred_finalize();
    let generation = shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_ref()
        .unwrap()
        .finalize_generation;
    shared.on_notification(
        "session/update",
        json!({
            "sessionId": "sess-1",
            "update": {"sessionUpdate": "usage_update", "used": 1200, "size": 1000000}
        }),
    );
    let state = shared.state.lock().expect("state");
    assert_eq!(state.context_size, Some(1000000));
    assert_eq!(
        state.turn.as_ref().unwrap().finalize_generation,
        generation,
        "usage must not postpone a settled turn"
    );
}

#[tokio::test]
async fn fail_process_marks_closing_before_emitting_turn_finished() {
    let (shared, mut rx) = test_shared();
    shared.state.lock().expect("state").turn = Some(active_turn(1, "hello"));
    assert!(!shared.closing.load(Ordering::SeqCst));
    // Calling settle_with_closing(..., true) without terminate() proves closing is flipped
    // under the state lock before TurnFinished is emitted.
    assert!(shared.settle_with_closing("turn-1", 1, Err("boom".into()), true));
    assert!(
        shared.closing.load(Ordering::SeqCst),
        "closing must be set before TurnFinished is emitted on restart/teardown settle"
    );
    let saw_finished = std::iter::from_fn(|| rx.try_recv().ok())
        .any(|e| matches!(e, EngineEvent::TurnFinished { .. }));
    assert!(saw_finished);

    // Rejected steer that rolls back to an earlier active prompt must NOT mark closing.
    let (shared2, _rx2) = test_shared();
    let mut turn2 = active_turn(1, "hello");
    turn2.active_prompts.insert(1);
    turn2.prompt_seq = 2;
    turn2.active_prompts.insert(2);
    shared2.state.lock().expect("state").turn = Some(turn2);
    assert!(!shared2.settle_with_closing("turn-1", 2, Err("busy".into()), true));
    assert!(
        !shared2.closing.load(Ordering::SeqCst),
        "rolled-back rejected steer must not mark session closing"
    );
}

#[tokio::test]
async fn unhandled_ext_notification_does_not_rearm_deferred_finalize() {
    let (shared, _rx) = test_shared();
    let mut turn = active_turn(1, "hello");
    turn.prompt_settled = Some(Ok(json!({"stopReason": "end_turn"})));
    shared.state.lock().expect("state").turn = Some(turn);
    shared.rearm_deferred_finalize();
    let generation = shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_ref()
        .unwrap()
        .finalize_generation;
    shared.on_notification("vendor/unhandled_ping", json!({"ok": true}));
    let after = shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_ref()
        .unwrap()
        .finalize_generation;
    assert_eq!(
        after, generation,
        "unhandled ext_notification with zero events must not postpone deferred finalize"
    );
}

#[tokio::test]
async fn has_pending_background_work_includes_running_carryover_subagents() {
    let (shared, _rx) = test_shared();
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    assert!(!session.has_pending_background_work());
    {
        let mut state = shared.state.lock().expect("state");
        let mut out = Vec::new();
        let mut turn = active_turn(1, "hello");
        let mut turn_ref = Some(crate::subagents::TurnRef {
            turn_id: "turn-1",
            projector: &mut turn.projector,
        });
        state.subagents.root_tool(
            shared.flavor.as_ref(),
            false,
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call-bg-sub",
                "name": "task",
                "title": "Background subagent",
                "status": "in_progress",
                "rawInput": {"description": "run task", "subagent_type": "explore"}
            }),
            &mut turn_ref,
            &mut out,
        );
    }
    assert!(
        session.has_pending_background_work(),
        "running subagent with state.turn == None must prevent host idle eviction"
    );
}

#[test]
fn generic_acp_v2_subagent_events_handle_null_state_and_direction_guards() {
    use crate::registry::agents::claude::extract_claude_subagent_session_event;
    // 1) session_message sent BY child itself must be ignored (direction guard).
    let self_sent = json!({
        "sessionId": "child-1",
        "update": {
            "sessionUpdate": "session_message",
            "messageId": "m-1",
            "senderSessionId": "child-1",
            "content": [{"type": "text", "text": "outbound reply"}]
        }
    });
    assert!(
        extract_claude_subagent_session_event(&self_sent).is_none(),
        "outbound session_message from child must be ignored"
    );

    // 2) session_message addressed to another recipient must be ignored.
    let wrong_recipient = json!({
        "sessionId": "child-1",
        "update": {
            "sessionUpdate": "session_message",
            "messageId": "m-2",
            "senderSessionId": "root",
            "recipientSessionId": "child-2",
            "content": [{"type": "text", "text": "for sibling"}]
        }
    });
    assert!(
        extract_claude_subagent_session_event(&wrong_recipient).is_none(),
        "session_message addressed to another session must be ignored"
    );

    // 3) subagent_update with omitted/null state and title must still parse (not return None).
    let title_only = json!({
        "sessionId": "root",
        "update": {
            "sessionUpdate": "subagent_update",
            "sessionId": "child-1",
            "title": "Analyzing module",
            "state": null
        }
    });
    assert!(
        extract_claude_subagent_session_event(&title_only).is_some(),
        "subagent_update with null state and title should be accepted"
    );
}

#[test]
fn prompt_rpc_error_preserves_structured_data_and_redacts_secrets_and_provider_tokens() {
    let msg = shared_prompt::format_prompt_rpc_error(
        "Request failed with Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig and sk-providerSecret123456",
        Some(&json!({
            "details": "context limit exceeded for token=secret-tok-999 x-api-key: raw-key-abc123"
        })),
        &["secret-tok-999".into()],
    );
    assert!(msg.contains("context limit exceeded"), "{msg}");
    assert!(!msg.contains("secret-tok-999"), "{msg}");
    assert!(!msg.contains("eyJhbGciOiJIUzI1NiJ9"), "{msg}");
    assert!(!msg.contains("sk-providerSecret123456"), "{msg}");
    assert!(!msg.contains("raw-key-abc123"), "{msg}");
}

#[test]
fn generic_acp_rejects_oversized_empty_and_invalid_media_even_with_prompt_text() {
    let dir = tempfile::tempdir().expect("tempdir");
    let empty_audio = dir.path().join("empty.wav");
    std::fs::write(&empty_audio, b"").expect("write empty");
    let bad_pdf = dir.path().join("broken.pdf");
    std::fs::write(&bad_pdf, b"not-a-pdf-header").expect("write bad pdf");
    let huge_audio = dir.path().join("huge.mp3");
    let file = std::fs::File::create(&huge_audio).expect("create huge");
    file.set_len(21 * 1024 * 1024).expect("set_len");

    let init = InitializeInfo {
        prompt_image: true,
        prompt_audio: true,
        prompt_embedded_context: true,
        ..Default::default()
    };
    let inputs_with = |id: &str, name: &str, mime: &str| {
        vec![EngineInput {
            input_id: InputId::from("in-1"),
            kind: goat2_engine_api::EngineInputKind::Prompt,
            text: "Please inspect this attachment".into(),
            authored_text: None,
            authored_range: None,
            source_range: None,
            native_skills: None,
            attachments: vec![goat2_contracts::ChatAttachment {
                id: id.into(),
                kind: goat2_contracts::ChatAttachmentType::File,
                name: name.into(),
                mime_type: mime.into(),
                size_bytes: 128,
                blob: None,
            }],
        }]
    };
    let make_shared = |path: PathBuf| {
        test_shared_with(
            Some(Arc::new(move |_, _| Some(path.clone()))),
            Some(init.clone()),
        )
        .0
    };

    let empty_err = make_shared(empty_audio)
        .prompt_blocks(&inputs_with("a-empty", "empty.wav", "audio/wav"), None)
        .expect_err("empty audio attachment must fail instead of silently dropping");
    assert!(empty_err.contains("empty.wav"), "{empty_err}");

    let pdf_err = make_shared(bad_pdf)
        .prompt_blocks(&inputs_with("a-pdf", "broken.pdf", "application/pdf"), None)
        .expect_err("invalid PDF attachment must fail instead of silently dropping");
    assert!(pdf_err.contains("broken.pdf"), "{pdf_err}");

    let huge_err = make_shared(huge_audio)
        .prompt_blocks(&inputs_with("a-huge", "huge.mp3", "audio/mpeg"), None)
        .expect_err("oversized audio attachment must fail instead of silently dropping");
    assert!(huge_err.contains("huge.mp3"), "{huge_err}");
}

#[test]
fn text_generation_declines_legacy_elicitation_with_action_envelope() {
    use super::shared_requests::text_generation_request_reply;
    assert_eq!(
        text_generation_request_reply("session/elicitation"),
        Some(json!({ "action": { "action": "decline" } }))
    );
    assert_eq!(
        text_generation_request_reply("_session/elicitation"),
        Some(json!({ "action": { "action": "decline" } }))
    );
    assert_eq!(
        text_generation_request_reply("elicitation/create"),
        Some(json!({ "action": "decline" }))
    );
    assert_eq!(
        text_generation_request_reply("session/request_permission"),
        Some(json!({ "outcome": { "outcome": "cancelled" } }))
    );
}
