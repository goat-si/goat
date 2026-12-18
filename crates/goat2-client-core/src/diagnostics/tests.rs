use std::collections::BTreeMap;

use super::{
    DiagnosticSeverity, DiagnosticsCollector, MAX_MESSAGE_BYTES, REDACTED_PLACEHOLDER, redact_text,
    redact_url,
};

#[test]
fn redacts_bearer_dpop_jwt_cookies_query_secrets_and_private_keys() {
    let bearer = "TOP_SECRET_BEARER_998877";
    let dpop_jwt = "eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiJ1c2VyXzEifQ.SIGNATURE_PART_XYZ123";
    let cookie_val = "session_cookie_secret_4455";
    let pen_invite = "pen1:SUPER_SECRET_INVITE_CODE";
    let pem_body = "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgSECRETKEYDATA";
    let openai_key = "sk-proj-SECRET_OPENAI_KEY_1234567890";

    let raw = format!(
        "Authorization: Bearer {bearer}\n\
         DPoP: {dpop_jwt}\n\
         Cookie: sid={cookie_val}; theme=dark\n\
         Set-Cookie: refresh={cookie_val}; HttpOnly\n\
         Failed link https://user:pw_secret@app.trygoat.ai/pair?pen={pen_invite}&safe=ok#token=FRAG_SECRET_99\n\
         Key dump:\n-----BEGIN EC PRIVATE KEY-----\n{pem_body}\n-----END EC PRIVATE KEY-----\n\
         Provider key {openai_key} and {{\"client_secret\": \"JSON_CLIENT_SECRET_77\"}}"
    );

    let scrubbed = redact_text(&raw);
    for secret in [
        bearer,
        dpop_jwt,
        "SIGNATURE_PART_XYZ123",
        cookie_val,
        pen_invite,
        "pw_secret",
        "FRAG_SECRET_99",
        pem_body,
        openai_key,
        "JSON_CLIENT_SECRET_77",
    ] {
        assert!(
            !scrubbed.contains(secret),
            "redacted text leaked secret {secret:?}:\n{scrubbed}"
        );
    }
    assert!(scrubbed.contains(REDACTED_PLACEHOLDER));
    assert!(scrubbed.contains("safe=ok"));
}

#[test]
fn redacts_truncated_pem_key_and_sensitive_urls() {
    let truncated_pem =
        "crash log:\n-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcw";
    let scrubbed = redact_text(truncated_pem);
    assert!(!scrubbed.contains("MIIEvQIBADAN"));
    assert!(scrubbed.contains(REDACTED_PLACEHOLDER));

    let url = "goat2://connect/join?token=tok_secret_123&handoff=g2h_secret_456&env=env-1";
    let safe_url = redact_url(url);
    assert_eq!(
        safe_url,
        "goat2://connect/join?token=[REDACTED]&handoff=[REDACTED]&env=env-1"
    );

    // Mid-line Cookie/DPoP headers and goat2-approve QR challenge URIs are also scrubbed.
    let inline = "ws fail (Cookie: sid=INLINE_COOKIE_77; DPoP: raw_dpop_proof_88) uri=goat2-approve:mesh/v1?c=CHALLENGE_99";
    let scrubbed_inline = redact_text(inline);
    assert!(!scrubbed_inline.contains("INLINE_COOKIE_77"));
    assert!(!scrubbed_inline.contains("raw_dpop_proof_88"));
    assert!(!scrubbed_inline.contains("CHALLENGE_99"));
    assert!(scrubbed_inline.contains("goat2-approve:[REDACTED]"));
}

#[test]
fn collector_redacts_on_ingest_and_export_and_bounds_ring_buffer() {
    let mut collector = DiagnosticsCollector::with_capacity(3);
    let secret_token = "ghp_1234567890abcdefghijklmnop";
    let secret_field = "my_raw_cookie_value_999";

    for i in 0..5u64 {
        let mut fields = BTreeMap::new();
        fields.insert("cookie".into(), format!("{secret_field}_{i}"));
        fields.insert("env".into(), format!("env-{i}"));
        fields.insert(
            "endpoint".into(),
            format!("https://relay.trygoat.ai/ws?access_token=TOK_{i}&v=1"),
        );
        collector.record(
            1000 + i,
            DiagnosticSeverity::Warn,
            "transport",
            &format!("attempt {i} failed with Bearer {secret_token}"),
            fields,
        );
    }

    assert_eq!(collector.len(), 3);
    assert_eq!(collector.dropped_count(), 2);

    let entries = collector.entries();
    assert_eq!(entries[0].sequence, 3);
    assert_eq!(entries[2].sequence, 5);
    for entry in &entries {
        assert!(!entry.message.contains(secret_token));
        assert_eq!(
            entry.fields.get("cookie").map(String::as_str),
            Some(REDACTED_PLACEHOLDER)
        );
        assert!(
            !entry
                .fields
                .get("endpoint")
                .is_some_and(|v| v.contains("TOK_"))
        );
    }

    collector.record_startup_metric("first_frame", 140, 1010);
    let json = collector
        .export_support_bundle_json("2.4.0", "ios", 2000)
        .expect("export json");

    assert!(!json.contains(secret_token));
    assert!(!json.contains(secret_field));
    assert!(!json.contains("TOK_"));
    assert!(json.contains("\"schemaVersion\":1"));
    assert!(json.contains("\"redacted\":true"));
    assert!(json.contains("\"droppedCount\":2"));
    assert!(json.contains("\"first_frame\""));

    // Deterministic export.
    let json_repeat = collector
        .export_support_bundle_json("2.4.0", "ios", 2000)
        .expect("export json 2");
    assert_eq!(json, json_repeat);
}

#[test]
fn truncates_oversized_multibyte_messages_safely() {
    let mut collector = DiagnosticsCollector::new();
    let long_utf8 = "🚀".repeat(MAX_MESSAGE_BYTES);
    let entry = collector.record(
        42,
        DiagnosticSeverity::Info,
        "ui",
        &long_utf8,
        BTreeMap::new(),
    );
    assert!(entry.message.len() <= MAX_MESSAGE_BYTES);
    assert!(entry.message.chars().all(|c| c == '🚀'));
}
