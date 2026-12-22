use super::{failures::*, items::*, screen_approval::*, text_generation::*, usage_limits::*};
use serde_json::json;

#[test]
fn tool_outputs_are_never_cut_and_items_have_expected_shape() {
    assert!(tool_output_fields(Some(""), 99).is_empty());
    assert_eq!(tool_output_fields(Some("abc"), 5)["output"], "abc");
    assert_eq!(tool_output_fields(Some("abc"), 4)["outputOmitted"], true);
    assert_eq!(
        tool_value_fields(Some(json!({"x":1})), 2)["outputOmitted"],
        true
    );
    assert_eq!(TOOL_OUTPUT_READ_MAX_BYTES, 64 * 1024 * 1024);
    let base = ItemBase {
        id: "i",
        turn_id: "t",
        driver: "opencode",
        native_id: Some("native"),
        strength: None,
        parent_item_id: None,
        status: None,
        title: None,
        started_at: None,
        completed_at: None,
        now: "now",
    };
    let message = assistant_message(&base, "hello", None);
    assert_eq!(message["nativeItemRef"]["strength"], "strong");
    assert_eq!(message["messageId"], "i");
    assert_eq!(reasoning(&base, "thought")["type"], "reasoning");
    assert_eq!(
        error_item(&base, "error", "provider_error")["failure"]["class"],
        "provider_error"
    );
}
#[test]
fn extracts_nested_json_without_leaking_invalid_output() {
    assert_eq!(
        parse_json_reply("```json\n{\"a\":\"}\\\"\",\"b\":{}}\n```", "OpenCode").unwrap(),
        json!({"a":"}\"","b":{}})
    );
    assert_eq!(
        parse_json_reply("  ", "OpenCode").unwrap_err(),
        "OpenCode returned empty output."
    );
    assert_eq!(
        parse_json_reply("SECRET{", "OpenCode").unwrap_err(),
        "OpenCode returned invalid structured output."
    );
    assert_eq!(clamp_percent(f64::NAN), 0.0);
    assert_eq!(clamp_percent(101.0), 100.0);
    assert_eq!(MAX_USAGE_BODY_BYTES, 1048576);
}
#[test]
fn screen_calls_are_identified_without_disclosing_input_and_cannot_be_cached() {
    let input =
        json!({"path":"surface.call","args":{"path":"screen.run","args":{"code":"SECRET"}}});
    assert_eq!(
        detect_goat_screen_call(&["goat_goat_call"], &[input], &[], None),
        Some(GoatScreenCallKind::GoatCall)
    );
    assert!(is_non_cacheable_goat_approval(&["goat_goat_call"], None));
    assert!(!is_non_cacheable_goat_approval(
        &["mcp__other__goat_screen_run"],
        None
    ));
    assert_eq!(
        detect_goat_screen_call(&["goat_screen_run"], &[], &[], None),
        Some(GoatScreenCallKind::Direct)
    );
    let formatted = format_goat_screen_approval(GoatScreenCallKind::GoatCall, "id\nnext");
    assert_eq!(
        formatted["reason"],
        "Tool: goat.goat_call (screen.run); call id next"
    );
    assert!(!formatted.to_string().contains("SECRET"));
}
#[test]
fn failure_classification_prioritizes_auth_and_billing_and_keeps_secrets_out() {
    assert_eq!(
        failure_category(&FailureSignal {
            status: Some(401),
            text: Some("rate limit"),
            ..Default::default()
        }),
        Some(FailureCategory::Auth)
    );
    assert_eq!(
        failure_category(&FailureSignal {
            status: Some(402),
            ..Default::default()
        }),
        Some(FailureCategory::Billing)
    );
    assert_eq!(
        failure_category(&FailureSignal {
            text: Some("rate limit reached"),
            ..Default::default()
        }),
        Some(FailureCategory::UsageLimit)
    );
    assert_eq!(
        failure_category(&FailureSignal {
            text: Some("/tmp/rate limit/file"),
            ..Default::default()
        }),
        None
    );
    assert_eq!(
        safe_failure("OpenCode", FailureCategory::Auth).0,
        "OpenCode sign-in required: the provider rejected the credentials."
    );
    assert_eq!(
        failure_category(&FailureSignal {
            kind: Some("account_rate_limit"),
            ..Default::default()
        }),
        Some(FailureCategory::UsageLimit)
    );
    assert_eq!(
        failure_category(&FailureSignal {
            text: Some(r#"{"error":{"code":"free_tier_limit"}}"#),
            ..Default::default()
        }),
        Some(FailureCategory::UsageLimit)
    );
    assert_eq!(
        failure_category(&FailureSignal {
            text: Some("account_rate_limit: retry later"),
            ..Default::default()
        }),
        Some(FailureCategory::UsageLimit)
    );
}

#[test]
fn explicit_reset_at_requires_utc_or_numeric_offset_and_rejects_naive_local_times() {
    assert_eq!(
        parse_explicit_reset_at("2026-12-21T15:30:00Z").as_deref(),
        Some("2026-12-21T15:30:00.000Z")
    );
    assert_eq!(
        parse_explicit_reset_at("2026-12-21T17:30:00+02:00").as_deref(),
        Some("2026-12-21T15:30:00.000Z")
    );
    assert_eq!(
        parse_explicit_reset_at("2026-12-21 10:30:00.250-05:00").as_deref(),
        Some("2026-12-21T15:30:00.250Z")
    );
    assert_eq!(
        extract_reset_at_from_text("account_rate_limit: resets at 2026-12-21T17:30:00+02:00.")
            .as_deref(),
        Some("2026-12-21T15:30:00.000Z")
    );
    for naive_or_invalid in [
        "2026-12-21T15:30:00",
        "2026-12-21 15:30:00",
        "2026-12-21T15:30:00.000",
        "Try again at 3:37 PM",
        "Resets 2026-12-21 15:30 PST",
        "2026-02-30T15:30:00Z",
        "2026-12-21T15:30:00+25:00",
        "later",
    ] {
        assert_eq!(
            parse_explicit_reset_at(naive_or_invalid),
            None,
            "{naive_or_invalid}"
        );
        assert_eq!(
            extract_reset_at_from_text(naive_or_invalid),
            None,
            "{naive_or_invalid}"
        );
    }
    let base = ItemBase {
        id: "err-1",
        turn_id: "t1",
        driver: "opencode",
        native_id: Some("err-1"),
        strength: None,
        parent_item_id: None,
        status: None,
        title: None,
        started_at: None,
        completed_at: None,
        now: "2026-12-21T00:00:00.000Z",
    };
    let with_reset = error_item_with_reset_at(
        &base,
        "OpenCode usage limit reached.",
        "usage_limit",
        Some("2026-12-21T15:30:00.000Z"),
    );
    assert_eq!(with_reset["failure"]["resetAt"], "2026-12-21T15:30:00.000Z");
    assert!(
        error_item(&base, "OpenCode usage limit reached.", "usage_limit")["failure"]
            .get("resetAt")
            .is_none()
    );
}

#[test]
fn images_are_sniffed_bounded_and_follow_text() {
    use super::tool_images::*;
    let image = "iVBORw0KGgo=";
    let blocks = bounded_image_blocks([image, "bad", image], image.len());
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].mime_type, "image/png");
    let output = with_tool_images(Some("text"), &blocks).unwrap();
    assert_eq!(output[0]["text"], "text");
    assert_eq!(output[1]["mimeType"], "image/png");
    assert!(image_block_from_base64("🙂foo").is_none());
}

