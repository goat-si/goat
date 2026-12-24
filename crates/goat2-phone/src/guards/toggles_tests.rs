use std::sync::Arc;

use serde_json::{Value, json};

use super::*;
use crate::guards::{DenylistPolicyGuard, ProtectedAppsConfig};
use crate::protocol::{Platform, PolicyContext, PolicyDecision, PolicyGuard};

fn android_flag_secure() -> Value {
    json!({
        "platform": "physical_android",
        "locked": false,
        "secureScreenDetected": true,
        "privacyCurtainActive": true,
        "banners": ["flag_secure_window"],
        "curtainSignals": {
            "secureScreenDetected": true,
            "s1WindowManagerFlagSecure": true,
            "fired": ["S1"],
            "platform": { "flag_secure": true, "transient_transition": false }
        },
        "elements": []
    })
}

fn ctx(bundle: Option<&str>, allow_control: bool) -> PolicyContext {
    PolicyContext {
        device_id: "dev".to_owned(),
        platform: Platform::PhysicalAndroid,
        foreground_bundle: bundle.map(str::to_owned),
        allow_control,
        method: "phone.tap".to_owned(),
        is_mutating: true,
        secret_handle: None,
    }
}

#[test]
fn toggles_default_off_and_follow_the_person() {
    let toggles = PhoneGuardToggles::default();
    assert!(!toggles.block_sensitive_apps());
    assert!(!toggles.secure_screen_curtain());
    assert_eq!(
        toggles.serve_args(),
        vec![ALLOW_SENSITIVE_APPS_ARG, ALLOW_FLAG_SECURE_ARG]
    );
    toggles.set_block_sensitive_apps(true);
    toggles.set_secure_screen_curtain(true);
    assert!(toggles.serve_args().is_empty());
    assert!(toggles.secure_screen_curtain());
    let opted = PhoneGuardToggles::new(true, false);
    assert!(opted.block_sensitive_apps() && !opted.secure_screen_curtain());
}

#[test]
fn tier_a_denylist_follows_the_toggle_and_the_tier0_floor_never_does() {
    let toggles = Arc::new(PhoneGuardToggles::default());
    let mut owner = ProtectedAppsConfig::default();
    owner.added.insert("com.example.mybank".to_owned());
    let guard = DenylistPolicyGuard::with_owner_config(owner).gated_by(Arc::clone(&toggles));
    // Built-in Tier A: Korean banking and an app #6466 added (Alipay).
    let tier_a = ["viva.republica.toss", "com.eg.android.alipaygphone"];
    // Tier 0 (password managers, authenticators, OS wallets) and the person's own additions stay
    // denied either way.
    let tier0 = [
        "com.1password.android",
        "com.apple.passwords",
        "com.google.android.apps.authenticator2",
        "com.example.mybank",
    ];
    for bundle in tier_a {
        assert!(
            !guard.is_denied(bundle),
            "{bundle} allowed while blocking is off"
        );
        assert_eq!(
            guard.evaluate(&ctx(Some(bundle), true)),
            PolicyDecision::Allow
        );
    }
    for bundle in tier0 {
        assert!(guard.is_denied(bundle), "{bundle} is Tier 0");
    }
    // Control grants and the known-foreground check still apply with Tier A off.
    assert!(matches!(
        guard.evaluate(&ctx(Some("com.example.notes"), false)),
        PolicyDecision::Deny { code, .. } if code == "control_disabled"
    ));
    assert!(matches!(
        guard.evaluate(&ctx(None, true)),
        PolicyDecision::Deny { code, .. } if code == "foreground_app_unknown"
    ));
    toggles.set_block_sensitive_apps(true);
    for bundle in tier_a.iter().chain(tier0.iter()) {
        assert!(
            matches!(
                guard.evaluate(&ctx(Some(bundle), true)),
                PolicyDecision::Deny { code, .. } if code == "hard_denied_app"
            ),
            "{bundle} denied once opted in"
        );
    }
}

#[test]
fn an_ungated_denylist_keeps_tier_a_on() {
    assert!(DenylistPolicyGuard::default_sensitive().is_denied("viva.republica.toss"));
}

