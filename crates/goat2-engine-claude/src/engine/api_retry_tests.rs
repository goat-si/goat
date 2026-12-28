use super::*;
use serde_json::json;

#[test]
fn an_api_retry_is_classed_and_counted_as_v1_does() {
    let (failure, retry) = api_retry(&json!({"type": "system", "subtype": "api_retry",
            "attempt": 2, "max_retries": 10, "retry_delay_ms": 1500.7,
            "error_status": 529, "error": "overloaded_error"}));
    assert_eq!(
        failure.class,
        goat2_contracts::ProviderFailureClass::ProviderError
    );
    assert_eq!(failure.message, "Claude API overloaded error.");
    assert_eq!(failure.code.as_deref(), Some("api_error_529"));
    assert_eq!(
        (retry.attempt, retry.max_attempts, retry.retry_delay_ms),
        (2, Some(10), Some(1500))
    );
    let (failure, _) = api_retry(
        &json!({"attempt": 1, "max_retries": 10, "retry_delay_ms": 0,
            "error_status": null, "error": "connection_error"}),
    );
    assert_eq!(
        failure.class,
        goat2_contracts::ProviderFailureClass::TransportError
    );
    assert_eq!(failure.code.as_deref(), Some("connection_error"));
    let (failure, _) =
        api_retry(&json!({"attempt": 1, "error_status": 429, "error": "rate_limit_error"}));
    assert_eq!(
        failure.class,
        goat2_contracts::ProviderFailureClass::UsageLimit
    );
    // An error this build does not know is never passed on (it is provider text).
    let secret = "sk-ant-api03-SECRETSECRETSECRET";
    let (failure, _) = api_retry(&json!({"attempt": 1, "error_status": null, "error": secret}));
    assert_eq!(failure.code.as_deref(), Some("unknown_error"));
    assert_eq!(failure.message, "Claude API unknown error.");
    assert!(!format!("{failure:?}").contains("SECRET"));
}

#[test]
fn structured_credit_error_identifies_billing_without_forwarding_provider_text() {
    let (failure, retry) = api_retry(&json!({
        "attempt": 1,
        "error_status": 400,
        "error": {
            "type": "invalid_request_error",
            "message": "Your credit balance is too low to access the Anthropic API. Fixture-only provider detail."
        }
    }));
    assert_eq!(
        failure.class,
        goat2_contracts::ProviderFailureClass::ProviderError
    );
    assert_eq!(failure.code.as_deref(), Some("billing_error"));
    assert!(failure.message.contains("credits"), "{failure:?}");
    assert!(!failure.message.contains("Fixture-only"));
    assert_eq!(failure.retryable, Some(false));
    assert_eq!(failure.reset_at, None);
    assert_eq!(retry.attempt, 1);
}

#[test]
fn gateway_payment_required_points_to_the_configured_provider() {
    let (failure, _) = api_retry(&json!({"error_status": 402, "error": "payment_required"}));
    let result = json!({
        "is_error": true, "api_error_status": 402, "subtype": "success",
        "result": "Gateway fixture billing detail"
    });
    let outcome = result_outcome(&result, false, false, is_billing_failure(&result, false));
    let TurnOutcome::Failed { reason } = outcome else {
        panic!("expected the turn to fail")
    };
    assert_eq!(failure.code.as_deref(), Some("billing_error"));
    assert_eq!(failure.retryable, Some(false));
    assert_eq!(reason, failure.message);
    assert!(reason.contains("configured provider's balance and billing settings"));
    assert!(reason.contains("If you connect directly to Anthropic"));
    assert!(!reason.contains("Gateway fixture"));
}

#[test]
fn claude_credit_exhaustion_finishes_with_billing_guidance() {
    let (inner, mut rx) = tool_redaction_tests::test_inner_with_events("fixture", &[]);
    let mut state = inner.state.lock().unwrap();
    state.turn = Some(Turn::new("turn-credit".into(), None, None, None));
    // These are the frames emitted by Claude CLI for a local HTTP 400 Anthropic credit response.
    inner.on_message(&mut state, &json!({
        "type": "assistant",
        "error": "billing_error",
        "api_error_status": 400,
        "message": {"model":"<synthetic>", "content":[{"type":"text", "text":"Credit balance is too low"}]}
    }));
    assert!(state.turn.as_ref().unwrap().billing_failure);
    inner.on_message(&mut state, &json!({
        "type": "result", "subtype": "success", "is_error": true,
        "terminal_reason": "api_error", "api_error_status": 400, "result": "Credit balance is too low"
    }));
    let events = tool_redaction_tests::drain_events(&mut rx);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, EngineEvent::UsageLimited { .. }))
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            EngineEvent::TurnFinished { outcome: TurnOutcome::Failed { reason }, .. }
            if reason.contains("credits") && reason.contains("Plans & Billing")
        )),
        "{events:?}"
    );
}

