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