#[test]
fn usage_and_catalog_fields_preserve_empty_and_failed_states() {
    use super::catalog::*;
    use goat2_engine_sdk::catalog::{ProbeCatalog, ProbeCatalogUpdate};
    assert!(is_record(&json!({})));
    assert!(read_bounded_json(b"{}", 1).is_err());
    assert_eq!(read_bounded_json(b"{}", 2).unwrap(), json!({}));
    assert!(!is_record(&json!([])));
    let snapshot = unavailable_usage_snapshot("opencode".into(), "now".into());
    assert!(snapshot.windows.is_empty());
    assert_eq!(
        serde_json::to_value(snapshot).unwrap()["status"],
        "unavailable"
    );
    assert_eq!(
        probe_catalog_fields(Ok(ProbeCatalog::default())),
        ProbeCatalogUpdate::Listed(ProbeCatalog::default())
    );
    assert!(matches!(
        probe_catalog_fields(Err("failed".into())),
        ProbeCatalogUpdate::Failed(_)
    ));
    assert_eq!(
        serde_json::to_value(compact_slash_command()).unwrap()["name"],
        "compact"
    );
    assert_eq!(trim_optional(Some(" x ")), Some("x"));
    assert_eq!(trim_optional(Some("  ")), None);
    assert_eq!(
        super::runtime_mode::known_runtime_mode(&goat2_contracts::RuntimeMode::FullAccess),
        goat2_contracts::RuntimeMode::FullAccess
    );
}

#[test]
fn errors_say_what_happened_to_the_account() {
    use goat2_engine_api::AccountErrorCode as C;
    let read = |error: serde_json::Value| {
        let data = &error["data"];
        let category = failure_category(&FailureSignal {
            status: data["statusCode"]
                .as_u64()
                .and_then(|s| u16::try_from(s).ok()),
            name: error["name"].as_str(),
            kind: None,
            text: data["message"].as_str(),
        });
        crate::common::failures::account_signal(category, &error, None)
    };
    let of = |status: u16, message: &str| {
        read(serde_json::json!({"name": "APIError", "data": {"statusCode": status, "message": message}}))
            .map(|s| (s.http_status, s.code))
    };
    assert_eq!(of(429, "slow down"), Some((Some(429), None)));
    assert_eq!(of(402, "pay"), Some((Some(402), Some(C::BillingRequired))));
    assert_eq!(of(401, "no"), Some((Some(401), None)));
    assert_eq!(
        of(403, "not on this plan"),
        Some((Some(403), None)),
        "the host reads it as unsupported"
    );
    assert_eq!(of(500, "oops"), None);
    let auth = read(serde_json::json!({"name": "ProviderAuthError", "data": {}})).unwrap();
    assert_eq!(auth.http_status, Some(401));
}
