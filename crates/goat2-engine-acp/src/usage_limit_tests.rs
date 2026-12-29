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
    // Aside-specific markers stay out of shared is_rate_limit_or_quota while classifying cleanly
    // through Aside's dedicated prompt usage-limit classifier.
    for msg in [
        "out of weekly credits",
        "credit limit reached",
        "insufficient-credits",
        "too_many_requests",
    ] {
        assert!(!is_rate_limit_or_quota(-32603, msg), "{msg}");
        let err = PromptError {
            code: -32603,
            message: msg.into(),
            data: None,
        };
        assert!(
            classify_aside_prompt_usage_limit(&err, &[]).is_some(),
            "{msg}"
        );
    }
    // Pre-existing shared "credits exhausted" still matches, and Aside maps weekly credits to CreditsDepleted.
    assert!(is_rate_limit_or_quota(-32603, "weekly credits exhausted"));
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

    // Aside's own auth errors: -32000 signed_out / auth_required, HTTP 401, and -32002 with auth wording.
    for err in [
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "Sign in first".into(),
            data: Some(json!({"kind": "signed_out"})),
        },
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "Your Aside sign-in has expired.".into(),
            data: Some(json!({"kind": "auth_required"})),
        },
        PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: "Signed out of Aside".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "Invalid Aside API token".into(),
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

#[test]
fn aside_classifier_hardening_blocks_tool_prose_non_aside_broadening_and_bare_32002() {
    use goat2_engine_api::AccountErrorCode as C;

    // P2-1: Tool/MCP error prose must never trigger account-level CreditsDepleted,
    // UsageLimited, RateLimit, BillingRequired, or AuthRequired quarantine.
    for err in [
        PromptError {
            code: -32603,
            message: "MCP server stripe failed: insufficient credits".into(),
            data: None,
        },
        PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: "MCP server stripe failed: insufficient credits".into(),
            data: Some(json!({"kind": "rate_limited"})),
        },
        PromptError {
            code: -32603,
            message: "MCP server linear failed: too_many_requests".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "Tool browser failed: weekly credits exhausted".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "Tool api failed: credit limit reached".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "MCP server github failed: HTTP 429 Too Many Requests".into(),
            data: None,
        },
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "MCP server github failed: sign-in has expired".into(),
            data: Some(json!({"kind": "auth_required"})),
        },
        PromptError {
            code: -32603,
            message: "MCP server billing failed: credit balance is too low".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "Internal error".into(),
            data: Some(json!({"toolOutput": "quota exhausted"})),
        },
        PromptError {
            code: -32603,
            message: "Internal error".into(),
            data: Some(json!({"toolOutput": {"status": 401, "error": "invalid_grant"}})),
        },
    ] {
        assert_eq!(
            classify_aside_prompt_auth_error(&err),
            None,
            "tool/MCP error must not trigger Aside auth: {err:?}"
        );
        assert_eq!(
            classify_aside_prompt_usage_limit(&err, &[]),
            None,
            "tool/MCP error must not trigger Aside usage limit: {err:?}"
        );
        assert_eq!(
            prompt_account_signal("aside", &err, false, None, 0),
            None,
            "tool/MCP error must not trigger Aside account signal: {err:?}"
        );
    }

    // Shared classify_prompt_usage_limit must also ignore tool/MCP error prose.
    let mcp_credits = PromptError {
        code: -32603,
        message: "MCP server stripe failed: insufficient credits".into(),
        data: None,
    };
    assert_eq!(classify_prompt_usage_limit("Grok", &mcp_credits, &[]), None);

    // P2-2: Keep Aside-specific markers ("credit limit", "too_many_requests",
    // "insufficient-credits", "out of weekly credits", "fast mode requires usage credits")
    // out of shared is_rate_limit_or_quota so non-Aside drivers are not broadened.
    for aside_only in [
        "credit limit reached",
        "too_many_requests",
        "insufficient-credits",
        "out of weekly credits",
        "fast mode requires usage credits",
    ] {
        assert!(
            !is_rate_limit_or_quota(-32603, aside_only),
            "shared detector must not broaden on Aside-only marker: {aside_only}"
        );
        let err = PromptError {
            code: -32603,
            message: aside_only.into(),
            data: None,
        };
        assert_eq!(
            classify_prompt_usage_limit("Grok", &err, &[]),
            None,
            "non-Aside driver must not broaden on: {aside_only}"
        );
        assert!(
            classify_aside_prompt_usage_limit(&err, &[]).is_some(),
            "Aside classifier must still classify: {aside_only}"
        );
        assert!(
            prompt_account_signal("aside", &err, false, None, 0).is_some(),
            "Aside account signal must still classify: {aside_only}"
        );
    }

    // P2-3: RPC code -32002 (ACP RESOURCE_NOT_FOUND) must require kind == "rate_limited"
    // or matching rate-limit/credit text, never treating arbitrary -32002 as rate-limited.
    for not_rate_limited in [
        PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: "Resource not found".into(),
            data: None,
        },
        PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: "Resource not found: file:///missing.txt".into(),
            data: Some(json!({"kind": "resource_not_found"})),
        },
        PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: "How do weekly credits work?".into(),
            data: None,
        },
    ] {
        assert_eq!(
            classify_aside_prompt_auth_error(&not_rate_limited),
            None,
            "bare -32002 must not trigger auth: {not_rate_limited:?}"
        );
        assert_eq!(
            classify_aside_prompt_usage_limit(&not_rate_limited, &[]),
            None,
            "bare -32002 must not trigger usage limit: {not_rate_limited:?}"
        );
        assert_eq!(
            prompt_account_signal("aside", &not_rate_limited, false, None, 0),
            None,
            "bare -32002 must not trigger account signal: {not_rate_limited:?}"
        );
    }

    // Positive -32002 cases: explicit kind == "rate_limited" OR matching rate-limit/credit text.
    for (message, data, want_code) in [
        (
            "Slow down",
            Some(json!({"kind": "rate_limited"})),
            C::RateLimit,
        ),
        ("Too many requests", None, C::RateLimit),
        ("too_many_requests", None, C::RateLimit),
        ("Weekly credits exhausted", None, C::CreditsDepleted),
    ] {
        let err = PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: message.into(),
            data,
        };
        assert!(
            classify_aside_prompt_usage_limit(&err, &[]).is_some(),
            "-32002 with kind/text must classify as usage limit: {err:?}"
        );
        let sig = prompt_account_signal("aside", &err, false, None, 0)
            .expect("-32002 with kind/text must emit account signal");
        assert_eq!(sig.code, Some(want_code), "{err:?}");
    }
}

