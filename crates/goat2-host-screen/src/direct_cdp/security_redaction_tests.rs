//! Fail-first tests for persistent sensitive form redaction across `type="password"` -> `"text"`
//! toggles, native prototype getters, per-element exception isolation, whitespace/zero-width
//! normalization, and cross-frame split-fragment matching.

use super::dynamic_secrets::{DynamicSecretRedactor, DynamicSecrets};
use super::redact::{ObserveLimits, finalize_observation};
use super::sensitive_redaction::{
    SENSITIVE_TRACKER_SCRIPT, SNAPSHOT_REDACTED, contains_normalized_secret,
    normalize_for_secret_match, redact_cross_frame_fragments, redact_normalized_secrets,
    redact_snapshot_form_value,
};
use serde_json::json;

#[test]
fn persistent_sensitive_tracker_script_uses_weak_tracking_native_getters_and_isolation() {
    assert!(
        !SENSITIVE_TRACKER_SCRIPT.is_empty(),
        "sensitive tracker script must be populated"
    );
    assert!(
        SENSITIVE_TRACKER_SCRIPT.contains("WeakMap")
            && SENSITIVE_TRACKER_SCRIPT.contains("WeakSet"),
        "must weakly track sensitive elements per document"
    );
    assert!(
        SENSITIVE_TRACKER_SCRIPT.contains("getOwnPropertyDescriptor")
            && SENSITIVE_TRACKER_SCRIPT.contains("HTMLInputElement"),
        "must use native prototype getters to resist prototype tampering"
    );
    assert!(
        SENSITIVE_TRACKER_SCRIPT.contains("MutationObserver")
            && SENSITIVE_TRACKER_SCRIPT.contains("attributeOldValue"),
        "must track type/autocomplete toggles via MutationObserver"
    );
    assert!(
        SENSITIVE_TRACKER_SCRIPT.contains("try") && SENSITIVE_TRACKER_SCRIPT.contains("catch"),
        "must isolate per-element exceptions"
    );
}

#[test]
fn toggled_password_to_text_field_remains_redacted_as_snapshot_marker() {
    assert_eq!(
        redact_snapshot_form_value("Hunter2!Secret", true, &[]),
        SNAPSHOT_REDACTED
    );
    assert_eq!(
        redact_snapshot_form_value("plain-username", false, &[]),
        "plain-username"
    );
    assert_eq!(
        redact_snapshot_form_value(
            "leak-My\u{200B}Secret\u{FEFF}Key",
            false,
            &["MySecretKey".to_owned()]
        ),
        "leak-[redacted]"
    );
}

#[test]
fn zero_width_and_whitespace_normalization_catches_obfuscated_secrets() {
    let secret = "S3cr3t Token 99";
    let obfuscated = "prefix S3\u{200B}cr3t\u{00A0}\u{200C}  Token\u{FEFF}\t99 suffix";

    assert_eq!(
        normalize_for_secret_match("a\u{200B}b\u{00A0}  c\u{FEFF}d"),
        "ab cd"
    );
    assert!(contains_normalized_secret(obfuscated, &[secret.to_owned()]));

    let redacted = redact_normalized_secrets(obfuscated, &[secret.to_owned()], "[redacted]");
    assert!(
        !redacted.contains("S3") && !redacted.contains("Token"),
        "obfuscated secret must be redacted: {redacted}"
    );
    assert!(redacted.contains("[redacted]"), "got: {redacted}");
    assert!(redacted.starts_with("prefix ") && redacted.ends_with(" suffix"));

    // DynamicSecretRedactor must also catch zero-width obfuscated secrets.
    let dyn_redactor = DynamicSecretRedactor::new(&DynamicSecrets {
        cookies: Vec::new(),
        sensitive_values: vec!["TopSecretPass42".to_owned()],
    })
    .unwrap();
    let dyn_out = dyn_redactor.redact_text("shown: Top\u{200B}Secret\u{2060}Pass42!");
    assert!(
        !dyn_out.contains("Top") && !dyn_out.contains("Pass42"),
        "DynamicSecretRedactor must redact zero-width obfuscated secret: {dyn_out}"
    );

    // Multi-byte UTF-8 (Korean/CJK) + zero-width obfuscation must redact without panicking.
    let cjk_out = redact_normalized_secrets(
        "메모: 비밀\u{200B}번호\u{FEFF}1234 끝",
        &["비밀번호1234".to_owned()],
        "[redacted]",
    );
    assert_eq!(cjk_out, "메모: [redacted] 끝");

    // P1 #10: 4-5 char secret-named cookies must keep word boundaries (no false-positive corruption).
    let cookie_redactor = DynamicSecretRedactor::new(&DynamicSecrets {
        cookies: vec![("sid".to_owned(), "hello".to_owned())],
        sensitive_values: Vec::new(),
    })
    .unwrap();
    assert_eq!(
        cookie_redactor.redact_text("othello he\u{200B}llo world"),
        "othello [REDACTED] world"
    );
}

#[test]
fn cross_frame_split_fragment_matching_redacts_secrets_across_frames() {
    let mut elements = vec![
        json!({"frameId": "main", "backendNodeId": 1, "role": "text", "text": "sk_live_alpha"}),
        json!({"frameId": "frame-1", "backendNodeId": 2, "role": "text", "text": "987654321"}),
        json!({"frameId": "frame-2", "backendNodeId": 3, "role": "text", "text": "unrelated safe text"}),
    ];
    let secrets = vec!["sk_live_alpha987654321".to_owned()];
    let hit = redact_cross_frame_fragments(&mut elements, &secrets, SNAPSHOT_REDACTED);
    assert!(hit, "cross-frame split secret must be detected");
    assert_eq!(elements[0]["text"], SNAPSHOT_REDACTED);
    assert_eq!(elements[1]["text"], SNAPSHOT_REDACTED);
    assert_eq!(elements[2]["text"], "unrelated safe text");

    // Also verify finalize_observation catches cross-frame split secrets and zero-width secrets.
    let raw = json!({
        "url": "https://example.org/",
        "title": "Test",
        "ref": {"threadId": "t", "tabId": "tab-1", "generation": 1},
        "surfaceGeneration": 1,
        "frames": [
            {"frameId": "main", "parentFrameId": null, "url": "https://example.org/"},
            {"frameId": "frame-1", "parentFrameId": "main", "url": "https://example.org/sub"}
        ],
        "elements": [
            {"frameId": "main", "backendNodeId": 10, "role": "text", "text": "partOne"},
            {"frameId": "frame-1", "backendNodeId": 11, "role": "text", "text": "Part\u{200B}Two99"}
        ]
    });
    let (obs, _) = finalize_observation(
        &raw,
        &ObserveLimits::default(),
        &DynamicSecrets::of_values(&["partOnePartTwo99"]),
    );
    let dumped = obs.to_string();
    assert!(
        !dumped.contains("partOne") && !dumped.contains("Two99"),
        "cross-frame split secret leaked in observation: {dumped}"
    );
}
