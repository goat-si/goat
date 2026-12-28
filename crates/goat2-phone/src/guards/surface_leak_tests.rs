use serde_json::{Value, json};

use super::{DenylistPolicyGuard, SYSTEM_SURFACES, detect_sensitive_surface_leak};

const DENIED: &str = "com.kakaobank.channel";
const SYSTEM_UI: &str = "com.android.systemui";
const LISTS: [&str; 5] = [
    "visibleWindows",
    "windows",
    "overlayBundles",
    "notifications",
    "elements",
];

/// A denied app's status-bar glyph drawn by SystemUI, in physical pixels at density 3.
fn icon() -> Value {
    json!({
        "bundleId": DENIED, "packageName": SYSTEM_UI, "role": "status_bar_icon",
        "bounds": { "x": 200, "y": 30, "width": 66, "height": 66 }
    })
}

fn screen(list: &str, entry: Value) -> Value {
    json!({
        "platform": "physical_android",
        "foregroundBundle": "com.example.notes",
        "density": 3.0,
        "locked": false,
        "notificationShadeOpen": false,
        (list): [entry]
    })
}

fn leaks(detail: &Value) -> bool {
    detect_sensitive_surface_leak(&DenylistPolicyGuard::default_sensitive(), detail).is_some()
}

fn with(mut value: Value, fields: &[(&str, Value)]) -> Value {
    for (key, field) in fields {
        value[*key] = field.clone();
    }
    value
}

fn without(mut value: Value, key: &str) -> Value {
    value.as_object_mut().unwrap().remove(key);
    value
}

#[test]
fn a_system_ui_status_icon_within_48dp_at_a_known_density_passes() {
    for list in LISTS {
        assert!(!leaks(&screen(list, icon())), "{list}");
    }
    // The band is 48dp: 144px at density 3, exactly filled here and one pixel over below.
    let sized = |h: u32| {
        with(
            icon(),
            &[(
                "bounds",
                json!({ "x": 0, "y": 0, "width": 48, "height": h }),
            )],
        )
    };
    assert!(!leaks(&screen("elements", sized(144))));
    assert!(leaks(&screen("elements", sized(145))));
    // The same pixels are too tall for a lower-density screen.
    let low = with(screen("elements", icon()), &[("density", json!(1.0))]);
    assert!(leaks(&low));
}

#[test]
fn an_unknown_or_invalid_density_fails_closed() {
    let tiny = with(
        icon(),
        &[(
            "bounds",
            json!({ "x": 4, "y": 4, "width": 12, "height": 12 }),
        )],
    );
    let base = screen("elements", tiny);
    assert!(!leaks(&base));
    assert!(leaks(&without(base.clone(), "density")));
    // 480 is a dots-per-inch value: as a scale it would exempt the whole screen.
    for density in [json!(null), json!(0), json!(-3.0), json!("3.0"), json!(480)] {
        assert!(
            leaks(&with(base.clone(), &[("density", density.clone())])),
            "{density}"
        );
    }
}

#[test]
fn missing_or_uncertain_lock_and_shade_metadata_fails_closed() {
    let base = screen("elements", icon());
    assert!(!leaks(&base));
    for key in ["locked", "notificationShadeOpen"] {
        assert!(leaks(&without(base.clone(), key)), "missing {key}");
    }
    for (key, value) in [
        ("locked", json!(true)),
        ("locked", json!(null)),
        ("locked", json!("false")),
        ("keyguardActive", json!(null)),
        ("keyguardActive", json!(true)),
        ("notificationShadeOpen", json!(true)),
        ("shadeExpanded", json!(true)),
        ("surface", json!("notification_shade")),
        ("surface", json!("lockscreen")),
        ("foregroundBundle", json!(SYSTEM_UI)),
        ("platform", json!("physical_ios")),
    ] {
        assert!(
            leaks(&with(base.clone(), &[(key, value.clone())])),
            "{key}={value}"
        );
        if key != "foregroundBundle" && key != "platform" {
            let entry = with(icon(), &[(key, value.clone())]);
            assert!(leaks(&screen("elements", entry)), "entry {key}={value}");
        }
    }
}

