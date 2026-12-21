use super::test_support::*;
use super::*;

#[test]
fn prompt_response_usage_emits_token_usage_for_non_antigravity_acp_agents() {
    // Generic ACP registry agent (exclusive inputTokens + cachedReadTokens + cachedWriteTokens).
    let (shared, mut events) = registry_shared();
    shared.state.lock().unwrap().turn = Some(active_turn(1, "hello"));
    assert!(shared.settle(
        "turn-1",
        1,
        Ok(json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 1_000,
                "cachedReadTokens": 4_000,
                "cachedWriteTokens": 200,
                "outputTokens": 500,
                "thoughtTokens": 120,
                "totalTokens": 5_700
            }
        }))
    ));
    let emitted: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    let usage = emitted
        .iter()
        .find_map(|event| match event {
            EngineEvent::TokenUsage { turn_id, usage } if turn_id.as_deref() == Some("turn-1") => {
                Some(usage)
            }
            _ => None,
        })
        .expect("TokenUsage emitted for generic ACP agent");
    assert_eq!(usage.used_tokens, 5_700);
    assert_eq!(usage.total_processed_tokens, Some(5_700));
    assert_eq!(usage.input_tokens, Some(5_200));
    assert_eq!(usage.cached_input_tokens, Some(4_000));
    assert_eq!(usage.output_tokens, Some(500));
    assert_eq!(usage.reasoning_output_tokens, Some(120));
    assert_eq!(usage.last_used_tokens, Some(5_700));
    assert_eq!(usage.last_input_tokens, Some(5_200));
    assert_eq!(usage.last_cached_input_tokens, Some(4_000));
    assert_eq!(usage.last_output_tokens, Some(500));
    assert_eq!(usage.last_reasoning_output_tokens, Some(120));

    // Grok-style payload where inputTokens already includes cachedReadTokens (35271 + 93 == 35364).
    let (grok_shared, mut grok_events) = test_shared();
    grok_shared.state.lock().unwrap().turn = Some(active_turn(1, "hi grok"));
    assert!(grok_shared.settle(
        "turn-1",
        1,
        Ok(json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 35_271,
                "outputTokens": 93,
                "cachedReadTokens": 23_424,
                "thoughtTokens": 45,
                "totalTokens": 35_364
            }
        }))
    ));
    let grok_emitted: Vec<_> = std::iter::from_fn(|| grok_events.try_recv().ok()).collect();
    let grok_usage = grok_emitted
        .iter()
        .find_map(|event| match event {
            EngineEvent::TokenUsage { usage, .. } => Some(usage),
            _ => None,
        })
        .expect("TokenUsage emitted for Grok");
    assert_eq!(grok_usage.used_tokens, 35_364);
    assert_eq!(grok_usage.input_tokens, Some(35_271));
    assert_eq!(grok_usage.cached_input_tokens, Some(23_424));
    assert_eq!(grok_usage.output_tokens, Some(93));
    assert_eq!(grok_usage.reasoning_output_tokens, Some(45));
}

