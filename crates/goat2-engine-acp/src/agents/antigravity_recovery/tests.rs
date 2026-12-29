use serde_json::json;

use super::*;

fn prompt_err(code: i32, message: &str, data: Option<Value>) -> PromptError {
    PromptError {
        code,
        message: message.to_owned(),
        data,
    }
}

#[test]
fn classifies_transient_transport_drop_and_requests_restart_without_retiring_session() {
    let err = prompt_err(
        -32603,
        "stream closed: HTTP2 error RST_STREAM before response completed",
        None,
    );
    let plan = classify_prompt_error(&err).expect("should classify transport drop");
    assert!(matches!(
        plan.failure,
        AntigravityMidTurnFailure::TransientTransportDrop { .. }
    ));
    assert!(plan.restart_process);
    assert!(!plan.retire_session);
    assert!(plan.usage_limit_reset_at.is_none());
    assert!(
        plan.user_message
            .as_deref()
            .unwrap_or_default()
            .contains("connection dropped mid-turn")
    );
}

#[test]
fn classifies_quota_exhausted_with_nested_timestamp_without_restart_even_on_internal_code() {
    let err = prompt_err(
        -32603,
        "RESOURCE_EXHAUSTED: model quota reached",
        Some(json!({
            "details": [
                { "quotaResetTimeStamp": "2026-12-13T04:30:00Z" }
            ]
        })),
    );
    let plan = classify_prompt_error(&err).expect("should classify quota exhausted");
    assert_eq!(
        plan.failure,
        AntigravityMidTurnFailure::QuotaExhausted {
            reset_timestamp: Some("2026-12-13T04:30:00Z".into()),
            message: "RESOURCE_EXHAUSTED: model quota reached".into(),
        }
    );
    assert!(
        !plan.restart_process,
        "quota errors must not thrash restarts even on -32603"
    );
    assert!(!plan.retire_session);
    assert_eq!(
        plan.usage_limit_reset_at.as_deref(),
        Some("2026-12-13T04:30:00Z")
    );
    assert!(
        plan.user_message
            .as_deref()
            .unwrap_or_default()
            .contains("2026-12-13T04:30:00Z")
    );
}

#[test]
fn extracts_inline_quota_timestamp_and_rejects_malformed_rfc3339_for_usage_limited_event() {
    let ok_err = prompt_err(
        -32603,
        r#"429 Too Many Requests: {"quotaResetTimeStamp":"2026-12-13T05:00:00+09:00"}"#,
        None,
    );
    let ok_plan = classify_prompt_error(&ok_err).expect("inline quota timestamp");
    assert_eq!(
        ok_plan.usage_limit_reset_at.as_deref(),
        Some("2026-12-13T05:00:00+09:00")
    );

    let bad_ts_err = prompt_err(
        -32603,
        "429 Too Many Requests: quotaResetTimeStamp=not-a-valid-date",
        None,
    );
    let bad_plan = classify_prompt_error(&bad_ts_err).expect("still classifies quota");
    assert_eq!(
        bad_plan.usage_limit_reset_at, None,
        "malformed timestamps must not be emitted as UsageLimited.reset_at"
    );
    assert!(
        !bad_plan
            .user_message
            .as_deref()
            .unwrap_or_default()
            .contains("not-a-valid-date"),
        "malformed reset_timestamp must not be interpolated into user_message"
    );

    assert!(!is_valid_rfc3339_timestamp("2026-02-31T00:00:00Z"));
    assert!(!is_valid_rfc3339_timestamp("2026-04-31T00:00:00Z"));
    assert!(is_valid_rfc3339_timestamp("2024-02-29T00:00:00Z"));
    assert!(!is_valid_rfc3339_timestamp("2025-02-29T00:00:00Z"));
    assert!(is_valid_rfc3339_timestamp("1970-01-01T00:00:00Z"));
    assert!(is_valid_rfc3339_timestamp("2026-12-31T23:59:60.123456Z"));
    assert!(!is_valid_rfc3339_timestamp("1969-12-31T23:59:59Z"));
    assert!(!is_valid_rfc3339_timestamp("2026-01-01T24:00:00Z"));
    assert!(!is_valid_rfc3339_timestamp("2026-01-01T00:00+09:00"));
    assert!(!is_valid_rfc3339_timestamp("2026-01-01T00:00Z"));
    assert!(!is_valid_rfc3339_timestamp(
        "2026-01-01T00:00:00.123456789012345678901Z"
    ));
}

#[test]
fn classifies_corrupted_thinking_signature_and_retires_session() {
    let err = prompt_err(
        -32603,
        "Invalid thought signature in conversation history (thinking signature mismatch)",
        None,
    );
    let plan = classify_prompt_error(&err).expect("should classify corrupted signature");
    assert!(matches!(
        plan.failure,
        AntigravityMidTurnFailure::CorruptedThinkingSignature { .. }
    ));
    assert!(plan.restart_process);
    assert!(plan.retire_session);
    assert!(
        plan.user_message
            .as_deref()
            .unwrap_or_default()
            .contains("corrupted thinking signature")
    );

    // Echoed JSON key without any failure/corruption context must NOT falsely retire a session.
    let benign_key_err = prompt_err(
        -32602,
        "invalid parameter",
        Some(json!({"thoughtSignature": ""})),
    );
    assert!(
        classify_prompt_error(&benign_key_err).is_none(),
        "benign JSON field key must not trigger CorruptedThinkingSignature"
    );
}