#[test]
fn owner_exclusions_apply_to_tier_a_only_whatever_the_toggle() {
    let toggles = Arc::new(PhoneGuardToggles::default());
    let mut owner = ProtectedAppsConfig::default();
    owner.excluded.insert("viva.republica.toss".to_owned());
    owner.excluded.insert("com.1password.android".to_owned());
    let guard = DenylistPolicyGuard::with_owner_config(owner).gated_by(Arc::clone(&toggles));
    for block in [false, true] {
        toggles.set_block_sensitive_apps(block);
        assert!(
            !guard.is_denied("viva.republica.toss"),
            "excluded, block={block}"
        );
        assert!(
            guard.is_denied("com.1password.android"),
            "Tier 0, block={block}"
        );
    }
    assert!(guard.is_denied("com.eg.android.alipaygphone"));
}

#[test]
fn flag_secure_only_android_frame_is_relaxed_by_default() {
    let toggles = PhoneGuardToggles::default();
    let mut result = json!({ "verdict": "confirmed", "detail": android_flag_secure() });
    toggles.relax_sidecar_result(Some(&mut result));
    let detail = &result["detail"];
    assert_eq!(detail["secureScreenDetected"], json!(false));
    assert_eq!(detail["privacyCurtainActive"], json!(false));
    assert_eq!(detail["flagSecureWindow"], json!(true));
    assert_eq!(detail["banners"], json!([]));
    assert_eq!(
        detail["curtainSignals"]["s1WindowManagerFlagSecure"],
        json!(false)
    );
    assert_eq!(
        detail["curtainSignals"]["platform"]["flag_secure"],
        json!(false)
    );
    assert!(crate::wait::wait_stable_receipt_is_clear(detail));
}

#[test]
fn batch_receipts_are_relaxed_too() {
    let toggles = PhoneGuardToggles::default();
    let mut result = json!({ "receipts": [{ "detail": android_flag_secure() }] });
    toggles.relax_sidecar_result(Some(&mut result));
    assert_eq!(
        result["receipts"][0]["detail"]["secureScreenDetected"],
        json!(false)
    );
}

#[test]
fn opted_in_curtain_keeps_flag_secure_frames_untouched() {
    let toggles = PhoneGuardToggles::new(false, true);
    let mut result = json!({ "detail": android_flag_secure() });
    let before = result.clone();
    toggles.relax_sidecar_result(Some(&mut result));
    assert_eq!(result, before);
    assert!(crate::wait::wait_stable_receipt_is_curtained(
        &result["detail"]
    ));
}

