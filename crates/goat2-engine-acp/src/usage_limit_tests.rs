use super::*;
use serde_json::json;

#[test]
fn prompt_errors_say_what_happened_to_the_account() {
    use goat2_engine_api::AccountErrorCode as C;
    let error = |code, message: &str, data| PromptError {
        code,
        message: message.into(),
        data,
    };
    let read = |driver, e: &PromptError, auth| {
        let limit = classify_prompt_usage_limit(driver, e, &[]);
        prompt_account_signal(driver, e, auth, limit.as_ref(), 0)
    };
    let agy = error(
        -32603,
        "RESOURCE_EXHAUSTED",
        Some(json!({"error": {"code": 429, "details": [
            {"@type": "type.googleapis.com/google.rpc.ErrorInfo", "metadata": {"quotaResetDelay": "3h"}},
            {"@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "30s"},
        ]}})),
    );
    let got = read("antigravity", &agy, false).unwrap();
    assert_eq!(
        (got.code, got.reset_at_ms),
        (Some(C::UsageLimit), Some(30_000))
    );
    let banned = error(
        -32603,
        "403 PERMISSION_DENIED TOS_VIOLATION: appeal at https://support.google.com/appeal",
        None,
    );
    let got = read("antigravity", &banned, false).unwrap();
    assert_eq!(got.code, Some(C::TosViolation));
    assert_eq!(
        got.appeal_url.as_deref(),
        Some("https://support.google.com/appeal")
    );
    let grok = read("grok", &error(-32003, "slow down", None), false).unwrap();
    assert_eq!(grok.code, Some(C::RateLimit));
    let cursor = read("cursor", &error(429, "free_usage_limit", None), false).unwrap();
    assert_eq!((cursor.code, cursor.http_status), (None, Some(429)));
    let named = read(
        "cursor",
        &error(-32603, "user_api_key_rate_limit", None),
        false,
    )
    .unwrap();
    assert_eq!(named.code, Some(C::UsageLimit));
    let signed_out = read("cursor", &error(-32603, "Not logged in", None), true).unwrap();
    assert_eq!(signed_out.http_status, Some(401));
    assert_eq!(
        read("fx", &error(-32603, "file not found", None), false),
        None
    );
}

/// Antigravity's own words for spent AI credits and an ended sign-in reach the host as such, also
/// when no HTTP status comes with them; a bare 401 or 403 stays a passing refusal.
#[test]
fn antigravity_credits_and_ended_sign_ins_are_named_in_the_signal() {
    use crate::flavor::AcpFlavor;
    use goat2_engine_api::AccountErrorCode as C;
    let flavor = crate::agents::antigravity::Antigravity::default();
    let read = |driver, message: &str| {
        let error = PromptError {
            code: -32603,
            message: message.into(),
            data: None,
        };
        let limit = (driver == "antigravity")
            .then(|| flavor.prompt_usage_limit(&error, &[]))
            .flatten();
        prompt_account_signal(driver, &error, false, limit.as_ref(), 0)
            .map(|signal| (signal.code, signal.http_status))
    };
    for (message, want) in [
        ("Out of AI credits", Some((Some(C::CreditsDepleted), None))),
        (
            "HTTP 429: out of AI credits",
            Some((Some(C::CreditsDepleted), Some(429))),
        ),
        (
            "RESOURCE_EXHAUSTED: model quota reached",
            Some((Some(C::UsageLimit), None)),
        ),
        ("Please sign in", Some((Some(C::CredentialsRevoked), None))),
        (
            "Token has been expired or revoked.",
            Some((Some(C::CredentialsRevoked), None)),
        ),
        (
            "HTTP 403 TOS_VIOLATION: please sign in",
            Some((Some(C::TosViolation), Some(403))),
        ),
        ("HTTP 401 Unauthorized", Some((None, Some(401)))),
        ("HTTP 403 forbidden", Some((None, Some(403)))),
        ("File not found", None),
    ] {
        assert_eq!(read("antigravity", message), want, "{message}");
    }
    assert_eq!(
        read("cursor", "Please sign in"),
        None,
        "the words are Antigravity's"
    );
}

/// Beside a full model only the error's own fields can still close the account, not a request it repeats.
#[test]
fn a_full_models_error_closes_the_account_only_by_its_own_words() {
    use goat2_engine_api::AccountErrorCode as C;
    let code = |message: &str, asked: &str| {
        let error = PromptError {
            code: -32603,
            message: message.into(),
            data: Some(json!({
                "error": {"code": 429, "details": [{"reason": "MODEL_CAPACITY_EXHAUSTED"}]},
                "request": {"text": asked}
            })),
        };
        prompt_account_signal("antigravity", &error, false, None, 0).map(|signal| signal.code)
    };
    for asked in [
        "why does invalid_grant occur?",
        "please sign in",
        "account_deactivated",
        "HTTP 403 tos_violation",
    ] {
        assert_eq!(code("RESOURCE_EXHAUSTED", asked), None, "{asked}");
    }
    assert_eq!(
        code("oauth2: invalid_grant", ""),
        Some(Some(C::CredentialsRevoked))
    );
    // Its causes and details are the error's own words too.
    for data in [
        json!({"error": {"cause": {"message": "oauth2: invalid_grant"}}}),
        json!({"error": {"cause": "oauth2: invalid_grant"}}),
        json!({"cause": {"message": "oauth2: invalid_grant"}}),
        json!({"details": [{"message": "oauth2: invalid_grant"}]}),
    ] {
        let error = PromptError {
            code: -32603,
            message: "RESOURCE_EXHAUSTED: no capacity available".into(),
            data: Some(data),
        };
        let signal = prompt_account_signal("antigravity", &error, false, None, 0);
        assert_eq!(
            signal.and_then(|signal| signal.code),
            Some(C::CredentialsRevoked),
            "{:?}",
            error.data
        );
    }
    // A required sign-in comes before any other reading of the error.
    let signed_out = PromptError {
        code: AUTH_REQUIRED_CODE,
        message: "Authentication required".into(),
        data: Some(json!({"error": {"details": [{"reason": "MODEL_CAPACITY_EXHAUSTED"}]}})),
    };
    let signal = prompt_account_signal("antigravity", &signed_out, true, None, 0);
    assert_eq!(signal.and_then(|signal| signal.http_status), Some(401));
}

/// A prompt error can carry a tool's own refusal. Grok and Cursor also look for such words anywhere in the
/// text, so their verdict alone closes nothing.
#[test]
fn a_refusal_a_tool_met_does_not_close_the_account() {
    let read = |driver, code, message: &str, data, auth| {
        let error = PromptError {
            code,
            message: message.into(),
            data,
        };
        prompt_account_signal(driver, &error, auth, None, 0)
    };
    for driver in ["grok", "fx", "cursor"] {
        for text in [
            "MCP server github failed: HTTP 401 Unauthorized",
            "tool web_fetch failed: HTTP 403 forbidden",
            "Internal error: gh is not logged in",
        ] {
            assert_eq!(
                read(driver, -32603, text, None, true),
                None,
                "{driver} {text}"
            );
            let data = Some(json!({"details": text}));
            assert_eq!(read(driver, -32603, "Internal error", data, true), None);
        }
    }
    // The agent's own refusals still count.
    let refused =
        |code, message, data| read("grok", code, message, data, true).and_then(|s| s.http_status);
    assert_eq!(refused(-32000, "Authentication required", None), Some(401));
    assert_eq!(refused(401, "x", None), Some(401));
    assert_eq!(refused(-32603, "Unauthorized.", None), Some(401));
    assert_eq!(
        refused(-32603, "x", Some(json!({"status": 403}))),
        Some(403)
    );
    // Antigravity states a passing refusal only in its text.
    let agy = read("antigravity", -32603, "HTTP 403 forbidden", None, false);
    assert_eq!(agy.unwrap().http_status, Some(403));
}

#[test]
fn extracts_explicit_utc_and_offset_timestamps_and_rejects_naive() {
    assert_eq!(
        extract_reset_at(
            "Rate limit exceeded, resets at 2026-12-21T15:30:00Z.",
            None,
            &[]
        )
        .as_deref(),
        Some("2026-12-21T15:30:00Z")
    );
    assert_eq!(
        extract_reset_at(
            "quota reached",
            Some(&json!({"details": {"reset_at": "2026-12-21T20:00:00+09:00"}})),
            &[]
        )
        .as_deref(),
        Some("2026-12-21T20:00:00+09:00")
    );
    // Naive timestamp without explicit UTC/offset must be rejected.
    assert_eq!(
        extract_reset_at("resets at 2026-12-21T15:30:00", None, &[]),
        None
    );
    assert_eq!(
        extract_reset_at("resets at not-a-timestamp", None, &[]),
        None
    );
}

#[test]
fn classifies_quota_and_rate_limit_errors_without_false_positives() {
    let err = PromptError {
        code: 429,
        message: "Too many requests".into(),
        data: Some(json!({"resetAt": "2026-12-22T00:00:00Z"})),
    };
    let (msg, reset_at) = classify_prompt_usage_limit("Grok", &err, &[]).unwrap();
    assert!(msg.contains("Grok"));
    assert_eq!(reset_at.as_deref(), Some("2026-12-22T00:00:00Z"));

    let benign = PromptError {
        code: -32603,
        message: "File not found at /tmp/foo".into(),
        data: None,
    };
    assert_eq!(classify_prompt_usage_limit("Grok", &benign, &[]), None);
}

#[test]
fn aside_quota_billing_and_auth_signals_classify_cleanly() {
    use goat2_engine_api::AccountErrorCode as C;
    assert!(is_rate_limit_or_quota(-32603, "weekly credits exhausted"));
    assert!(is_rate_limit_or_quota(-32603, "credit limit reached"));
    assert!(is_rate_limit_or_quota(-32603, "insufficient-credits"));
    assert!(is_rate_limit_or_quota(-32603, "too_many_requests"));
    // Shared rate-limit detector must not false-positive on tool 402 or bare "weekly credits".
    assert!(!is_rate_limit_or_quota(
        -32603,
        "mcp server stripe failed: http 402 payment required"
    ));
    assert!(!is_rate_limit_or_quota(
        -32603,
        "how do weekly credits work?"
    ));

    let rate_err = PromptError {
        code: -32002,
        message: "Fast mode requires usage credits".into(),
        data: Some(json!({"kind": "rate_limited"})),
    };
    let signal = prompt_account_signal("aside", &rate_err, false, None, 0)
        .expect("aside -32002 must produce an account signal");
    assert_eq!(signal.code, Some(C::CreditsDepleted));

    let payment_err = PromptError {
        code: -32603,
        message: "PAYMENT_REQUIRED: Pro plan required".into(),
        data: Some(json!({"kind": "remote_unavailable"})),
    };
    let payment_sig = prompt_account_signal("aside", &payment_err, false, None, 0)
        .expect("aside PAYMENT_REQUIRED must produce an account signal");
    assert_eq!(payment_sig.code, Some(C::BillingRequired));

    let signed_out = PromptError {
        code: -32000,
        message: "Sign in first".into(),
        data: Some(json!({"kind": "signed_out"})),
    };
    let auth_sig = prompt_account_signal("aside", &signed_out, false, None, 0)
        .expect("aside signed_out must produce an auth signal");
    assert_eq!(auth_sig.http_status, Some(401));
}

#[test]
fn classify_aside_prompt_auth_and_usage_helpers_cover_codes_messages_and_negatives() {
    use goat2_engine_api::AccountErrorCode as C;

    // Auth errors: -32000 signed_out / auth_required, HTTP 401, and -32002 with auth wording.
    for err in [
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "Sign in first".into(),
            data: Some(json!({"kind": "signed_out"})),
        },
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "The openai-codex sign-in has expired.".into(),
            data: Some(json!({"kind": "auth_required"})),
        },
        PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: "Signed out of Aside".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "The openai-codex sign-in has expired.".into(),
            data: None,
        },
    ] {
        assert!(
            classify_aside_prompt_auth_error(&err).is_some(),
            "expected auth classification for {err:?}"
        );
        assert_eq!(
            classify_aside_prompt_usage_limit(&err, &[]),
            None,
            "auth errors must never be classified as usage limits: {err:?}"
        );
        let sig = prompt_account_signal("aside", &err, false, None, 0).unwrap();
        assert_eq!(sig.http_status, Some(401), "{err:?}");
    }

    // Quota / credit / billing errors with reset_at extraction and secret redaction.
    let secret = "aside_secret_tok_987654321";
    let quota_err = PromptError {
        code: ASIDE_RATE_LIMITED_CODE,
        message: format!("Weekly credits exhausted for {secret}"),
        data: Some(json!({
            "kind": "rate_limited",
            "resetsAt": "2026-12-30T00:00:00Z"
        })),
    };
    let (msg, reset_at) = classify_aside_prompt_usage_limit(&quota_err, &[secret.into()]).unwrap();
    assert!(msg.contains("Aside usage limit reached"), "{msg}");
    assert!(!msg.contains(secret), "secret leaked: {msg}");
    assert_eq!(reset_at.as_deref(), Some("2026-12-30T00:00:00Z"));
    let quota_sig =
        prompt_account_signal("aside", &quota_err, false, Some(&(msg, reset_at)), 0).unwrap();
    assert_eq!(quota_sig.code, Some(C::CreditsDepleted));
    assert!(quota_sig.reset_at_ms.is_some());

    for (code, message, data, want_code) in [
        (
            ASIDE_RATE_LIMITED_CODE,
            "Too many requests",
            Some(json!({"kind": "rate_limited"})),
            C::RateLimit,
        ),
        (
            -32603,
            "credit limit reached for this workspace",
            None,
            C::CreditsDepleted,
        ),
        (-32603, "quota exhausted", None, C::UsageLimit),
        (-32603, "TOO_MANY_REQUESTS", None, C::RateLimit),
        (
            -32603,
            "PAYMENT_REQUIRED: upgrade to Pro",
            Some(json!({"kind": "remote_unavailable"})),
            C::BillingRequired,
        ),
    ] {
        let err = PromptError {
            code,
            message: message.into(),
            data,
        };
        assert_eq!(classify_aside_prompt_auth_error(&err), None, "{message}");
        let limit = classify_aside_prompt_usage_limit(&err, &[]);
        assert!(limit.is_some(), "expected usage limit for {message}");
        if want_code == C::BillingRequired {
            assert!(
                limit.as_ref().unwrap().0.contains("billing"),
                "billing refusal should not tell user to try again later: {:?}",
                limit
            );
        }
        let sig = prompt_account_signal("aside", &err, false, limit.as_ref(), 0).unwrap();
        assert_eq!(sig.code, Some(want_code), "{message}");
        if want_code == C::RateLimit {
            let sig_no_limit = prompt_account_signal("aside", &err, false, None, 0).unwrap();
            assert_eq!(sig_no_limit.code, Some(C::RateLimit), "{message}");
        }
    }

    // Confirmed Aside auth error (-32000) supersedes weaker rate/usage limit text.
    let auth_with_429 = PromptError {
        code: ASIDE_AUTH_REQUIRED_CODE,
        message: "HTTP 429 quota exceeded while verifying sign-in".into(),
        data: Some(json!({"kind": "auth_required"})),
    };
    let auth_429_sig = prompt_account_signal("aside", &auth_with_429, false, None, 0).unwrap();
    assert_eq!(auth_429_sig.http_status, Some(401));
    assert_eq!(auth_429_sig.code, None);

    // Negative cases: closed browser (ASCII & curly apostrophe), tool 401/402/403 refusals,
    // non-account kinds carrying limit keywords, and benign errors must NOT trigger auth or usage limits.
    for err in [
        PromptError {
            code: -32603,
            message: "Aside isn\u{2019}t running. Open Aside and sign in first.".into(),
            data: Some(json!({"kind": "browser_closed"})),
        },
        PromptError {
            code: -32603,
            message: "Aside isn't running. Open Aside and sign in first.".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "MCP server github failed: HTTP 401 Unauthorized".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "MCP server linear failed: user is not signed in".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "Tool browser failed: please sign in first".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "MCP server stripe failed: HTTP 402 Payment Required".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "Internal error".into(),
            data: Some(json!({"toolOutput": "PAYMENT_REQUIRED: upgrade to Pro"})),
        },
        PromptError {
            code: -32603,
            message: "Internal error: gh is not logged in".into(),
            data: None,
        },
        PromptError {
            code: -32602,
            message: "Model foo/bar is not available for this account (upgrade to Pro).".into(),
            data: Some(json!({"kind": "invalid_selection"})),
        },
        PromptError {
            code: -32603,
            message: "The remote host is offline (HTTP 429)".into(),
            data: Some(json!({"kind": "aside_offline"})),
        },
        PromptError {
            code: -32603,
            message: "How do weekly credits work?".into(),
            data: None,
        },
    ] {
        assert_eq!(
            classify_aside_prompt_auth_error(&err),
            None,
            "unexpected auth classification: {err:?}"
        );
        assert_eq!(
            classify_aside_prompt_usage_limit(&err, &[]),
            None,
            "unexpected usage limit classification: {err:?}"
        );
        assert_eq!(
            prompt_account_signal("aside", &err, false, None, 0),
            None,
            "unexpected account signal: {err:?}"
        );
    }
}