#[test]
fn antigravity_prompt_response_usage_respects_gemini_accounting_and_preserves_richer_fields() {
    let (mut shared, mut events) = test_shared();
    Arc::get_mut(&mut shared).unwrap().flavor =
        Arc::new(crate::agents::antigravity::Antigravity::default());
    shared.state.lock().unwrap().model_selection = Some(ModelSelection {
        instance_id: "antigravity".into(),
        model: "gemini-4-neon".into(),
        options: None,
    });

    // Turn 1: live usage_update sets context gauge + size + cost; session/prompt response supplies
    // Gemini-style usage where inputTokens excludes cachedReadTokens and outputTokens already
    // includes thoughtTokens (no double counting).
    shared.state.lock().unwrap().turn = Some(active_turn(1, "turn 1"));
    shared.on_session_update(&json!({
        "sessionId": "sess-1",
        "update": {
            "sessionUpdate": "usage_update",
            "used": 12_500,
            "size": 524_288,
            "cost": { "amount": 0.02, "currency": "USD" }
        }
    }));
    assert!(shared.settle(
        "turn-1",
        1,
        Ok(json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 1_000,
                "cachedReadTokens": 4_000,
                "outputTokens": 500,
                "thoughtTokens": 200
            }
        }))
    ));
    let emitted1: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    let u1 = emitted1
        .iter()
        .find_map(|event| match event {
            EngineEvent::TokenUsage { usage, .. } => Some(usage),
            _ => None,
        })
        .expect("Turn 1 TokenUsage emitted");
    // Live usage_update gauge, window, and cost are preserved.
    assert_eq!(u1.used_tokens, 12_500);
    assert_eq!(u1.max_tokens, Some(524_288));
    assert_eq!(u1.cost.as_ref().map(|c| c.currency.as_str()), Some("USD"));
    // Gemini accounting: inputTokens (1000) + cachedReadTokens (4000) = 5000;
    // outputTokens (500) already includes thoughtTokens (200); total = 5500.
    assert_eq!(u1.input_tokens, Some(5_000));
    assert_eq!(u1.cached_input_tokens, Some(4_000));
    assert_eq!(u1.output_tokens, Some(500));
    assert_eq!(u1.reasoning_output_tokens, Some(200));
    assert_eq!(u1.last_used_tokens, Some(5_500));
    assert_eq!(u1.total_processed_tokens, Some(5_500));

    // Turn 2: pre-populated richer transcript snapshot is NOT overwritten by smaller prompt usage,
    // and monotonic clamping never regresses cumulative totals.
    let mut turn2 = active_turn(1, "turn 2");
    turn2.turn_id = "turn-2".into();
    turn2.pending_token_usage = Some(ThreadTokenUsageSnapshot {
        used_tokens: 9_000,
        total_processed_tokens: Some(40_000),
        max_tokens: None,
        input_tokens: Some(32_000),
        cached_input_tokens: Some(20_000),
        output_tokens: Some(8_000),
        reasoning_output_tokens: None,
        last_used_tokens: Some(9_000),
        last_input_tokens: Some(7_500),
        last_cached_input_tokens: Some(5_000),
        last_output_tokens: Some(1_500),
        last_reasoning_output_tokens: None,
        tool_uses: None,
        duration_ms: None,
        auto_compact_threshold: None,
        cache_miss_cause: None,
        compacts_automatically: None,
        cost: None,
    });
    shared.state.lock().unwrap().turn = Some(turn2);
    assert!(shared.settle(
        "turn-2",
        1,
        Ok(json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 200,
                "cachedReadTokens": 100,
                "outputTokens": 50,
                "thoughtTokens": 25,
                "totalTokens": 350
            }
        }))
    ));
    let emitted2: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    let u2 = emitted2
        .iter()
        .find_map(|event| match event {
            EngineEvent::TokenUsage { usage, .. } => Some(usage),
            _ => None,
        })
        .expect("Turn 2 TokenUsage emitted");
    // Richer transcript totals stayed intact (not overwritten by prompt usage).
    assert_eq!(u2.used_tokens, 9_000);
    assert_eq!(u2.total_processed_tokens, Some(40_000));
    assert_eq!(u2.input_tokens, Some(32_000));
    assert_eq!(u2.cached_input_tokens, Some(20_000));
    assert_eq!(u2.output_tokens, Some(8_000));
    assert_eq!(u2.last_input_tokens, Some(7_500));
    // Missing reasoning_output_tokens was filled from prompt usage, then monotonically clamped >= 200.
    assert_eq!(u2.reasoning_output_tokens, Some(200));
    assert_eq!(u2.last_reasoning_output_tokens, Some(25));
}