#[test]
fn aside_round2_hardening_covers_compound_tools_multiline_paths_billing_priority_and_connected_providers()
 {
    use goat2_engine_api::AccountErrorCode as C;

    // P1-1 & P2-3: Compound tool/MCP/connector/plugin/OS-path errors and joined stderr
    // where the final error is unrelated must never trigger auth, usage limit, or account signal.
    for err in [
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "browser_navigate failed: HTTP 401 Unauthorized".into(),
            data: Some(json!({"kind": "auth_required"})),
        },
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "web_fetch failed: 401 Unauthorized".into(),
            data: Some(json!({"kind": "auth_required"})),
        },
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "Connector github: sign-in has expired".into(),
            data: Some(json!({"kind": "auth_required"})),
        },
        PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: "McpError: insufficient credits".into(),
            data: Some(json!({"kind": "rate_limited"})),
        },
        PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: "ToolError: insufficient credits".into(),
            data: Some(json!({"kind": "rate_limited"})),
        },
        PromptError {
            code: -32603,
            message: "toolOutput: quota exhausted".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "Plugin stripe failed: credit balance is too low".into(),
            data: None,
        },
        PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: "ENOSPC: disk quota exceeded, write".into(),
            data: Some(json!({"kind": "rate_limited"})),
        },
        PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: "open /tmp/build-14291/out: no such file".into(),
            data: Some(json!({"kind": "rate_limited"})),
        },
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "Sign in first\nNetwork error".into(),
            data: Some(json!({"kind": "signed_out"})),
        },
        PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: "Resource not found: file:///repo/src/rate_limit.rs".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "failed reading src/rate_limit.rs".into(),
            data: None,
        },
    ] {
        assert_eq!(
            classify_aside_prompt_auth_error(&err),
            None,
            "unexpected auth for {err:?}"
        );
        assert_eq!(
            classify_aside_prompt_usage_limit(&err, &[]),
            None,
            "unexpected usage limit for {err:?}"
        );
        assert_eq!(
            prompt_account_signal("aside", &err, false, None, 0),
            None,
            "unexpected account signal for {err:?}"
        );
    }

    // P2-1: Real Aside errors that mention tools or follow an earlier tool failure line must still recover.
    let multi_line_credits = PromptError {
        code: ASIDE_RATE_LIMITED_CODE,
        message: "MCP server linear failed to start\nWeekly credits exhausted".into(),
        data: Some(json!({"kind": "rate_limited"})),
    };
    assert!(classify_aside_prompt_usage_limit(&multi_line_credits, &[]).is_some());
    assert_eq!(
        prompt_account_signal("aside", &multi_line_credits, false, None, 0).and_then(|s| s.code),
        Some(C::CreditsDepleted)
    );

    let tool_rate = PromptError {
        code: ASIDE_RATE_LIMITED_CODE,
        message: "429 Too Many Requests: tool calls per minute exceeded".into(),
        data: Some(json!({"kind": "rate_limited"})),
    };
    assert!(classify_aside_prompt_usage_limit(&tool_rate, &[]).is_some());
    assert_eq!(
        prompt_account_signal("aside", &tool_rate, false, None, 0).and_then(|s| s.code),
        Some(C::RateLimit)
    );

    let aside_login_tools = PromptError {
        code: ASIDE_AUTH_REQUIRED_CODE,
        message: "You are not signed in. Run aside login to use Aside tools.".into(),
        data: Some(json!({"kind": "signed_out"})),
    };
    assert!(classify_aside_prompt_auth_error(&aside_login_tools).is_some());
    assert_eq!(
        prompt_account_signal("aside", &aside_login_tools, false, None, 0)
            .and_then(|s| s.http_status),
        Some(401)
    );

    // P2-2: Shared Grok limits mentioning tool use or tool metadata in error.data must NOT be dropped.
    let grok_tool_rate = PromptError {
        code: -32603,
        message: "Rate limit exceeded for tool use".into(),
        data: None,
    };
    assert!(classify_prompt_usage_limit("Grok", &grok_tool_rate, &[]).is_some());

    let grok_tool_data = PromptError {
        code: -32603,
        message: "Too many requests".into(),
        data: Some(json!({"request": "tools/call"})),
    };
    assert!(classify_prompt_usage_limit("Grok", &grok_tool_data, &[]).is_some());

    // P2-4: Weekly credits exhausted mentioning Upgrade to Pro must stay CreditsDepleted with reset_at.
    let credits_with_upsell = PromptError {
        code: ASIDE_RATE_LIMITED_CODE,
        message: "Weekly credits exhausted. Upgrade to Pro for more, or try again after 2026-12-30T00:00:00Z".into(),
        data: Some(json!({"kind": "rate_limited"})),
    };
    let (upsell_msg, upsell_reset) =
        classify_aside_prompt_usage_limit(&credits_with_upsell, &[]).unwrap();
    assert!(
        upsell_msg.contains("Aside usage limit reached"),
        "expected usage limit message, got: {upsell_msg}"
    );
    assert_eq!(upsell_reset.as_deref(), Some("2026-12-30T00:00:00Z"));
    let upsell_sig = prompt_account_signal("aside", &credits_with_upsell, false, None, 0).unwrap();
    assert_eq!(upsell_sig.code, Some(C::CreditsDepleted));
    assert!(upsell_sig.reset_at_ms.is_some());

    // P2-5: Connected provider sign-in expiry names the provider in AuthRequired and does NOT
    // emit an account-wide 401 quarantine for Aside itself.
    let connected_expired = PromptError {
        code: ASIDE_AUTH_REQUIRED_CODE,
        message: "The openai-codex sign-in has expired.".into(),
        data: Some(json!({"kind": "auth_required"})),
    };
    let connected_msg = classify_aside_prompt_auth_error(&connected_expired).unwrap();
    assert!(
        connected_msg.contains("openai-codex"),
        "expected connected provider name in message: {connected_msg}"
    );
    assert_eq!(
        classify_aside_prompt_usage_limit(&connected_expired, &[]),
        None
    );
    assert_eq!(
        prompt_account_signal("aside", &connected_expired, false, None, 0),
        None
    );

    // Aside's own sign-in expiry still emits a 401 account signal.
    let aside_expired = PromptError {
        code: ASIDE_AUTH_REQUIRED_CODE,
        message: "The aside sign-in has expired.".into(),
        data: Some(json!({"kind": "auth_required"})),
    };
    assert!(classify_aside_prompt_auth_error(&aside_expired).is_some());
    assert_eq!(
        prompt_account_signal("aside", &aside_expired, false, None, 0).and_then(|s| s.http_status),
        Some(401)
    );
}