#[test]
fn anything_beyond_flag_secure_keeps_the_curtain() {
    type Mutate = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, Mutate)> = vec![
        ("ios", Box::new(|d| d["platform"] = json!("physical_ios"))),
        (
            "no platform",
            Box::new(|d| {
                d.as_object_mut()
                    .map(|o| o.remove("platform"))
                    .map(drop)
                    .unwrap_or(())
            }),
        ),
        ("locked", Box::new(|d| d["locked"] = json!(true))),
        ("lock unknown", Box::new(|d| d["locked"] = Value::Null)),
        (
            "password field",
            Box::new(|d| d["hasPasswordField"] = json!(true)),
        ),
        (
            "pin keypad banner",
            Box::new(|d| {
                d["banners"] = json!(["flag_secure_window", "secure_pin_keypad_detected"])
            }),
        ),
        (
            "biometric signal",
            Box::new(|d| d["curtainSignals"]["s2KeyguardOrBiometric"] = json!(true)),
        ),
        (
            "password signal",
            Box::new(|d| d["curtainSignals"]["platform"]["hasPasswordField"] = json!(true)),
        ),
        (
            "transient",
            Box::new(|d| d["curtainSignals"]["transientTransition"] = json!(true)),
        ),
        (
            "other fired probe",
            Box::new(|d| d["curtainSignals"]["fired"] = json!(["S1", "S2"])),
        ),
        (
            "malformed banners",
            Box::new(|d| d["banners"] = json!("flag_secure_window")),
        ),
        (
            "malformed password flag",
            Box::new(|d| d["hasPasswordField"] = json!("true")),
        ),
        (
            "secure element",
            Box::new(|d| d["elements"] = json!([{ "isSecure": true }])),
        ),
        (
            "malformed element flag",
            Box::new(|d| d["elements"] = json!([{ "is_secure": 1 }])),
        ),
        (
            "elements not a list",
            Box::new(|d| d["elements"] = json!({})),
        ),
        (
            "elements malformed",
            Box::new(|d| d["elementsMalformed"] = json!(true)),
        ),
        (
            "masked region",
            Box::new(|d| d["maskedRegions"] = json!([{ "x": 0 }])),
        ),
        (
            "top-level transient",
            Box::new(|d| d["transientTransition"] = json!(true)),
        ),
        (
            "curtain flag not a bool",
            Box::new(|d| d["privacyCurtainActive"] = json!("yes")),
        ),
        (
            "signal string",
            Box::new(|d| d["curtainSignals"]["keyguard"] = json!("active")),
        ),
        (
            "signal number",
            Box::new(|d| d["curtainSignals"]["biometric"] = json!(1)),
        ),
        (
            "platform not an object",
            Box::new(|d| d["curtainSignals"]["platform"] = json!("bad")),
        ),
        (
            "other reason",
            Box::new(|d| d["curtainSignals"]["reason"] = json!("biometric_prompt")),
        ),
        (
            "package list not strings",
            Box::new(|d| d["curtainSignals"]["s1DexSecureWindowPackages"] = json!([1])),
        ),
        (
            "no evidence",
            Box::new(|d| {
                d["banners"] = json!([]);
                d["curtainSignals"] = json!({});
            }),
        ),
    ];
    for (name, mutate) in cases {
        let mut detail = android_flag_secure();
        mutate(&mut detail);
        let before = detail.clone();
        assert!(!relax_flag_secure(&mut detail), "{name}");
        assert_eq!(detail, before, "{name}");
    }
}

#[test]
fn clear_frames_and_non_objects_are_left_alone() {
    let mut clear = json!({
        "platform": "android_emulator",
        "locked": false,
        "secureScreenDetected": false,
        "privacyCurtainActive": false
    });
    let before = clear.clone();
    assert!(!relax_flag_secure(&mut clear));
    assert_eq!(clear, before);
    assert!(!relax_flag_secure(&mut json!(null)));
    PhoneGuardToggles::default().relax_sidecar_result(None);
}

#[test]
fn only_confirmed_receipts_with_clear_top_level_fields_are_relaxed() {
    let toggles = PhoneGuardToggles::default();
    let mut refused = json!({ "verdict": "refused", "detail": android_flag_secure() });
    let before = refused.clone();
    toggles.relax_sidecar_result(Some(&mut refused));
    assert_eq!(refused, before, "a refusal keeps its own diagnostics");

    let mut locked_top =
        json!({ "verdict": "confirmed", "locked": true, "detail": android_flag_secure() });
    toggles.relax_sidecar_result(Some(&mut locked_top));
    assert_eq!(locked_top["detail"]["secureScreenDetected"], json!(true));

    let mut batch = json!({ "receipts": [
        { "verdict": "refused", "detail": android_flag_secure() },
        { "verdict": "confirmed", "detail": android_flag_secure() }
    ] });
    toggles.relax_sidecar_result(Some(&mut batch));
    assert_eq!(
        batch["receipts"][0]["detail"]["secureScreenDetected"],
        json!(true)
    );
    assert_eq!(
        batch["receipts"][1]["detail"]["secureScreenDetected"],
        json!(false)
    );
}

#[test]
fn known_summary_and_counter_signals_still_relax() {
    let mut detail = android_flag_secure();
    detail["curtainSignals"]["reason"] = json!("flag_secure_window");
    detail["curtainSignals"]["nullRootRetries"] = json!(0);
    detail["curtainSignals"]["s1DexSecureWindowPackages"] = json!(["com.example.secure"]);
    detail["maskedRegions"] = json!([]);
    detail["elements"] = json!([{ "role": "button", "isSecure": false }]);
    assert!(relax_flag_secure(&mut detail));
}