#[test]
fn prompt_response_usage_monotonic_clamping_across_turns() {
    let (shared, mut events) = registry_shared();
    shared.state.lock().unwrap().turn = Some(active_turn(1, "turn 1"));
    assert!(shared.settle(
        "turn-1",
        1,
        Ok(json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 2_000,
                "outputTokens": 400,
                "totalTokens": 2_400
            }
        }))
    ));
    let _ = std::iter::from_fn(|| events.try_recv().ok()).count();

    // Smaller turn 2: cumulative counters stay monotonically non-decreasing while latest fields reflect turn 2.
    let mut turn2 = active_turn(1, "turn 2");
    turn2.turn_id = "turn-2".into();
    shared.state.lock().unwrap().turn = Some(turn2);
    assert!(shared.settle(
        "turn-2",
        1,
        Ok(json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 600,
                "outputTokens": 100,
                "totalTokens": 700
            }
        }))
    ));
    let emitted: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    let u2 = emitted
        .iter()
        .find_map(|event| match event {
            EngineEvent::TokenUsage { usage, .. } => Some(usage),
            _ => None,
        })
        .expect("Turn 2 TokenUsage emitted");
    assert_eq!(u2.used_tokens, 700);
    assert_eq!(u2.last_used_tokens, Some(700));
    assert_eq!(u2.last_input_tokens, Some(600));
    assert_eq!(u2.last_output_tokens, Some(100));
    assert_eq!(u2.total_processed_tokens, Some(2_400));
    assert_eq!(u2.input_tokens, Some(2_000));
    assert_eq!(u2.output_tokens, Some(400));
}

#[test]
fn grok_rate_limit_flavor_event_and_stop_reason_emit_usage_limited() {
    // 1. Extension notification `FlavorEvent::PromptUsageLimited` emits `EngineEvent::UsageLimited`.
    let (shared, mut events) = test_shared();
    shared.state.lock().unwrap().turn = Some(active_turn(1, "run"));
    shared.on_flavor_event(FlavorEvent::PromptUsageLimited {
        session_id: "sess-1".into(),
        prompt_id: None,
        message: "Grok usage limit reached (resets at 2026-12-21T18:00:00Z). Try again later."
            .into(),
        reset_at: Some("2026-12-21T18:00:00Z".into()),
    });
    let emitted: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert!(emitted.iter().any(|ev| matches!(
        ev,
        EngineEvent::UsageLimited {
            turn_id: Some(t),
            reset_at: Some(ts),
            ..
        } if t == "turn-1" && ts == "2026-12-21T18:00:00Z"
    )));
    assert!(emitted.iter().any(|ev| matches!(
        ev,
        EngineEvent::TurnFinished {
            outcome: TurnOutcome::Failed { .. },
            ..
        }
    )));

    // 2. Direct `session/prompt` response with `stopReason: "rate_limit"` also emits `UsageLimited`.
    let (shared2, mut events2) = test_shared();
    shared2.state.lock().unwrap().turn = Some(active_turn(1, "run2"));
    assert!(shared2.settle(
        "turn-1",
        1,
        Ok(json!({
            "stopReason": "rate_limit",
            "resetAt": "2026-12-21T19:00:00+09:00"
        }))
    ));
    let emitted2: Vec<_> = std::iter::from_fn(|| events2.try_recv().ok()).collect();
    assert!(emitted2.iter().any(|ev| matches!(
        ev,
        EngineEvent::UsageLimited {
            turn_id: Some(t),
            reset_at: Some(ts),
            ..
        } if t == "turn-1" && ts == "2026-12-21T19:00:00+09:00"
    )));
}