/// The account signals of one turn that reads `frames`.
fn account_signals(frames: &[serde_json::Value]) -> Vec<goat2_engine_api::AccountSignal> {
    account_signals_after(&[], frames)
}

/// [account_signals] after a usage check that read windows as (id, percent, reset in ms).
fn account_signals_after(
    windows: &[(&str, f64, i64)],
    frames: &[serde_json::Value],
) -> Vec<goat2_engine_api::AccountSignal> {
    let (inner, mut rx) = tool_redaction_tests::test_inner_with_events("fixture", &[]);
    {
        let mut cache = inner.usage_cache.lock().unwrap();
        let entry = cache.entry(inner.provider_instance_id.clone()).or_default();
        for (id, percent, reset_ms) in windows {
            entry.windows.push(
                serde_json::from_value(json!({
                    "id": id, "kind": "weekly", "label": id, "usedPercent": percent,
                    "resetsAt": util::rfc3339_ms(*reset_ms),
                }))
                .unwrap(),
            );
        }
    }
    let mut state = inner.state.lock().unwrap();
    state.turn = Some(Turn::new("turn-account".into(), None, None, None));
    for frame in frames {
        inner.on_message(&mut state, frame);
    }
    tool_redaction_tests::drain_events(&mut rx)
        .into_iter()
        .filter_map(|event| match event {
            EngineEvent::AccountSignal { signal } => Some(signal),
            _ => None,
        })
        .collect()
}

fn failed_result(status: Option<u16>, text: &str) -> serde_json::Value {
    json!({
        "type": "result", "subtype": "success", "is_error": true,
        "terminal_reason": "api_error", "api_error_status": status, "result": text
    })
}

#[test]
fn a_rejected_limit_names_its_bucket_once() {
    let event = json!({"type": "rate_limit_event", "rate_limit_info": {
        "status": "rejected", "rateLimitType": "seven_day_opus", "resetsAt": 4_000_000_000_u64
    }});
    let got = account_signals(&[
        event,
        failed_result(Some(429), "API Error: 429 rate_limit_error"),
    ]);
    assert_eq!(got.len(), 1, "the bare 429 adds nothing: {got:?}");
    assert_eq!(got[0].bucket.as_deref(), Some("seven_day_opus"));
    assert_eq!(got[0].reset_at_ms, Some(4_000_000_000_000));
}

#[test]
fn claude_failures_say_what_happened_to_the_account() {
    use goat2_engine_api::AccountErrorCode as C;
    let one = |status, text: &str| {
        let got = account_signals(&[failed_result(status, text)]);
        assert!(got.len() <= 1, "{got:?}");
        got.into_iter().next()
    };
    let disabled = one(
        Some(403),
        r#"API Error: 403 {"error":"oauth_organization_disabled"}"#,
    )
    .unwrap();
    assert_eq!(disabled.code, Some(C::OrgDisabled));
    let unpaid = one(Some(402), "Gateway fixture billing detail").unwrap();
    assert_eq!(unpaid.code, Some(C::BillingRequired));
    let limited = one(Some(429), "API Error: 429 resets after 1h 2m 3s").unwrap();
    assert!(limited.reset_at_ms.is_some());
    // A failed turn whose text only quotes a code is not an API refusal.
    assert_eq!(one(None, "the log says account_deactivated"), None);
}

/// One model's weekly limit is used up and Claude answers a brief 429: the account pauses, for no stated time.
#[test]
fn a_brief_429_never_takes_the_reset_of_one_models_weekly_limit() {
    use goat2_engine_api::AccountErrorCode as C;
    let now = util::now_ms();
    let hour = 3_600_000;
    let readings = [
        ("five_hour", 12.0, now + 2 * hour),
        ("seven_day", 30.0, now + 90 * hour),
        ("seven_day_opus", 100.0, now + 144 * hour),
    ];
    let retry = json!({"type": "system", "subtype": "api_retry", "attempt": 1, "max_retries": 10,
        "retry_delay_ms": 500, "error_status": 429, "error": "rate_limit_error"});
    let failed = failed_result(Some(429), "API Error: 429 rate_limit_error");
    for frame in [retry.clone(), failed] {
        let got = account_signals_after(&readings, std::slice::from_ref(&frame));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            (got[0].code, got[0].reset_at_ms),
            (Some(C::RateLimit), None)
        );
        assert_eq!(got[0].bucket, None);
    }
    // A used-up limit of the whole account is named, with its own reset.
    let spent = [("five_hour", 100.0, now + 2 * hour), readings[2]];
    let got = account_signals_after(&spent, &[retry]);
    assert_eq!(got[0].code, Some(C::UsageLimit));
    assert_eq!(got[0].bucket.as_deref(), Some("five_hour"));
    assert_eq!(got[0].reset_at_ms, Some(now + 2 * hour));
    // A rejected limit without a reset takes the one of its own window.
    let event = json!({"type": "rate_limit_event", "rate_limit_info": {
        "status": "rejected", "rateLimitType": "five_hour"
    }});
    let got = account_signals_after(&readings, &[event]);
    assert_eq!(got[0].bucket.as_deref(), Some("five_hour"));
    assert_eq!(got[0].reset_at_ms, Some(now + 2 * hour));
}

