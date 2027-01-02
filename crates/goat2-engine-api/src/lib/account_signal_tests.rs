use super::*;
use serde_json::json;

const NOW: i64 = 1_900_000_000_000;

fn read(status: Option<u16>, text: &str) -> Option<AccountSignal> {
    AccountSignal::from_error(status, &[text], None, NOW)
}

fn code(status: Option<u16>, text: &str) -> Option<AccountErrorCode> {
    read(status, text).and_then(|s| s.code)
}

#[test]
fn reads_known_codes_and_ignores_everything_else() {
    for (status, text, want) in [
        (
            Some(403),
            r#"{"error":"oauth_organization_disabled"}"#,
            C::OrgDisabled,
        ),
        (None, "account_deactivated", C::AccountDeactivated),
        (None, "deactivated_workspace", C::AccountDeactivated),
        (Some(403), "subscription_inactive", C::SubscriptionInactive),
        (Some(403), "plan_downgraded", C::PlanChanged),
        (
            Some(401),
            "OAuth token has been revoked.",
            C::CredentialsRevoked,
        ),
        (
            Some(403),
            "missing scope user:profile",
            C::CredentialsRevoked,
        ),
        (None, "refresh_token_reused", C::CredentialsRevoked),
        (None, "invalid_grant", C::CredentialsRevoked),
        (None, "projectSpendLimitExceeded", C::SpendLimit),
        (None, "workspace_owner_credits_depleted", C::CreditsDepleted),
        (None, "subscription_sharing_limit", C::SubscriptionSharing),
        (None, "usageLimitExceeded", C::UsageLimit),
        (None, "rateLimitExceeded", C::RateLimit),
        (
            Some(403),
            "blocked WKE=privacy-mode: legacy",
            C::PrivacyMode,
        ),
        (
            Some(403),
            "PERMISSION_DENIED VALIDATION_REQUIRED",
            C::ValidationRequired,
        ),
    ] {
        assert_eq!(code(status, text), Some(want), "{text}");
    }
    assert_eq!(read(None, "The file foo.rs was not found"), None);
    assert_eq!(read(Some(500), "internal error"), None);
    // "revoked" alone, without a refused request, is ordinary text.
    assert_eq!(read(None, "the certificate was revoked"), None);
    // A terms of service marker counts only on a refused request.
    assert_eq!(read(None, "TOS_VIOLATION"), None);
    // A marker inside a longer word is another word.
    assert_eq!(read(None, "my_invalid_grant_test"), None);
}

#[test]
fn a_terminal_code_wins_over_a_limit_in_the_same_error() {
    assert_eq!(
        code(Some(429), "rate_limit_error: account_deactivated"),
        Some(C::AccountDeactivated)
    );
}

#[test]
fn waits_follow_the_order_retry_info_then_metadata_then_prose() {
    let wait = |data: Value, text: &str| {
        AccountSignal::from_error(Some(429), &[text], Some(&data), NOW)
            .and_then(|s| s.reset_at_ms)
            .map(|at| at - NOW)
    };
    let metadata = json!({"@type": "ErrorInfo", "metadata": {"quotaResetDelay": "2h0m1s"}});
    let retry = json!({"@type": "RetryInfo", "retryDelay": "12.5s"});
    let prose = "quota exceeded, retry after 3m";
    assert_eq!(wait(json!([metadata, retry]), prose), Some(12_500));
    assert_eq!(wait(json!([metadata]), prose), Some(7_201_000));
    assert_eq!(wait(json!([]), prose), Some(180_000));
    assert_eq!(
        wait(json!({"retryDelay": {"seconds": "7"}}), ""),
        Some(7_000)
    );
    assert_eq!(wait(json!([]), "resets after 1h 2m 3s"), Some(3_723_000));
    assert_eq!(wait(json!([]), "Retry-After: 90"), Some(90_000));
    assert_eq!(
        wait(json!([]), "resets in 400 days"),
        Some(MAX_STATED_WAIT_MS)
    );
    assert_eq!(wait(json!([]), "retry after a while"), None);
}

#[test]
fn a_status_is_read_from_data_or_named_text_only() {
    let status = |text: &str| {
        AccountSignal::from_error_text(None, &[text], None, NOW).and_then(|s| s.http_status)
    };
    assert_eq!(status("HTTP 429"), Some(429));
    assert_eq!(status("401 Unauthorized"), Some(401));
    assert_eq!(status("API Error: 402 payment"), Some(402));
    assert_eq!(status("line 403 of main.rs"), None);
    let data = json!({"error": {"code": 403, "status": "PERMISSION_DENIED"}});
    let signal = AccountSignal::from_error(None, &[""], Some(&data), NOW).unwrap();
    assert_eq!(signal.http_status, Some(403));
}

#[test]
fn an_appeal_address_is_the_providers_and_carries_no_person() {
    let url = |text: &str| {
        read(
            Some(403),
            &format!("PERMISSION_DENIED TOS_VIOLATION {text}"),
        )
        .and_then(|s| s.appeal_url)
    };
    assert_eq!(
        url("Appeal at https://support.google.com/appeal?p=agy.").as_deref(),
        Some("https://support.google.com/appeal?p=agy")
    );
    assert_eq!(url("https://google.com.evil.example/appeal"), None);
    assert_eq!(url("https://evilgoogle.com/appeal"), None);
    assert_eq!(url("https://user:pw@support.google.com/appeal"), None);
    assert_eq!(url("https://support.google.com/appeal?email=a%40b.c"), None);
    assert_eq!(url("http://support.google.com/appeal"), None);
}