#[test]
fn aside_round3_hardening_closes_loose_auth_grok_failed_prefix_trailing_lines_and_scoped_reset() {
    use goat2_engine_api::AccountErrorCode as C;

    // P1-1: Unrelated errors containing 401/token/auth/unauthorized must NEVER emit AuthRequired or 401.
    for err in [
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "prompt is too long: 240123 tokens > 200000 maximum".into(),
            data: Some(json!({"kind": "auth_required"})),
        },
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "Unexpected token < in JSON at position 4012".into(),
            data: Some(json!({"kind": "auth_required"})),
        },
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "request req_84017 timed out while loading the OAuth page".into(),
            data: Some(json!({"kind": "auth_required"})),
        },
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "Failed to fetch https://api.github.com/user: 401 Unauthorized".into(),
            data: Some(json!({"kind": "auth_required"})),
        },
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "GitHub API error: 401 Unauthorized".into(),
            data: Some(json!({"kind": "auth_required"})),
        },
        PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "browser_navigate: HTTP 401 Unauthorized".into(),
            data: Some(json!({"kind": "auth_required"})),
        },
        // P3-1: Scoped npm packages, file:line:col, MCPServerError, and third-party server prose.
        PromptError {
            code: -32603,
            message: "Cannot find package '@upstash/ratelimit'".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "rate_limit.rs:12:3 parse error".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "Server stripe returned insufficient credits".into(),
            data: None,
        },
        PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: "MCPServerError stripe: too_many_requests".into(),
            data: Some(json!({"kind": "rate_limited"})),
        },
    ] {
        assert_eq!(
            classify_aside_prompt_auth_error(&err),
            None,
            "unexpected auth for {err:?}"
        );
        assert_eq!(
            classify_aside_prompt_usage_limit(&err, &[]),
            None,
            "unexpected usage limit for {err:?}"
        );
        assert_eq!(
            prompt_account_signal("aside", &err, false, None, 0),
            None,
            "unexpected account signal for {err:?}"
        );
    }

    // P2-1: Provider/request/model/turn "failed:" and "Tool use rate limit exceeded" must NOT be dropped.
    for (msg, want_code) in [
        ("Request failed: 429 Too Many Requests", C::RateLimit),
        (
            "Model request failed: Weekly credits exhausted",
            C::CreditsDepleted,
        ),
        ("Turn failed: insufficient-credits", C::CreditsDepleted),
        ("Tool use rate limit exceeded", C::RateLimit),
    ] {
        let err = PromptError {
            code: -32603,
            message: msg.into(),
            data: None,
        };
        assert!(
            classify_aside_prompt_usage_limit(&err, &[]).is_some(),
            "Aside must classify: {msg}"
        );
        assert_eq!(
            prompt_account_signal("aside", &err, false, None, 0).and_then(|s| s.code),
            Some(want_code),
            "Aside account signal for: {msg}"
        );
    }
    for grok_msg in [
        "Request failed: 429 Too Many Requests",
        "API request failed: rate limit exceeded",
        "Tool use rate limit exceeded",
    ] {
        let err = PromptError {
            code: -32603,
            message: grok_msg.into(),
            data: None,
        };
        assert!(
            classify_prompt_usage_limit("Grok", &err, &[]).is_some(),
            "Grok must classify: {grok_msg}"
        );
    }

    // P2-2: Multi-line trailing upgrade / request-ID / resets lines keep CreditsDepleted.
    for msg in [
        "Weekly credits exhausted\nUpgrade to Pro for more",
        "Weekly credits exhausted\nRequest ID: req_123",
        "Weekly credits exhausted\nResets Monday",
    ] {
        let err = PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: msg.into(),
            data: Some(json!({"kind": "rate_limited"})),
        };
        let (usage_msg, _) = classify_aside_prompt_usage_limit(&err, &[])
            .unwrap_or_else(|| panic!("Aside must classify multiline credits: {msg}"));
        assert!(
            usage_msg.contains("Aside usage limit reached"),
            "{usage_msg}"
        );
        assert_eq!(
            prompt_account_signal("aside", &err, false, None, 0).and_then(|s| s.code),
            Some(C::CreditsDepleted),
            "{msg}"
        );
    }

    // P2-3: Reset timestamp must come only from the selected line + trailing detail lines,
    // never from an earlier leaked stderr line.
    let leaked_ts = PromptError {
        code: ASIDE_RATE_LIMITED_CODE,
        message: "session token expired 2031-01-01T00:00:00Z\nWeekly credits exhausted".into(),
        data: Some(json!({"kind": "rate_limited"})),
    };
    let (_, reset_at) = classify_aside_prompt_usage_limit(&leaked_ts, &[]).unwrap();
    assert_eq!(
        reset_at, None,
        "earlier line timestamp must not leak into reset_at"
    );
    let sig = prompt_account_signal("aside", &leaked_ts, false, None, 0).unwrap();
    assert_eq!(sig.code, Some(C::CreditsDepleted));
    assert_eq!(sig.reset_at_ms, None);

    // Trailing detail line timestamp IS still extracted.
    let trailing_ts = PromptError {
        code: ASIDE_RATE_LIMITED_CODE,
        message: "Weekly credits exhausted\nResets at 2026-12-30T00:00:00Z\nRequest ID: req_123"
            .into(),
        data: Some(json!({"kind": "rate_limited"})),
    };
    let (_, valid_reset) = classify_aside_prompt_usage_limit(&trailing_ts, &[]).unwrap();
    assert_eq!(valid_reset.as_deref(), Some("2026-12-30T00:00:00Z"));
    let trailing_sig = prompt_account_signal("aside", &trailing_ts, false, None, 0).unwrap();
    assert_eq!(trailing_sig.code, Some(C::CreditsDepleted));
    assert!(trailing_sig.reset_at_ms.is_some());

    // P3-2: Multi-word connected provider names & bare "The sign-in has expired.".
    let spaced_provider = PromptError {
        code: ASIDE_AUTH_REQUIRED_CODE,
        message: "The OpenAI Codex sign-in has expired.".into(),
        data: Some(json!({"kind": "auth_required"})),
    };
    let spaced_msg = classify_aside_prompt_auth_error(&spaced_provider).unwrap();
    assert!(
        spaced_msg.contains("OpenAI Codex"),
        "expected OpenAI Codex in message: {spaced_msg}"
    );
    assert_eq!(
        prompt_account_signal("aside", &spaced_provider, false, None, 0),
        None
    );

    let bare_the_expired = PromptError {
        code: ASIDE_AUTH_REQUIRED_CODE,
        message: "The sign-in has expired.".into(),
        data: Some(json!({"kind": "auth_required"})),
    };
    let bare_msg = classify_aside_prompt_auth_error(&bare_the_expired).unwrap();
    assert!(
        !bare_msg.contains("The the "),
        "malformed message: {bare_msg}"
    );
    assert_eq!(
        prompt_account_signal("aside", &bare_the_expired, false, None, 0)
            .and_then(|s| s.http_status),
        Some(401)
    );

    // P3-3: "Open Aside and sign in first" (without browser-closed prefix) must not be dropped as file open.
    let open_aside_sign_in = PromptError {
        code: ASIDE_AUTH_REQUIRED_CODE,
        message: "Open Aside and sign in first".into(),
        data: Some(json!({"kind": "signed_out"})),
    };
    assert!(classify_aside_prompt_auth_error(&open_aside_sign_in).is_some());
    assert_eq!(
        prompt_account_signal("aside", &open_aside_sign_in, false, None, 0)
            .and_then(|s| s.http_status),
        Some(401)
    );
}