/// A limit rejected without a percentage is not reported as free by the next event about another limit.
#[test]
fn a_rejected_limit_stays_used_up_in_later_readings() {
    let (inner, mut rx) = tool_redaction_tests::test_inner_with_events("fixture", &[]);
    let mut state = inner.state.lock().unwrap();
    let mut event = |status: &str, kind: &str, used: Option<f64>| {
        let mut info = json!({"status": status, "rateLimitType": kind});
        if let Some(used) = used {
            info["utilization"] = json!(used);
        }
        inner.on_message(
            &mut state,
            &json!({"type": "rate_limit_event", "rate_limit_info": info}),
        );
        tool_redaction_tests::drain_events(&mut rx)
            .into_iter()
            .find_map(|event| match event {
                EngineEvent::ProviderUsage { usage } => Some(usage),
                _ => None,
            })
    };
    let session = |usage: ProviderUsageSnapshot| {
        let mut windows = usage.windows.into_iter();
        windows.find(|w| w.id == "five_hour").unwrap().exhausted
    };
    event("allowed", "five_hour", Some(0.12));
    event("rejected", "five_hour", None);
    let later = event("allowed", "seven_day", Some(0.3)).unwrap();
    assert_eq!(session(later), Some(true));
    event("allowed", "five_hour", None);
    let freed = event("allowed", "seven_day", Some(0.3)).unwrap();
    assert_eq!(session(freed), None);
}

fn said(model: &str, text: &str) -> serde_json::Value {
    json!({"type": "assistant", "message": {"id": format!("msg-{model}"), "model": model,
        "content": [{"type": "text", "text": text}]}})
}

/// The result of a turn that ended as if it were done.
fn done(text: &str) -> serde_json::Value {
    json!({"type": "result", "subtype": "success", "is_error": false, "result": text})
}

fn events_of(frames: &[serde_json::Value]) -> Vec<EngineEvent> {
    let (inner, mut rx) = tool_redaction_tests::test_inner_with_events("fixture", &[]);
    let mut state = inner.state.lock().unwrap();
    state.turn = Some(Turn::new("turn-quota".into(), None, None, None));
    for frame in frames {
        inner.on_message(&mut state, frame);
    }
    tool_redaction_tests::drain_events(&mut rx)
}

const MODEL: &str = "claude-opus-5-5";