#[test]
fn auth_required_errors_take_precedence_over_recovery_classifier() {
    let err = prompt_err(-32000, "Authentication required", None);
    assert!(classify_prompt_error(&err).is_none());
}

#[test]
fn ignores_ordinary_non_recovery_prompt_errors() {
    let err = prompt_err(-32602, "invalid parameter: prompt text was empty", None);
    assert!(classify_prompt_error(&err).is_none());
}

#[test]
fn stderr_classifier_gates_severity_ignores_quota_and_benign_logs_and_retires_corrupt_sig() {
    assert!(matches!(
        classify_stderr_line("ERROR: grpc unavailable: transport closing"),
        StderrLine::Fail(_)
    ));
    assert!(matches!(
        classify_stderr_line("E1213 10:00:00.000000 12345 stream.cc:88] invalid thought signature"),
        StderrLine::FailAndRetire(_)
    ));
    // Quota stderr lines must be ignored so session/prompt emits UsageLimited without killing.
    assert_eq!(
        classify_stderr_line(
            "E1213 10:00:00.000000 12345 rpc.cc:12] RESOURCE_EXHAUSTED quotaResetTimeStamp=2026-12-13T06:00:00Z"
        ),
        StderrLine::Ignore
    );
    // Benign INFO/WARN/DEBUG lines mentioning 429, GOAWAY, or thought_signature must be ignored.
    assert_eq!(
        classify_stderr_line("I1213 10:00:00.000000 429 foo.rs:429] sent 429 bytes"),
        StderrLine::Ignore
    );
    assert_eq!(
        classify_stderr_line("WARN: HTTP/2 GOAWAY received, reconnecting"),
        StderrLine::Ignore
    );
    assert_eq!(
        classify_stderr_line("DEBUG: attached thought_signature to turn request"),
        StderrLine::Ignore
    );
    assert_eq!(classify_stderr_line("INFO ready"), StderrLine::Ignore);

    // Fatal HARNESS_FAILURE_LOG carrying a corrupted thought signature upgrades to FailAndRetire.
    use crate::flavor::AcpFlavor;
    let flavor = crate::agents::antigravity::Antigravity::default();
    assert!(matches!(
        flavor.stderr_line_with_secrets(
            "E1213 10:00:00.000000 1234 local_connection.py:88] harness stderr: Agent run failed: Invalid thought signature",
            &[]
        ),
        StderrLine::FailAndRetire(_)
    ));
}

#[test]
fn recovery_classifier_scrubs_secrets_and_extra_session_secrets_before_truncation() {
    let extra = vec!["my-opaque-mcp-token-xyz".to_owned()];
    let err = prompt_err(
        -32603,
        "stream closed: Authorization: Bearer sk-secret-1234567890abcdef token=my-opaque-mcp-token-xyz",
        None,
    );
    let plan = classify_prompt_error_with_secrets(&err, &extra).expect("transport drop");
    let msg = plan.user_message.unwrap_or_default();
    assert!(!msg.contains("sk-secret-1234567890abcdef"), "{msg}");
    assert!(!msg.contains("my-opaque-mcp-token-xyz"), "{msg}");

    // Place the opaque secret straddling char 240 so pre-truncation redaction is proven.
    let padding = "x".repeat(205);
    let long_stderr = format!("ERROR: stream reset {padding} my-opaque-mcp-token-xyz tail");
    let stderr = classify_stderr_line_with_secrets(&long_stderr, &extra);
    let StderrLine::Fail(smsg) = stderr else {
        panic!("expected StderrLine::Fail, got {stderr:?}");
    };
    assert!(
        !smsg.contains("my-opaque-mcp-token"),
        "partial secret leaked: {smsg}"
    );
}

#[test]
fn retired_sessions_is_shared_on_clone_and_bounded() {
    let retired = RetiredSessions::default();
    let cloned = retired.clone();
    retired.retire("sess-corrupt-1");
    assert!(cloned.is_retired("sess-corrupt-1"));
    assert!(!cloned.is_retired("sess-clean-1"));

    for i in 0..(MAX_RETIRED_SESSIONS + 5) {
        retired.retire(&format!("sess-fill-{i}"));
    }
    assert!(
        !retired.is_retired("sess-corrupt-1"),
        "oldest retired session must be evicted once capacity is exceeded"
    );
    assert!(retired.is_retired(&format!("sess-fill-{}", MAX_RETIRED_SESSIONS + 4)));
}

