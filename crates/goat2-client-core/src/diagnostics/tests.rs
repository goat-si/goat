use std::collections::BTreeMap;

use super::redactor::{redact_jwts_counted, redact_kv_secrets_counted};
use super::url_redact::redact_urls_in_text_counted;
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
fn redacts_p1_bypass_vectors_tabs_quotes_encoded_keys_commas_and_truncated_json() {
    let vectors = [
        "Bearer\tCANARY",
        "DPoP\tCANARY",
        "Basic\tCANARY",
        "headers Cookie: sid=\"CANARY\"",
        "https://a:CANARY,xyz@host/path",
        "https://a:CANARY)xyz@host/",
        "https://a:CANARY'xyz@host/",
        "https://[::1]/?%74oken=CANARY",
        "https://x/,https://user:CANARY@host/",
        "https://host/?%74oken=CANARY&safe=ok",
        "https://host/서울?token=CANARY",
        "note Cookie: café=CANARY",
        "https://a:CANARY@host/é",
        "{\"password\":\n\"CANARY\"}",
        "password = \"CANARY\"",
        "{\"token\":\"CANARY",
        "{\"token\":[\"CANARY\"]}",
        "{\"to\\u006ben\":\"CANARY\"}",
        "{\"token\":12345}",
        "reported \"password=CANARY\"",
        "{\"message\":\"retry with password=CANARY\"}",
        "{\"message\":\"retry with access_token=CANARY\"}",
        "{\"message\":\"retry with password=\\\"CANARY\\\"\"}",
        "{\"message\":\"retry with access_token=\\\"CANARY\\\"\"}",
        "{\"message\":\"password=\\\"a\\\\\\\"CANARY\\\"\"}",
        "{\"message\":\"password=\\\"a\\\\\\\\\\\" token=\\\"CANARY\\\"\"}",
        "{\"message\":\"password=\\\"a\\\\\\\\\\\\\\\\\\\" token=\\\"CANARY\\\"\"}",
        "{\"message\":\"password=\\\"CANARY",
        "goat2://pair?relay=wss://user:CANARY@relay.trygoat.ai/ws",
        "goat2://pair?relay=wss://a%2fb:CANARY@relay.trygoat.ai/ws",
        "goat2://pair?relay=wss://user:CANARY%40relay.trygoat.ai/ws",
        "goat2://pair?relay=https://relay.trygoat.ai/%3Ftoken%3DCANARY",
        "goat2://pair?relay=wss%3A%2F%2Fuser%3ACANARY%40relay.trygoat.ai%2Fws",
        "{\"msg\":\"goat2://pair?relay=https://relay.trygoat.ai/%22%3Ftoken%3DCANARY\",\"password\":\"CANARY\"}",
        "headers Cookie: theme=dark); sid=CANARY",
        "headers Cookie: theme={dark}; sid=CANARY",
        "token eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiJ1c2VyXzEifQ.CANARY_SIG_1234.",
        "prefix-ghp_CANARY_TOKEN_9876543210",
        "ws fail (Cookie: sid=CANARY; DPoP: CANARY) uri=goat2-approve:mesh/v1?c=CANARY",
    ];
    let long_json_key = format!("{{\"{}Token\":\"CANARY\"}}", "a".repeat(124));
    let all_vectors: Vec<&str> = vectors
        .iter()
        .copied()
        .chain(std::iter::once(long_json_key.as_str()))
        .collect();

    let mut collector = DiagnosticsCollector::new();
    for (idx, raw) in all_vectors.iter().enumerate() {
        let scrubbed = redact_text(raw);
        assert!(
            !scrubbed.contains("CANARY"),
            "vector #{idx} leaked CANARY: raw={raw:?} scrubbed={scrubbed:?}"
        );
        // P3-1 idempotence check: repeated redaction never mutates or adds stray brackets.
        let twice = redact_text(&scrubbed);
        assert_eq!(
            twice, scrubbed,
            "redaction is not idempotent for vector #{idx}: once={scrubbed:?} twice={twice:?}"
        );

        collector.record(
            100 + idx as u64,
            DiagnosticSeverity::Warn,
            "net",
            raw,
            BTreeMap::new(),
        );
    }

    let bundle = collector
        .export_support_bundle_json("2.5.0", "ios", 999)
        .expect("export");
    assert!(!bundle.contains("CANARY"));
    assert!(!bundle.contains("[REDACTED]]"));
}