fn tool_call() -> serde_json::Value {
    json!({"type": "assistant", "message": {"id": "msg-tool", "model": MODEL, "content": [
        {"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {"command": "ls"}}]}})
}

const SESSION_LIMIT: &str = "You've hit your session limit · resets 5:20pm (Europe/Berlin)";

#[test]
fn a_quota_notice_claude_code_wrote_as_the_answer_is_a_usage_limit() {
    use goat2_engine_api::AccountErrorCode as C;
    let own = "<synthetic>";
    let mut refused = said(own, SESSION_LIMIT);
    refused["error"] = json!("rate_limit");
    let mut quote_and_call = said(MODEL, SESSION_LIMIT);
    let call = tool_call()["message"]["content"][0].clone();
    let blocks = quote_and_call["message"]["content"].as_array_mut();
    blocks.unwrap().push(call);
    for frames in [
        vec![said(own, SESSION_LIMIT), done(SESSION_LIMIT)],
        // The result alone, and one without its text.
        vec![done("You've hit your weekly limit")],
        vec![said(own, "Usage limit reached."), done("")],
        vec![refused.clone(), done(SESSION_LIMIT)],
        // Every wording, with and without its reset.
        vec![done("You've hit your limit")],
        vec![done("You've hit your limit · resets 5pm (UTC)")],
        vec![done("You’ve hit your Opus weekly limit.")],
        vec![done("You're out of extra usage")],
        vec![done("You're out of extra usage · resets 5pm (UTC)")],
        vec![done("Claude AI usage limit reached")],
        vec![done("Claude AI usage limit reached · resets 5pm (UTC)")],
        // Claude Code marked its message as an error, and the result has no text.
        vec![refused.clone(), done("")],
        // The model quoted a notice before a tool call; the stop after it is real.
        vec![said(MODEL, SESSION_LIMIT), tool_call(), done(SESSION_LIMIT)],
        vec![quote_and_call, done(SESSION_LIMIT)],
        // After work of the model.
        vec![
            said("claude-opus-5-5", "I will look."),
            said(own, SESSION_LIMIT),
            done(SESSION_LIMIT),
        ],
    ] {
        let events = events_of(&frames);
        let at = |wanted: fn(&EngineEvent) -> bool| events.iter().position(wanted);
        let limit = at(|e| {
            matches!(
                e,
                EngineEvent::UsageLimited {
                    turn_id: Some(_),
                    ..
                }
            )
        });
        let end = at(|e| {
            matches!(e, EngineEvent::TurnFinished { outcome: TurnOutcome::Failed { reason }, .. }
                if reason.contains("limit"))
        });
        // The host drops a limit that comes after the end of its turn.
        assert!(limit.is_some() && limit < end, "{frames:?}: {events:#?}");
        let codes: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::AccountSignal { signal } => Some(signal.code),
                _ => None,
            })
            .collect();
        assert_eq!(codes, [Some(C::UsageLimit)], "{frames:?}");
    }
}

#[test]
fn a_credit_notice_claude_code_wrote_as_the_answer_is_a_billing_stop() {
    use goat2_engine_api::AccountErrorCode as C;
    let text = "Credit balance is too low";
    let mut refused = said("<synthetic>", text);
    refused["error"] = json!("billing_error");
    for frames in [
        vec![said("<synthetic>", text), done(text)],
        vec![refused, done("")],
    ] {
        let events = events_of(&frames);
        assert!(
            events.iter().any(|e| matches!(e,
            EngineEvent::AccountSignal { signal } if signal.code == Some(C::BillingRequired))),
            "{events:#?}"
        );
        assert!(
            matches!(events.last(), Some(EngineEvent::TurnFinished { outcome: TurnOutcome::Failed { reason }, .. })
            if reason.contains("Plans & Billing")),
            "{events:#?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, EngineEvent::UsageLimited { .. }))
        );
    }
}

#[test]
fn an_answer_that_quotes_a_quota_notice_stays_an_answer() {
    let model = MODEL;
    let blocks = |texts: &[&str]| {
        let blocks: Vec<_> = (texts.iter())
            .map(|t| json!({"type": "text", "text": t}))
            .collect();
        let mut message = said(model, "");
        message["message"]["content"] = json!(blocks);
        message
    };
    let mut refused = said("<synthetic>", SESSION_LIMIT);
    refused["error"] = json!("rate_limit");
    let quoted = format!("The log ends with: {SESSION_LIMIT}");
    let own = "<synthetic>";
    for frames in [
        // Asked to repeat the notice, the model writes exactly it.
        vec![said(model, SESSION_LIMIT), done(SESSION_LIMIT)],
        vec![
            said(model, "Credit balance is too low"),
            done("Credit balance is too low"),
        ],
        vec![said(model, &quoted), done(&quoted)],
        // In several blocks, in one frame or one frame each, whatever part the result repeats.
        vec![
            blocks(&["Usage limit reached", "."]),
            done("Usage limit reached."),
        ],
        vec![
            blocks(&["Usage limit reached", "."]),
            done("Usage limit reached"),
        ],
        vec![blocks(&["Here it is:", SESSION_LIMIT]), done(SESSION_LIMIT)],
        vec![
            said(model, "Usage limit reached"),
            said(model, "."),
            done("Usage limit reached."),
        ],
        vec![said(model, SESSION_LIMIT), done("")],
        // Claude Code was refused, tried again and the model answered.
        vec![
            refused.clone(),
            said(model, SESSION_LIMIT),
            done(SESSION_LIMIT),
        ],
        vec![refused, said(model, "All fixed."), done("All fixed.")],
        vec![done("You've hit your unlimited plan")],
        vec![done("You're out of extra usage ideas")],
        // Claude Code's own text that is no quota stop, or says more than one.
        vec![said(own, &quoted), done(&quoted)],
        vec![
            said(own, "You've hit your stride, no limit"),
            done("You've hit your stride, no limit"),
        ],
        vec![done(&format!(
            "{SESSION_LIMIT}\nI fixed the parser for it."
        ))],
        vec![done(
            "Error during compaction: You've hit your session limit",
        )],
    ] {
        let events = events_of(&frames);
        assert!(
            matches!(
                events.last(),
                Some(EngineEvent::TurnFinished {
                    outcome: TurnOutcome::Done,
                    ..
                })
            ),
            "{frames:?}: {events:#?}"
        );
        assert!(
            !events.iter().any(|e| matches!(
                e,
                EngineEvent::UsageLimited { .. } | EngineEvent::AccountSignal { .. }
            )),
            "{frames:?}: {events:#?}"
        );
    }
}
