use super::*;
#[test]
fn short_secret_in_text_and_screenshot() {
    for secret in ["x", "ab", "abc", "abcdefgh"] {
        let secrets = vec![secret.to_string()];
        let text = format!("Your PIN is {secret}!");
        assert_eq!(clean(&text, &secrets, false), "Your PIN is [REDACTED]!");
        let frame = CollectedFrame {
            texts: vec![CollectedText {
                index: 1,
                text,
                at: Some((0.0, 0.0, 10.0)),
            }],
            ..Default::default()
        };
        assert_eq!(decide_screenshot_frame(&frame, &secrets).mask, vec![1]);
    }
    assert_eq!(clean("about", &["ab".into()], false), "about");
    assert!(!matches_secret("about", &["ab".into()]));
    // A blank value masks nothing: it would only shred the spacing of every text run.
    assert_eq!(clean("x . . y", &[" ".into()], false), "x . . y");
    assert!(!matches_secret("x . . y", &[" ".into()]));
}
#[test]
fn sensitive_subframes_are_omitted() {
    let raw = json!({"frames":[{"frameId":"main","parentFrameId":null},{"frameId":"child","parentFrameId":"main","url":"https://login.example.org/"}],"elements":[{"frameId":"child","backendNodeId":2,"role":"text","text":"private"}]});
    let (out, _) = finalize_observation(&raw, &ObserveLimits::default(), &[]);
    assert_eq!(out["frames"][1]["omitted"], "cross_origin");
    assert!(out["elements"].as_array().unwrap().is_empty());
}
#[test]
fn malformed_observation_never_echoes_unvalidated_fields() {
    let raw = json!({"ref":{"threadId":"safe", "tabId":"safe", "generation":1, "extra":"raw-secret"},"surfaceGeneration":{"value":"raw-secret"},"frames":[{"frameId":"main","parentFrameId":{"value":"raw-secret"}}],"elements":[{"frameId":"main","backendNodeId":1,"role":"button","states":["raw-secret"],"bounds":{"x":"raw-secret"},"field":{"kind":"raw-secret","filled":"raw-secret"}}]});
    let (out, _) = finalize_observation(&raw, &ObserveLimits::default(), &[]);
    assert!(!out.to_string().contains("raw-secret"), "{out}");
}

#[test]
fn encoded_filled_secret_is_masked() {
    let frame = CollectedFrame {
        texts: vec![CollectedText {
            index: 1,
            text: "hello%20world".into(),
            at: Some((0.0, 0.0, 10.0)),
        }],
        ..Default::default()
    };
    assert_eq!(
        decide_screenshot_frame(&frame, &["hello world".into()]).mask,
        vec![1]
    );
}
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
            at: Some((0.0, 0.0, 10.0)),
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

#[test]
fn fragments_side_by_side_on_screen_mask_all_text() {
    let run = |index: usize, text: &str, x: f64, y: f64| CollectedText {
        index,
        text: text.into(),
        at: Some((x, y, 20.0)),
    };
    // DOM order: "Visu", an unrelated label far below, "alSecret77" placed right after "Visu".
    let frame = CollectedFrame {
        texts: vec![
            run(0, "Visu", 10.0, 100.0),
            run(1, "footer", 10.0, 800.0),
            run(2, "alSecret77", 58.0, 101.0),
        ],
        ..Default::default()
    };
    let secrets = vec!["VisualSecret77".to_owned()];
    assert!(decide_screenshot_frame(&frame, &secrets).mask_all_text);
    // Unrelated runs alone stay shown.
    let calm = CollectedFrame {
        texts: vec![run(0, "Hello", 10.0, 100.0), run(1, "world", 70.0, 100.0)],
        ..Default::default()
    };
    assert!(!decide_screenshot_frame(&calm, &secrets).mask_all_text);
}
