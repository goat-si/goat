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

mod permissions_and_events;
mod steps;
mod usage_and_steering;