#[test]
fn strict_rfc3339_validation_preserves_leap_timezone_and_non_naive_rules() {
    for valid in [
        "1970-01-01T00:00:00+09:00",
        "2024-02-29T00:00:00Z",
        "2026-12-21t15:30:00z",
        "2026-12-21T15:30:00.123456Z",
        "2026-12-21T20:00:00+09:00",
        "2026-12-21T08:00:00-04:00",
        "2026-12-31T23:59:60Z",
    ] {
        assert_eq!(
            extract_reset_at("quota reached", Some(&json!({"reset_at": valid})), &[]).as_deref(),
            Some(valid),
            "expected valid RFC 3339 timestamp: {valid}"
        );
    }

    for invalid in [
        "2026-12-21T15:30:00",       // naive (no timezone)
        "2025-02-29T00:00:00Z",      // non-leap year Feb 29
        "2026-02-30T00:00:00Z",      // impossible Feb day
        "2026-04-31T00:00:00Z",      // impossible Apr day
        "2026-12-21T15:30:00+0900",  // missing colon in timezone offset
        "2026-12-21T15:30:00+24:00", // out-of-range tz hour
        "2026-12-21T15:30:00+00:60", // out-of-range tz minute
        "2026-12-21T15:30:00.Z",     // empty fractional part
        "2026-12-21T15:30Z",         // missing seconds (non-RFC 3339)
        "2026-12-21T24:00:00Z",      // ISO-8601 24:00 (non-RFC 3339)
        "2026-12-31T23:59:61Z",      // invalid second > 60
        "1969-12-31T23:59:59Z",      // pre-1970 year
        "1969-12-31T23:59:59-09:00", // pre-1970 year with negative offset
        "2026-12-21T15:30:00Zjunk",  // trailing junk
    ] {
        assert_eq!(
            extract_reset_at("quota reached", Some(&json!({"reset_at": invalid})), &[]),
            None,
            "expected invalid RFC 3339 timestamp to be rejected: {invalid}"
        );
    }
}