#[test]
fn classifies_sensitive_field_keys_before_truncation_and_scales_linearly() {
    let mut collector = DiagnosticsCollector::new();
    let long_sensitive_key = format!("{}Token", "a".repeat(64));
    let mut fields = BTreeMap::new();
    fields.insert(long_sensitive_key, "FIELD_CANARY_999".into());

    let entry = collector.record(200, DiagnosticSeverity::Info, "auth", "field test", fields);
    assert_eq!(entry.fields.len(), 1);
    assert_eq!(
        entry.fields.values().next().map(String::as_str),
        Some(REDACTED_PLACEHOLDER)
    );
    let bundle = collector
        .export_support_bundle_json("2.5.0", "android", 300)
        .expect("export");
    assert!(!bundle.contains("FIELD_CANARY_999"));

    // P1-3 & P3-1 deterministic linear-time proofs with tight budgets across all scanners.
    let adversarial_kv = format!("{}=CANARY_TAIL&token=CANARY_REAL", "x-".repeat(8192));
    let (kv_out, kv_steps) = redact_kv_secrets_counted(&adversarial_kv);
    assert!(!kv_out.contains("CANARY_REAL"));
    assert!(
        kv_steps <= adversarial_kv.len() * 2,
        "KV scanner exceeded linear step budget: steps={kv_steps} len={}",
        adversarial_kv.len()
    );

    let adversarial_quoted_kv = format!(
        "{{\"message\":\"{} password=\\\"CANARY_Q\\\"\"}}",
        "x-".repeat(4096)
    );
    let (quoted_out, quoted_steps) = redact_kv_secrets_counted(&adversarial_quoted_kv);
    assert!(!quoted_out.contains("CANARY_Q"));
    assert!(
        quoted_steps <= adversarial_quoted_kv.len() * 3,
        "Quoted-interior KV scanner exceeded linear step budget: steps={quoted_steps} len={}",
        adversarial_quoted_kv.len()
    );

    let adversarial_jwt = "eyJ-".repeat(8192);
    let (_jwt_out, jwt_steps) = redact_jwts_counted(&adversarial_jwt);
    assert!(
        jwt_steps <= adversarial_jwt.len() * 2,
        "JWT scanner exceeded linear step budget: steps={jwt_steps} len={}",
        adversarial_jwt.len()
    );
    let full_jwt_scrub = redact_text(&format!("{adversarial_jwt} Bearer\tCANARY_END"));
    assert!(!full_jwt_scrub.contains("CANARY_END"));

    let adversarial_url = format!("https://host/{}", "]".repeat(16_384));
    let (_url_out, url_steps) = redact_urls_in_text_counted(&adversarial_url);
    // Exact linear bound: forward scan (1x) + right-trim (1x) + outer emission of trimmed chars (1x).
    assert!(
        url_steps <= adversarial_url.len() * 3,
        "URL scanner exceeded linear step budget: steps={url_steps} len={}",
        adversarial_url.len()
    );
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
        assert!(!entry.message.contains("[REDACTED]]"));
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
    assert!(!json.contains("[REDACTED]]"));
    assert!(json.contains("\"schemaVersion\":1"));
    assert!(json.contains("\"redacted\":true"));
    assert!(json.contains("\"droppedCount\":2"));
    assert!(json.contains("\"first_frame\""));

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

#[test]
fn an_exported_bundle_names_no_device_network_chat_or_person() {
    let mut collector = DiagnosticsCollector::new();
    let udid = "00008140-001A2B3C4D5E001E";
    collector.record(
        1,
        DiagnosticSeverity::Warn,
        "net",
        "…001E: dial tcp [fe80::1c3e:aff:fe12:9b%en0]:443 and 192.168.1.24 refused",
        BTreeMap::from([
            ("udid".to_owned(), udid.to_owned()),
            ("chat_id".to_owned(), "98765".to_owned()),
            ("attempt".to_owned(), "3".to_owned()),
        ]),
    );
    collector.record(
        2,
        DiagnosticSeverity::Info,
        "net",
        "bssid a4:83:e7:12:9b:0c, chat 98765, phone 00008140-001a2b3c4d5e001e",
        BTreeMap::new(),
    );
    collector.record_startup_metric("connecting 192.168.1.24", 12, 3);
    let json = collector
        .export_support_bundle_json("2.5.0", "ios", 999)
        .expect("export");
    for id in ["001e", "fe80", "192.168", "98765", "a4:83", "00008140"] {
        assert!(!json.to_lowercase().contains(id), "{id} is left in {json}");
    }
    let bundle = collector.export_support_bundle("2.5.0", "ios", 999);
    assert_eq!(bundle.entries[0].fields["udid"], "[DEVICE_1]");
    assert_eq!(bundle.entries[0].fields["attempt"], "3");
    assert!(
        bundle.entries[0]
            .message
            .starts_with("…[DEVICE_1]: dial tcp [IP_")
    );
    assert!(
        bundle.entries[1]
            .message
            .ends_with("chat [CHAT_1], phone [DEVICE_1]")
    );
    assert_eq!(bundle.app_version, "2.5.0");
}