#[test]
fn config_option_update_refreshes_thinking_options_when_switching_models_mid_session() {
    let accounts = crate::agents::antigravity_account::AntigravityAccounts::default();
    let flavor = Arc::new(crate::agents::antigravity::Antigravity {
        accounts: accounts.clone(),
        ..Default::default()
    });
    let profile = flavor.account_profile();
    let (mut shared, _events) = test_shared();
    Arc::get_mut(&mut shared).unwrap().flavor = flavor;

    let initial_options = vec![
        json!({
            "id": "model",
            "category": "model",
            "type": "select",
            "currentValue": "model-a",
            "options": [
                {"value": "model-a", "name": "Model A"},
                {"value": "model-b", "name": "Model B"}
            ]
        }),
        json!({
            "id": "thought_level",
            "category": "thought_level",
            "type": "select",
            "currentValue": "low",
            "options": [{"value": "low", "name": "Low"}, {"value": "high", "name": "High"}]
        }),
    ];
    let setup = SessionSetup {
        session_id: "sess-1".into(),
        models: Some(crate::wire::ModelState {
            current_model_id: "model-a".into(),
            available: vec![
                ("model-a".into(), "Model A".into(), None),
                ("model-b".into(), "Model B".into(), None),
            ],
        }),
        config_options: initial_options.clone(),
        ..Default::default()
    };
    accounts.session_started(&profile, &setup, false, Some("1.6.0"));
    {
        let mut state = shared.state.lock().unwrap();
        state.setup = setup;
        state.config_options = initial_options;
    }

    // Mid-session model switch triggers `config_option_update` with refreshed thinking options for model-b.
    shared.on_session_update(&json!({
        "sessionId": "sess-1",
        "update": {
            "sessionUpdate": "config_option_update",
            "configOptions": [
                {
                    "id": "model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "model-b",
                    "options": [
                        {"value": "model-a", "name": "Model A"},
                        {"value": "model-b", "name": "Model B"}
                    ]
                },
                {
                    "id": "thought_level",
                    "category": "thought_level",
                    "type": "select",
                    "currentValue": "medium",
                    "options": [
                        {"value": "minimal", "name": "Minimal"},
                        {"value": "medium", "name": "Medium"},
                        {"value": "max", "name": "Max"}
                    ]
                }
            ]
        }
    }));

    // Session state reflects the switched model and refreshed thinking levels.
    {
        let state = shared.state.lock().unwrap();
        assert_eq!(
            state
                .setup
                .models
                .as_ref()
                .map(|m| m.current_model_id.as_str()),
            Some("model-b")
        );
        let thought = state
            .config_options
            .iter()
            .find(|o| o.get("category").and_then(Value::as_str) == Some("thought_level"))
            .expect("refreshed thought_level option");
        let vals: Vec<String> = select_values(thought).into_iter().map(|(v, _)| v).collect();
        assert_eq!(vals, vec!["minimal", "medium", "max"]);
    }

    // Account catalog also refreshed model-b's thinking options cleanly.
    let Some(crate::flavor::ObservedAccount::SignedIn { models, .. }) = accounts.observed(&profile)
    else {
        panic!("expected SignedIn");
    };
    let model_b = models
        .iter()
        .find(|m| m.slug == "model-b")
        .expect("model-b");
    let descriptors = model_b
        .capabilities
        .as_ref()
        .and_then(|c| c.option_descriptors.as_ref())
        .expect("model-b option descriptors");
    assert_eq!(descriptors.len(), 1);
    match &descriptors[0] {
        goat2_contracts::ProviderOptionDescriptor::Select {
            current_value,
            options,
            ..
        } => {
            assert_eq!(current_value.as_deref(), Some("medium"));
            let vals: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
            assert_eq!(vals, vec!["minimal", "medium", "max"]);
        }
        other => panic!("unexpected descriptor: {other:?}"),
    }

    // A partial `config_option_update` carrying only thought_level must not wipe SignedIn models.
    accounts.config_options_updated(
        &profile,
        &[json!({
            "id": "thought_level",
            "category": "thought_level",
            "type": "select",
            "currentValue": "max",
            "options": [{"value": "max", "name": "Max"}]
        })],
    );
    let Some(crate::flavor::ObservedAccount::SignedIn { models, .. }) = accounts.observed(&profile)
    else {
        panic!("expected SignedIn");
    };
    assert_eq!(models.len(), 2, "partial update must not wipe models");
}