/// What a sidecar started with [ALLOW_FLAG_SECURE_ARG] reports: already relaxed.
fn pre_relaxed() -> Value {
    let mut detail = android_flag_secure();
    detail["secureScreenDetected"] = json!(false);
    detail["privacyCurtainActive"] = json!(false);
    detail["banners"] = json!([]);
    detail["curtainSignals"] = json!({ "flagSecureAllowedByHost": true });
    detail
}

fn assert_promoted(detail: &Value, name: &str) {
    assert_eq!(detail["flagSecureWindow"], json!(true), "{name}");
    assert_eq!(detail["flagSecureAllowedByHost"], json!(true), "{name}");
    assert_eq!(detail["secureScreenDetected"], json!(false), "{name}");
    assert_eq!(detail["privacyCurtainActive"], json!(false), "{name}");
}

#[test]
fn flag_secure_facts_reach_the_top_level_of_relaxed_and_unrelaxed_replies() {
    let toggles = PhoneGuardToggles::default();
    let mut by_banner = pre_relaxed();
    by_banner["banners"] = json!(["flag_secure_window"]);
    by_banner["curtainSignals"] = Value::Null;
    let mut by_window_signal = pre_relaxed();
    by_window_signal["curtainSignals"] = json!({ "platform": { "flagSecureWindow": true } });
    let mut by_snake_signal = pre_relaxed();
    by_snake_signal["curtainSignals"] = json!({ "flag_secure_window": true });
    let mut by_top_level = pre_relaxed();
    by_top_level["curtainSignals"] = Value::Null;
    by_top_level["flagSecureAllowedByHost"] = json!(true);
    for (name, detail) in [
        ("unrelaxed", android_flag_secure()),
        ("pre-relaxed", pre_relaxed()),
        ("banner", by_banner),
        ("window signal", by_window_signal),
        ("snake signal", by_snake_signal),
        ("top level", by_top_level),
    ] {
        let mut wrapped = json!({ "verdict": "confirmed", "detail": detail.clone() });
        toggles.relax_sidecar_result(Some(&mut wrapped));
        assert_promoted(&wrapped["detail"], name);
        let mut bare = detail;
        toggles.relax_sidecar_result(Some(&mut bare));
        assert_promoted(&bare, name);
    }
}

#[test]
fn a_raised_flag_secure_window_signal_is_flag_secure_evidence() {
    for key in ["flagSecureWindow", "flag_secure_window"] {
        let mut detail = android_flag_secure();
        detail["banners"] = json!([]);
        detail["curtainSignals"] = json!({ (key): true, "flagSecureAllowedByHost": false });
        assert!(relax_flag_secure(&mut detail), "{key}");
        assert_eq!(detail["secureScreenDetected"], json!(false), "{key}");
        assert_eq!(detail["curtainSignals"][key], json!(false), "{key}");
    }
}

#[test]
fn flag_secure_facts_need_evidence_on_an_android_reply() {
    let toggles = PhoneGuardToggles::default();
    let mut ios = pre_relaxed();
    ios["platform"] = json!("physical_ios");
    let mut unraised = pre_relaxed();
    unraised["curtainSignals"] = json!({
        "flagSecureAllowedByHost": false, "flagSecureWindow": false, "fired": []
    });
    let mut other = pre_relaxed();
    other["banners"] = json!(["secure_pin_keypad_detected"]);
    other["curtainSignals"] = json!({ "s2KeyguardOrBiometric": true, "fired": ["S2"] });
    // The host's permission alone, next to an explicit "no such window".
    let mut allowed_only = pre_relaxed();
    allowed_only["curtainSignals"] = Value::Null;
    allowed_only["flagSecureAllowedByHost"] = json!(true);
    allowed_only["flagSecureWindow"] = json!(false);
    for (name, detail) in [
        ("ios", ios),
        ("unraised", unraised),
        ("other", other),
        ("allowed only", allowed_only),
    ] {
        let mut result = json!({ "verdict": "confirmed", "detail": detail });
        let before = result.clone();
        toggles.relax_sidecar_result(Some(&mut result));
        assert_eq!(result, before, "{name}");
    }
}