#[test]
fn rate_limit_429_matching_enforces_word_boundaries_and_collect_prompt_error_texts_is_bounded() {
    for valid in [
        "http 429",
        "http/2 429",
        "http_status: 429",
        "statuscode 429",
        "status_code 429",
        "error_code: 429",
        "errorcode: 429",
        "status: 429",
        "code=429",
        "429 too many requests",
        "429 too many tokens",
        "429 rate limited",
        "429 rate limit",
        "429 rate limits",
        "429 rate exceeded",
        "429 resource_exhausted",
    ] {
        assert!(
            is_rate_limit_or_quota(-32603, valid),
            "expected 429 rate-limit match: {valid}"
        );
    }

    for non_match in [
        "http 4290",
        "error 4291",
        "myhttp 429",
        "line 429 too many arguments",
        "open /tmp/build-14291/out",
    ] {
        assert!(
            !is_rate_limit_or_quota(-32603, non_match),
            "expected word-boundary rejection for: {non_match}"
        );
    }

    // Shared collect_prompt_error_texts enforces node budget (64) and skips blank strings.
    let items: Vec<Value> = (0..100).map(|i| json!(format!("item-{i}"))).collect();
    let err = PromptError {
        code: -32603,
        message: "root".into(),
        data: Some(Value::Array(items)),
    };
    let texts = collect_prompt_error_texts(&err);
    assert_eq!(texts[0], "root");
    assert_eq!(
        texts.len(),
        64,
        "root + 63 items (array itself uses 1 of 64 nodes)"
    );
}