#[test]
fn a_bucket_is_a_plain_name() {
    let of = |b| AccountSignal::default().with_bucket(Some(b)).bucket;
    assert_eq!(of("seven_day_opus").as_deref(), Some("seven_day_opus"));
    assert_eq!(of("Some provider text"), None);
}

/// Error text can quote a tool's or a web page's own refusal: only a structured status counts.
#[test]
fn a_refusal_quoted_in_error_text_says_nothing_about_the_account() {
    for text in [
        "MCP server github failed: HTTP 401 Unauthorized",
        "tool output: status: 403 forbidden, token revoked",
        "fetch failed with 402 Payment Required",
    ] {
        assert_eq!(read(None, text), None, "{text}");
    }
    assert_eq!(read(Some(401), "x").unwrap().http_status, Some(401));
    assert_eq!(read(None, "HTTP 429").unwrap().http_status, Some(429));
}

#[test]
fn a_reached_workspace_spend_limit_is_a_spend_limit() {
    for text in [
        "workspace_owner_usage_limit_reached",
        "workspace_member_usage_limit_reached",
        "enforced_spend_limit_reached",
        "API Error: 429 rate_limit_error: enforced_spend_limit_reached",
        "enforced spend limit reached",
    ] {
        assert_eq!(
            read(Some(429), text).unwrap().code,
            Some(C::SpendLimit),
            "{text}"
        );
        assert_eq!(
            read(None, text).unwrap().code,
            Some(C::SpendLimit),
            "{text}"
        );
    }
    assert!(is_enforced_spend_limit(
        "error: enforced_spend_limit_reached"
    ));
    assert!(!is_enforced_spend_limit("usage_limit_reached"));
}

#[test]
fn http_400_with_usage_limit_reset_timestamp_promotes_to_rate_limit() {
    let future_ms = NOW + 3_600_000;
    let future_rfc = crate::rfc3339_ms(future_ms);
    let future_secs = future_ms / 1000;

    // Dedicated usage_limit_reset_at JSON field on HTTP 400 promotes to RateLimit.
    let from_json = AccountSignal::from_error(
        Some(400),
        &["invalid_request_error"],
        Some(&json!({"error": {"usage_limit_reset_at": future_rfc}})),
        NOW,
    )
    .expect("http 400 with json usage_limit_reset_at");
    assert_eq!(from_json.http_status, Some(400));
    assert_eq!(from_json.code, Some(C::RateLimit));
    assert_eq!(from_json.reset_at_ms, Some(future_ms));

    // JSON resetsAt (Unix epoch seconds) with usage-limit wording on HTTP 400 promotes to RateLimit.
    let from_epoch = AccountSignal::from_error(
        Some(400),
        &["session limit reached"],
        Some(&json!({"resetsAt": future_secs})),
        NOW,
    )
    .expect("http 400 with epoch resetsAt");
    assert_eq!(from_epoch.code, Some(C::RateLimit));
    assert_eq!(from_epoch.reset_at_ms, Some(future_secs * 1000));

    // Prose "resets at <RFC3339>" with usage-limit wording on HTTP 400 promotes to RateLimit.
    for text in [
        format!("API Error: 400 Usage limit reached; resets at {future_rfc}"),
        format!("HTTP 400: session limit resets at {future_rfc}."),
    ] {
        let sig = AccountSignal::from_error(Some(400), &[&text], None, NOW).expect(&text);
        assert_eq!(sig.code, Some(C::RateLimit), "{text}");
        assert_eq!(sig.reset_at_ms, Some(future_ms), "{text}");
        // Also when HTTP 400 is named only in text alongside the reset timestamp.
        let from_text = AccountSignal::from_error(None, &[&text], None, NOW).expect(&text);
        assert_eq!(from_text.http_status, Some(400), "{text}");
        assert_eq!(from_text.code, Some(C::RateLimit), "{text}");
        assert_eq!(from_text.reset_at_ms, Some(future_ms), "{text}");
    }

    // Generic HTTP 400 errors (relative wait, quoted resetsAt without limit wording, bad schema,
    // past timestamp) MUST NOT promote to RateLimit.
    assert_eq!(read(Some(400), "invalid_request_error: bad schema"), None);
    assert_eq!(
        read(Some(400), "invalid_request_error: try again in 30 seconds"),
        None
    );
    assert_eq!(
        read(
            Some(400),
            &format!("validation error: field \"resetsAt\": {future_secs} must be string")
        ),
        None
    );
    let past_rfc = crate::rfc3339_ms(NOW - 60_000);
    assert_eq!(
        read(Some(400), &format!("session limit resets at {past_rfc}")),
        None
    );

    // Billing errors on HTTP 400 are NEVER demoted to RateLimit even if a timestamp appears.
    let spend = read(
        Some(400),
        &format!("enforced_spend_limit_reached; resets at {future_rfc}"),
    )
    .expect("spend limit");
    assert_eq!(spend.code, Some(C::SpendLimit));
    let credits = read(
        Some(400),
        &format!("Your credit balance is too low; resets at {future_rfc}"),
    )
    .expect("billing required");
    assert_eq!(credits.code, Some(C::BillingRequired));
}
