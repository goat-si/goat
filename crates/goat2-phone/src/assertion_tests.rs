use serde_json::{Value, json};

use super::*;

fn screen(extra: Value) -> Value {
    let mut detail = json!({
        "locked": false, "secureScreenDetected": false, "privacyCurtainActive": false,
        "foregroundBundle": "com.apple.Preferences",
        "elements": [
            { "label": "Wi-Fi", "role": "static_text", "enabled": true, "isSecure": false },
            { "label": "Wi-Fi", "role": "switch", "value": "1", "enabled": true, "isSecure": false },
            { "label": "Airplane Mode", "role": "switch", "value": "0", "enabled": false },
            { "label": "Offscreen row", "role": "button", "onScreen": false }
        ]
    });
    for (key, value) in extra.as_object().unwrap() {
        detail[key] = value.clone();
    }
    detail
}

fn judge(spec: Value, extra: Value) -> AssertVerdict {
    ScreenAssertion::parse(&spec).unwrap().judge(&screen(extra))
}

#[test]
fn each_condition_passes_and_names_itself_when_it_fails() {
    for spec in [
        json!({ "text": "wi-fi" }),
        json!({ "gone": "Loading" }),
        json!({ "gone": "Offscreen row" }),
        json!({ "label": "Wi-Fi", "role": "switch", "value": "1", "enabled": true }),
        json!({ "label": "Airplane Mode", "enabled": false }),
        json!({ "foregroundBundle": "com.apple.preferences" }),
    ] {
        assert_eq!(
            judge(spec.clone(), json!({})),
            AssertVerdict::Passed,
            "{spec}"
        );
    }
    for (spec, condition) in [
        (json!({ "text": "Bluetooth" }), "text"),
        (json!({ "gone": "Wi-Fi" }), "gone"),
        (json!({ "label": "Wi" }), "label"),
        (json!({ "label": "Wi-Fi", "role": "slider" }), "role"),
        (
            json!({ "label": "Wi-Fi", "role": "switch", "value": "0" }),
            "value",
        ),
        (
            json!({ "label": "Airplane Mode", "enabled": true }),
            "enabled",
        ),
        (
            json!({ "text": "Wi-Fi", "foregroundBundle": "com.example.x" }),
            "foreground_bundle",
        ),
    ] {
        assert_eq!(
            judge(spec.clone(), json!({})),
            AssertVerdict::Failed(condition),
            "{spec}"
        );
    }
}

#[test]
fn a_locked_curtained_or_unknown_screen_answers_nothing() {
    for (extra, code) in [
        (json!({ "locked": true }), "device_locked"),
        (
            json!({ "secureScreenDetected": true }),
            "secure_screen_detected",
        ),
        (
            json!({ "privacyCurtainActive": true }),
            "privacy_curtain_active",
        ),
        (json!({ "locked": null }), "screen_not_readable"),
    ] {
        for spec in [
            json!({ "text": "Wi-Fi" }),
            json!({ "foregroundBundle": "com.apple.Preferences" }),
        ] {
            assert_eq!(
                judge(spec, extra.clone()),
                AssertVerdict::Refused(code.to_owned()),
                "{extra}"
            );
        }
    }
}

#[test]
fn a_password_screen_answers_no_question_about_its_text() {
    let field = json!([{ "label": "Password", "role": "text_field", "value": "hunter2", "isSecure": true }]);
    for extra in [
        json!({ "elements": field }),
        json!({ "elements": [{ "label": "PIN", "value": "1234", "isSecure": "yes" }] }),
        json!({ "hasPasswordField": true }),
        json!({ "hasPasswordField": "maybe" }),
        json!({ "maskedRegions": [{ "x": 0 }] }),
        json!({ "maskedRegions": "bad" }),
    ] {
        for spec in [
            json!({ "text": "hunter2" }),
            json!({ "gone": "hunter2" }),
            json!({ "label": "Password" }),
            json!({ "label": "Password", "value": "hunter2" }),
        ] {
            assert_eq!(
                judge(spec.clone(), extra.clone()),
                AssertVerdict::Refused("secure_element_blocked".to_owned()),
                "{spec} {extra}"
            );
        }
        let app = json!({ "foregroundBundle": "com.apple.Preferences" });
        assert_eq!(judge(app, extra), AssertVerdict::Passed);
    }
}

#[test]
fn gone_needs_the_whole_tree() {
    for extra in [
        json!({ "elements": [] }),
        json!({ "banners": ["ax_tree_truncated"] }),
        json!({ "elementsTruncated": true }),
        json!({ "elements": "bad" }),
        json!({ "elementsMalformed": true }),
    ] {
        assert_eq!(
            judge(json!({ "gone": "Loading" }), extra.clone()),
            AssertVerdict::Refused("screen_not_readable".to_owned()),
            "{extra}"
        );
    }
}

#[test]
fn a_spec_without_a_usable_condition_is_refused() {
    for spec in [
        json!({}),
        json!("Wi-Fi"),
        json!({ "text": "" }),
        json!({ "text": 1 }),
        json!({ "value": "1" }),
        json!({ "role": "switch" }),
        json!({ "label": "x", "enabled": "yes" }),
        json!({ "text": "x", "ref": "@e1" }),
        json!({ "text": "x".repeat(257) }),
    ] {
        assert!(ScreenAssertion::parse(&spec).is_err(), "{spec}");
    }
}

#[test]
fn a_screen_may_be_kept_unless_it_is_protected_or_was_not_read() {
    let judge = |extra: serde_json::Value| {
        let mut detail = serde_json::json!({
            "locked": false, "secureScreenDetected": false, "privacyCurtainActive": false,
            "elements": [],
        });
        for (key, value) in extra.as_object().unwrap() {
            detail[key] = value.clone();
        }
        ScreenAssertion::may_be_kept().judge(&detail)
    };
    use serde_json::json;
    assert_eq!(judge(json!({})), AssertVerdict::Passed, "a game");
    assert_eq!(
        judge(json!({ "elementsTruncated": true })),
        AssertVerdict::Passed
    );
    for (extra, code) in [
        (
            json!({ "elements": [{ "isSecure": true }] }),
            "secure_element_blocked",
        ),
        (
            json!({ "hasPasswordField": true }),
            "secure_element_blocked",
        ),
        (json!({ "locked": true }), "device_locked"),
        (json!({ "locked": null }), "screen_not_readable"),
        (json!({ "axTreeFailure": true }), "screen_not_readable"),
        (json!({ "elements": null }), "screen_not_readable"),
    ] {
        assert_eq!(judge(extra.clone()), refused(code), "{extra}");
    }
}