#[test]
fn grok_quoted_tool_errors_never_emit_quarantine_account_signal() {
    use crate::flavor::AcpFlavor;
    use goat2_engine_api::AccountErrorCode as C;

    let grok = crate::agents::grok::Grok::default();
    // P1-1 / P1-2 / P1-A: quoted tool, MCP, plugin, and connector failures must never emit
    // Grok auth requests or quarantine account signals.
    for err in [
        PromptError {
            code: 401,
            message: "Tool web_fetch failed: 401 Unauthorized".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "MCP server github failed: request refused".into(),
            data: Some(json!({"status": 401})),
        },
        PromptError {
            code: -32603,
            message: "MCP server github: invalid_grant".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "MCP server github failed: HTTP 429 Too Many Requests".into(),
            data: None,
        },
        PromptError {
            code: -32000,
            message: "Internal error".into(),
            data: Some(json!({"details": "MCP server github failed: HTTP 401 Unauthorized"})),
        },
        PromptError {
            code: -32000,
            message: "Prompt failed\nMCP server github failed: HTTP 401 Unauthorized".into(),
            data: None,
        },
        PromptError {
            code: -32000,
            message: "Failed to call MCP tool github: 401 Unauthorized".into(),
            data: None,
        },
        PromptError {
            code: -32000,
            message: "Error executing tool web_fetch: 401 Unauthorized".into(),
            data: None,
        },
        PromptError {
            code: -32000,
            message: "Failed to connect to MCP server github: HTTP 401 Unauthorized".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "Error executing tool web_fetch: invalid_grant".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "Failed to connect to MCP server github: invalid_grant".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "Error executing tool web_fetch: request refused".into(),
            data: Some(json!({"status": 401})),
        },
        PromptError {
            code: -32000,
            message: "Error invoking tool web_fetch: 401 Unauthorized".into(),
            data: None,
        },
        PromptError {
            code: -32000,
            message: "Error running tool web_fetch: 401 Unauthorized".into(),
            data: None,
        },
        PromptError {
            code: -32000,
            message: "Failed to invoke tool web_fetch: 401 Unauthorized".into(),
            data: None,
        },
        PromptError {
            code: -32000,
            message: "Failed to start MCP server github: 401 Unauthorized".into(),
            data: None,
        },
        PromptError {
            code: -32000,
            message: "[mcp] github: 401 Unauthorized".into(),
            data: None,
        },
        PromptError {
            code: -32000,
            message: "Error calling connector linear: 401 Unauthorized".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "Internal error".into(),
            data: Some(json!({"tool": "web_fetch", "status": 401})),
        },
    ] {
        let auth = grok.is_prompt_auth_error(&err).is_some();
        let limit = grok.prompt_usage_limit(&err, &[]);
        assert!(
            !auth,
            "quoted tool/MCP error must not trigger Grok auth: {err:?}"
        );
        assert_eq!(
            prompt_account_signal("grok", &err, auth, limit.as_ref(), 0),
            None,
            "quoted tool/MCP error must never emit Grok account signal: {err:?}"
        );
    }

    // P1-B: Genuine Grok sign-in errors must NEVER be hidden by incidental tool metadata,
    // false/empty attribution keys, or trailing warnings.
    for err in [
        PromptError {
            code: -32000,
            message: "Authentication required".into(),
            data: Some(json!({"toolName": "web_fetch"})),
        },
        PromptError {
            code: -32000,
            message: "Authentication required".into(),
            data: Some(json!({"tool": false})),
        },
        PromptError {
            code: -32000,
            message: "Authentication required".into(),
            data: Some(json!({"toolOutput": {}})),
        },
        PromptError {
            code: -32000,
            message: "Authentication required".into(),
            data: Some(json!({"warnings": ["MCP server github failed to start"]})),
        },
        PromptError {
            code: -32000,
            message: "Authentication required\nMCP server github failed to start".into(),
            data: None,
        },
        PromptError {
            code: 401,
            message: "Invalid API key".into(),
            data: Some(json!({"request": {"tool": "web_fetch"}})),
        },
        PromptError {
            code: -32000,
            message: "Authentication required".into(),
            data: None,
        },
    ] {
        assert!(
            grok.is_prompt_auth_error(&err).is_some(),
            "genuine Grok auth error must still trigger sign-in: {err:?}"
        );
        assert_eq!(
            prompt_account_signal("grok", &err, true, None, 0).and_then(|s| s.http_status),
            Some(401),
            "genuine Grok auth error must still emit 401 signal: {err:?}"
        );
    }

    // P1-B: Genuine Grok 429 / usage-limit signals must still be recorded even alongside tool
    // metadata or a trailing tool-abort line, and -32003 must continue emitting RateLimit.
    let limit_with_tool_data = PromptError {
        code: 429,
        message: "Too Many Requests".into(),
        data: Some(json!({"tool": "web_fetch"})),
    };
    let limit_sig = prompt_account_signal(
        "grok",
        &limit_with_tool_data,
        false,
        grok.prompt_usage_limit(&limit_with_tool_data, &[]).as_ref(),
        0,
    )
    .expect("429 Too Many Requests with tool metadata must still emit signal");
    assert_eq!(limit_sig.http_status, Some(429));

    let usage_with_abort_line = PromptError {
        code: -32603,
        message: "Usage limit reached\nTool call aborted".into(),
        data: None,
    };
    let usage_limit = grok.prompt_usage_limit(&usage_with_abort_line, &[]);
    assert!(usage_limit.is_some());
    assert_eq!(
        prompt_account_signal(
            "grok",
            &usage_with_abort_line,
            false,
            usage_limit.as_ref(),
            0
        )
        .and_then(|s| s.code),
        Some(C::UsageLimit)
    );

    let rate_limited = PromptError {
        code: GROK_RATE_LIMIT_CODE,
        message: "slow down".into(),
        data: None,
    };
    assert_eq!(
        prompt_account_signal("grok", &rate_limited, false, None, 0).and_then(|s| s.code),
        Some(C::RateLimit)
    );
}