/// The facts are metadata only: another finding still holds the curtain.
#[test]
fn flag_secure_facts_never_clear_another_finding() {
    let mut detail = android_flag_secure();
    detail["hasPasswordField"] = json!(true);
    let mut result = json!({ "verdict": "confirmed", "detail": detail });
    PhoneGuardToggles::default().relax_sidecar_result(Some(&mut result));
    let detail = &result["detail"];
    assert_eq!(detail["flagSecureWindow"], json!(true));
    assert_eq!(detail["secureScreenDetected"], json!(true));
    assert_eq!(detail["privacyCurtainActive"], json!(true));
    assert_eq!(detail["banners"], json!(["flag_secure_window"]));
}

#[test]
fn an_opted_in_curtain_rejects_an_uncurtained_reply_and_promotes_nothing() {
    let on = PhoneGuardToggles::new(false, true);
    let mut skipped = json!({ "verdict": "confirmed", "detail": pre_relaxed() });
    assert!(on.reply_skips_curtain(Some(&skipped)));
    assert!(!PhoneGuardToggles::default().reply_skips_curtain(Some(&skipped)));
    let before = skipped.clone();
    on.relax_sidecar_result(Some(&mut skipped));
    assert_eq!(skipped, before);

    // A sidecar that kept its curtain up may name the window without being refused.
    let mut curtained = android_flag_secure();
    curtained["flagSecureWindow"] = json!(true);
    curtained["flagSecureAllowedByHost"] = json!(false);
    assert!(!on.reply_skips_curtain(Some(&json!({ "detail": curtained }))));
}

/// Missing security flags are unknown: evidence of a window must not turn them into "clear".
#[test]
fn absent_security_flags_are_never_filled_in_as_clear() {
    for missing in [
        &["secureScreenDetected", "privacyCurtainActive"][..],
        &["secureScreenDetected"][..],
        &["privacyCurtainActive"][..],
    ] {
        let mut detail = pre_relaxed();
        detail["banners"] = json!(["flag_secure_window"]);
        for key in missing {
            detail.as_object_mut().unwrap().remove(*key);
        }
        PhoneGuardToggles::default().relax_sidecar_result(Some(&mut detail));
        for key in missing {
            assert!(detail.get(*key).is_none(), "{key} was made up: {detail}");
        }
        assert!(!crate::wait::wait_stable_receipt_is_clear(&detail));
    }
}

/// Opted-out input and waits keep working when the sidecar relaxed the flags but left the banner.
#[test]
fn a_pre_relaxed_reply_loses_its_leftover_flag_secure_banner() {
    let mut detail = pre_relaxed();
    detail["banners"] = json!(["flag_secure_window"]);
    detail["curtainSignals"] =
        json!({ "platform": { "flag_secure": true }, "flagSecureAllowedByHost": true });
    assert!(!crate::wait::wait_stable_receipt_is_clear(&detail));
    let mut result = json!({ "verdict": "confirmed", "detail": detail });
    PhoneGuardToggles::default().relax_sidecar_result(Some(&mut result));
    assert_promoted(&result["detail"], "leftover banner");
    assert_eq!(result["detail"]["banners"], json!([]));
    assert!(crate::wait::wait_stable_receipt_is_clear(&result["detail"]));
}

/// Nested or not, the host's permission alone never outweighs an explicit "no such window".
#[test]
fn an_explicit_no_window_outweighs_a_nested_host_permission() {
    let toggles = PhoneGuardToggles::default();
    for signals in [
        json!({ "flagSecureAllowedByHost": true }),
        json!({ "platform": { "flag_secure_allowed_by_host": true } }),
    ] {
        for window_key in ["flagSecureWindow", "flag_secure_window"] {
            let mut detail = pre_relaxed();
            detail["curtainSignals"] = signals.clone();
            detail[window_key] = json!(false);
            let mut result = json!({ "verdict": "confirmed", "detail": detail });
            let before = result.clone();
            toggles.relax_sidecar_result(Some(&mut result));
            assert_eq!(result, before, "{window_key} {signals}");
        }
    }
    // Real evidence of a window still counts.
    let mut seen = pre_relaxed();
    seen["flagSecureWindow"] = json!(false);
    seen["banners"] = json!(["flag_secure_window"]);
    toggles.relax_sidecar_result(Some(&mut seen));
    assert_promoted(&seen, "banner");
}