#[test]
fn a_heads_up_banner_icon_in_the_top_band_is_not_exempt() {
    for list in LISTS {
        // Attributed to the app alone: nothing shows SystemUI drew it as a status icon.
        assert!(
            leaks(&screen(list, without(icon(), "packageName"))),
            "{list}"
        );
        for (key, value) in [
            ("surface", json!("heads_up")),
            ("surface", json!("HeadsUpNotification")),
            ("headsUp", json!(true)),
            ("isHeadsUp", json!(true)),
            ("isHeadsUp", json!(null)),
            ("parent", json!("heads-up banner")),
            ("parentRole", json!("notification_shade")),
            ("parent", json!({ "role": "banner" })),
        ] {
            let entry = with(icon(), &[(key, value.clone())]);
            assert!(leaks(&screen(list, entry)), "{list} {key}={value}");
        }
        for (key, value) in [
            ("headsUpActive", json!(true)),
            ("systemSurface", json!("heads_up")),
        ] {
            let detail = with(screen(list, icon()), &[(key, value.clone())]);
            assert!(leaks(&detail), "{list} screen {key}={value}");
        }
    }
}

#[test]
fn an_image_role_or_any_text_is_never_exempt() {
    for list in LISTS {
        assert!(
            leaks(&screen(list, with(icon(), &[("role", json!("image"))]))),
            "{list}"
        );
        assert!(
            leaks(&screen(list, with(icon(), &[("type", json!("image"))]))),
            "{list}"
        );
        for key in [
            "title",
            "text",
            "body",
            "value",
            "label",
            "contentDescription",
        ] {
            let entry = with(icon(), &[(key, json!("Deposit received"))]);
            assert!(leaks(&screen(list, entry)), "{list} {key}");
        }
    }
}

/// SystemUI hosting a node must not hide the denied app the same node names.
#[test]
fn a_denied_app_is_found_under_any_identity_key() {
    let window = json!({
        "bundleId": SYSTEM_UI, "packageName": DENIED,
        "bounds": { "x": 0, "y": 0, "width": 1080, "height": 400 }
    });
    for list in ["visibleWindows", "recentApps", "notifications", "elements"] {
        assert!(leaks(&screen(list, window.clone())), "{list}");
    }
}

/// A new system surface cannot ship half registered. Every host in the table is on both protected
/// lists, is refused in front and over an app, and tells people why. Every Apple host on either
/// list has its row.
#[test]
fn every_system_surface_is_registered_everywhere() {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use super::super::{
        DEFAULT_SENSITIVE_PHONE_BUNDLES, IMMUTABLE_PROTECTED_PHONE_BUNDLES, PhoneGuardToggles,
    };
    use crate::protocol::{Platform, PolicyContext, PolicyDecision, PolicyGuard};

    // The person's protected-app choice is off here, so only the floor counts.
    let guard =
        DenylistPolicyGuard::default_sensitive().gated_by(Arc::new(PhoneGuardToggles::default()));
    let mut rows = BTreeSet::new();
    let mut reasons = BTreeSet::new();
    for surface in SYSTEM_SURFACES {
        assert!(!surface.hosts.is_empty(), "{}", surface.reason);
        assert!(reasons.insert(surface.reason), "{} twice", surface.reason);
        assert!(!surface.reason.contains("com."), "{}", surface.reason);
        for host in surface.hosts {
            assert!(rows.insert(*host), "{host} twice");
            assert_eq!(*host, host.to_ascii_lowercase());
            assert!(DEFAULT_SENSITIVE_PHONE_BUNDLES.contains(host), "{host}");
            assert!(IMMUTABLE_PROTECTED_PHONE_BUNDLES.contains(host), "{host}");
            for is_mutating in [true, false] {
                let decision = guard.evaluate(&PolicyContext {
                    device_id: "dev-1".to_owned(),
                    platform: Platform::PhysicalIos,
                    foreground_bundle: Some((*host).to_owned()),
                    allow_control: true,
                    method: "phone.tap".to_owned(),
                    is_mutating,
                    secret_handle: None,
                });
                assert!(
                    matches!(&decision, PolicyDecision::Deny { code, .. } if code == "hard_denied_app"),
                    "{host}: {decision:?}"
                );
            }
            for key in ["allBundles", "all_bundles"] {
                let over_app = json!({
                    "foregroundBundle": "com.example.shop", "surfaceAttested": true,
                    key: ["com.example.shop", host.to_ascii_uppercase()]
                });
                let leak = detect_sensitive_surface_leak(&guard, &over_app);
                assert_eq!(
                    leak.map(|leak| (leak.code, leak.reason)),
                    Some(("hard_denied_app", surface.reason)),
                    "{host}"
                );
            }
        }
    }
    for list in [
        DEFAULT_SENSITIVE_PHONE_BUNDLES,
        IMMUTABLE_PROTECTED_PHONE_BUNDLES,
    ] {
        let listed: BTreeSet<&str> = list
            .iter()
            .copied()
            .filter(|bundle| bundle.starts_with("com.apple."))
            .collect();
        assert_eq!(rows, listed);
    }
}
