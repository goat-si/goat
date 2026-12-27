//! Turn item regression tests.

use super::*;
use crate::{ScreenCallMeta, ScreenRunMeta, ScreenTargetLabel};

#[test]
fn receipts_strip_unsafe_fields_and_bound_the_list() {
    let call = ScreenCallMeta {
        method: "type_text".into(),
        verb: "secret value".into(),
        subject: Some(ScreenTargetLabel {
            kind: "tab".into(),
            label: "example.com/private".into(),
            bundle_id: Some("secret".into()),
            tab_id: Some("secret/bad".into()),
            icon_hash: None,
            extra: Default::default(),
        }),
        shortcut: Some("secret text".into()),
        outcome: "confirmed".into(),
        error_code: Some("bad error text".into()),
        duration_ms: 9,
    };
    let result = sanitize_screen_run_meta(&ScreenRunMeta {
        calls: Some(vec![call; 40]),
        ..Default::default()
    })
    .unwrap();
    let calls = result.calls.unwrap();
    assert_eq!(calls.len(), 32);
    assert_eq!(calls[0].verb, "type");
    assert!(calls[0].subject.is_none());
    assert!(calls[0].shortcut.is_none());
    assert!(calls[0].error_code.is_none());
    let json = serde_json::to_string(&calls).unwrap();
    assert!(!json.contains("secret"));
    assert!(!json.contains("private"));
}

#[test]
fn sanitize_screen_run_meta_preserves_safe_tab_id_on_tab_targets_only() {
    let meta = ScreenRunMeta {
        targets: Some(vec![
            ScreenTargetLabel {
                kind: "tab".into(),
                label: "naver.com".into(),
                bundle_id: None,
                tab_id: Some("tab-uuid-1".into()),
                icon_hash: Some("a".repeat(64)),
                extra: Default::default(),
            },
            ScreenTargetLabel {
                kind: "tab".into(),
                label: "example.com".into(),
                bundle_id: None,
                tab_id: Some("https://secret.example/token".into()),
                icon_hash: Some("../bad-traversal".into()),
                extra: Default::default(),
            },
            ScreenTargetLabel {
                kind: "app".into(),
                label: "Notes".into(),
                bundle_id: Some("com.apple.Notes".into()),
                tab_id: Some("should-be-stripped".into()),
                icon_hash: Some("A".repeat(64)),
                extra: Default::default(),
            },
        ]),
        ..Default::default()
    };
    let sanitized = sanitize_screen_run_meta(&meta).unwrap();
    let targets = sanitized.targets.unwrap();
    assert_eq!(targets.len(), 3);
    assert_eq!(targets[0].tab_id.as_deref(), Some("tab-uuid-1"));
    assert_eq!(
        targets[0].icon_hash.as_deref(),
        Some("a".repeat(64).as_str())
    );
    assert_eq!(targets[1].tab_id, None);
    assert_eq!(targets[1].icon_hash, None);
    assert_eq!(targets[2].tab_id, None);
    assert_eq!(targets[2].icon_hash, None);
}

#[test]
fn sanitize_screen_run_meta_supports_safe_phone_targets_and_verbs() {
    let meta = ScreenRunMeta {
        targets: Some(vec![
            ScreenTargetLabel {
                kind: "phone".into(),
                label: "GOAT Dev iPhone · Settings".into(),
                bundle_id: Some("com.apple.Preferences".into()),
                tab_id: Some("should-strip".into()),
                icon_hash: None,
                extra: Default::default(),
            },
            ScreenTargetLabel {
                kind: "phone".into(),
                label: "bad/path/device".into(),
                bundle_id: None,
                tab_id: None,
                icon_hash: None,
                extra: Default::default(),
            },
            ScreenTargetLabel {
                kind: "phone".into(),
                label: "x".repeat(41),
                bundle_id: None,
                tab_id: None,
                icon_hash: None,
                extra: Default::default(),
            },
        ]),
        calls: Some(vec![
            ScreenCallMeta {
                method: "phone_tap".into(),
                verb: "ignored".into(),
                subject: Some(ScreenTargetLabel {
                    kind: "phone".into(),
                    label: "GOAT Dev iPhone".into(),
                    bundle_id: None,
                    tab_id: None,
                    icon_hash: None,
                    extra: Default::default(),
                }),
                shortcut: None,
                outcome: "confirmed".into(),
                error_code: None,
                duration_ms: 14,
            },
            ScreenCallMeta {
                method: "phone_open_app".into(),
                verb: "ignored".into(),
                subject: None,
                shortcut: None,
                outcome: "confirmed".into(),
                error_code: None,
                duration_ms: 20,
            },
        ]),
        ..Default::default()
    };
    let sanitized = sanitize_screen_run_meta(&meta).unwrap();
    let targets = sanitized.targets.unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].kind, "phone");
    assert_eq!(targets[0].label, "GOAT Dev iPhone · Settings");
    assert_eq!(
        targets[0].bundle_id.as_deref(),
        Some("com.apple.Preferences")
    );
    assert_eq!(targets[0].tab_id, None);

    let calls = sanitized.calls.unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].verb, "tap");
    assert_eq!(
        calls[0].subject.as_ref().map(|s| s.label.as_str()),
        Some("GOAT Dev iPhone")
    );
    assert_eq!(calls[1].verb, "open app");
}

#[test]
fn a_cells_waiting_time_is_kept_as_a_whole_number_only() {
    let clean = |waited: serde_json::Number| {
        sanitize_screen_run_meta(&ScreenRunMeta {
            waited_ms: Some(waited),
            ..Default::default()
        })
        .and_then(|meta| meta.waited_ms)
    };
    assert_eq!(clean(63_778u64.into()), Some(63_778u64.into()));
    assert_eq!(clean(serde_json::Number::from(-1)), None);
    assert_eq!(clean(serde_json::Number::from_f64(1.5).unwrap()), None);
}
