use super::*;
#[test]
fn sensitive_fields_and_cards() {
    assert!(is_sensitive_field(&FieldDescriptor {
        type_: Some("password".into()),
        ..Default::default()
    }));
    assert!(is_sensitive_field(&FieldDescriptor {
        autocomplete: Some("cc-number".into()),
        ..Default::default()
    }));
    assert!(is_sensitive_field(&FieldDescriptor {
        autocomplete: Some("one-time-code".into()),
        ..Default::default()
    }));
    assert!(contains_luhn_card_number("4111 1111 1111 1111"));
    assert!(!redact_url("https://example.org/?token=abcdef").contains("abcdef"));
}

#[test]
fn screenshot_masks_secrets_and_overflow() {
    let frame = CollectedFrame {
        fields: vec![
            CollectedField {
                index: 1,
                type_: Some("password".into()),
                ..Default::default()
            },
            CollectedField {
                index: 2,
                value: "safe".into(),
                ..Default::default()
            },
        ],
        texts: vec![CollectedText {
            index: 3,
            text: "my secret value".into(),
        }],
        overflow: true,
    };
    let decision = decide_screenshot_frame(&frame, &["secret".into()]);
    assert_eq!(decision.show, vec![2]);
    assert_eq!(decision.mask, vec![3]);
    assert!(decision.mask_all_text);
}

#[test]
fn observation_hides_sensitive_and_applies_limits() {
    let raw = serde_json::json!({"url":"https://example.org/?token=abc", "title":"Title", "ref":{"tabId":"t"}, "surfaceGeneration":1, "frames":[{"frameId":"main","parentFrameId":null}], "elements":[{"frameId":"main", "backendNodeId":1,"parentBackendNodeId":null,"role":"textbox","name":"secretvalue", "sensitive":true,"field":{"kind":"password","filled":true,"selected":["secretvalue"]}}, {"frameId":"main","backendNodeId":2,"parentBackendNodeId":null,"role":"text","text":"hello"}]});
    let limits = ObserveLimits {
        max_elements: 1,
        ..Default::default()
    };
    let (out, cut) = finalize_observation(&raw, &limits, &[]);
    assert!(cut);
    assert_eq!(out["elements"][0]["omitted"], "sensitive");
    assert!(!out.to_string().contains("secretvalue"));
    assert!(!out.to_string().contains("token=abc"));
    assert_eq!(out["omitted"]["byReason"]["cap"], 1);
}