#[test]
fn quota_reached_without_429_or_resource_exhausted_classifies_as_quota_without_restart() {
    for message in [
        "third-party quota reached",
        "5-hour usage limit reached",
        "Internal error: Individual quota reached, resets in about 128 h",
    ] {
        let err = prompt_err(-32603, message, None);
        let plan = classify_prompt_error(&err)
            .unwrap_or_else(|| panic!("{message:?} must classify as quota exhausted"));
        assert_eq!(
            plan.failure,
            AntigravityMidTurnFailure::QuotaExhausted {
                reset_timestamp: None,
                message: message.into(),
            },
            "{message:?}"
        );
        assert!(
            !plan.restart_process,
            "{message:?}: a quota stop must not restart the agent process on -32603"
        );
        assert!(!plan.retire_session, "{message:?}");
        assert_eq!(plan.usage_limit_reset_at, None, "{message:?}");
    }

    // The marker may also arrive only in error.data.
    let data_only = prompt_err(
        -32603,
        "Internal error",
        Some(json!({ "reason": "third-party quota reached" })),
    );
    assert!(matches!(
        classify_prompt_error(&data_only).map(|plan| plan.failure),
        Some(AntigravityMidTurnFailure::QuotaExhausted { .. })
    ));
}

#[test]
fn unrelated_internal_errors_stay_unclassified() {
    for message in [
        "Internal error",
        "Internal error: unexpected nil pointer in tool dispatcher",
        "Internal error: failed to read quota settings file",
        "Internal error: target reached end of input",
        "Internal error: disk usage limit reached",
    ] {
        let err = prompt_err(-32603, message, None);
        assert!(
            classify_prompt_error(&err).is_none(),
            "{message:?} must keep the default -32603 restart path"
        );
    }
}

#[test]
fn spent_ai_credits_are_a_usage_limit_that_names_the_credits() {
    for (message, data) in [
        ("Out of AI credits", None),
        (
            "Internal error: AI credits are required for this model",
            None,
        ),
        ("Organization prepaid AI credits are empty", None),
        ("Your credits depleted before the turn finished", None),
        ("Credit limit reached for this billing period", None),
        (
            "Internal error",
            Some(json!({"details": [{"reason": "INSUFFICIENT_G1_CREDITS_BALANCE"}]})),
        ),
    ] {
        let err = prompt_err(-32603, message, data);
        let plan = classify_prompt_error(&err)
            .unwrap_or_else(|| panic!("{message:?} must be a usage limit"));
        assert!(
            matches!(
                plan.failure,
                AntigravityMidTurnFailure::QuotaExhausted { .. }
            ),
            "{message:?}: {plan:?}"
        );
        assert!(!plan.restart_process && !plan.retire_session, "{message:?}");
        assert!(
            plan.user_message
                .as_deref()
                .is_some_and(|m| m.contains("AI credits")),
            "{message:?}: {plan:?}"
        );
        assert_eq!(
            account_error_code(&err),
            Some(AccountErrorCode::CreditsDepleted),
            "{message:?}"
        );
    }
    let with_reset = prompt_err(
        -32603,
        "Out of AI credits",
        Some(json!({"quotaResetTimeStamp": "2026-12-28T00:00:00Z"})),
    );
    assert_eq!(
        classify_prompt_error(&with_reset)
            .and_then(|plan| plan.usage_limit_reset_at)
            .as_deref(),
        Some("2026-12-28T00:00:00Z")
    );
}

#[test]
fn a_plan_quota_that_only_offers_ai_credits_stays_a_quota_stop() {
    let err = prompt_err(
        -32603,
        "Model quota reached. Turn on AI credits to keep going.",
        None,
    );
    let plan = classify_prompt_error(&err).expect("a quota stop");
    assert!(
        !plan.user_message.unwrap_or_default().contains("AI credits"),
        "the plan quota ended, not the credits"
    );
    assert_eq!(account_error_code(&err), None);
    // Another provider's credits, and agy's own notes about the setting, are no exhaustion.
    for message in [
        "billing export failed: xai credits report missing",
        "AI credits are on. Send your message again to continue.",
        "Failed to enable AI credits: request timed out",
    ] {
        let err = prompt_err(-32603, message, None);
        assert_eq!(classify_prompt_error(&err), None, "{message:?}");
        assert_eq!(account_error_code(&err), None, "{message:?}");
    }
}

#[test]
fn only_a_stated_revocation_closes_the_sign_in() {
    for (message, data) in [
        ("oauth2: invalid_grant", None),
        ("Token has been expired or revoked.", None),
        ("HTTP 401: Please sign in again to continue", None),
        (
            "Internal error",
            Some(json!({"error": {"error_description": "Token has been expired or revoked."}})),
        ),
    ] {
        assert_eq!(
            account_error_code(&prompt_err(-32603, message, data)),
            Some(AccountErrorCode::CredentialsRevoked),
            "{message:?}"
        );
    }
    for message in [
        "HTTP 401 Unauthorized",
        "403 forbidden",
        "Authentication required",
        "Please sign in to view account usage",
        "MCP server drive failed: Token has been expired or revoked.",
        "tool web_fetch failed: please sign in",
    ] {
        assert_eq!(
            account_error_code(&prompt_err(-32603, message, None)),
            None,
            "{message:?}"
        );
    }
}
