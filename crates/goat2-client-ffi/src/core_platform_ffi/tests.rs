use super::{
    DeepLinkRouterHandle, DiagnosticsCollectorHandle, FfiAgentVisibilityScope,
    FfiBlockedLinkReason, FfiCorePlatformError, FfiDeepLinkTarget, FfiDiagnosticField,
    FfiDiagnosticSeverity, FfiDispatchOutcome, FfiNotificationPrivacyMode, FfiThemePreference,
    PreferencesStoreHandle, parse_deep_link_url, redact_diagnostic_text,
};

#[test]
fn deep_link_handle_buffers_cold_start_and_blocks_unsafe_urls() {
    let parsed = parse_deep_link_url("goat2-native://threads/env-1/thr-5".into()).expect("parse");
    assert_eq!(
        parsed.target,
        FfiDeepLinkTarget::Thread {
            environment_id: "env-1".into(),
            thread_id: "thr-5".into(),
            message_id: None,
        }
    );

    let err = parse_deep_link_url("goat2://approve?code=secret".into()).expect_err("blocked");
    assert!(matches!(
        err,
        FfiCorePlatformError::LinkBlocked {
            reason: FfiBlockedLinkReason::ExternalApprovalForbidden,
            ..
        }
    ));

    let router = DeepLinkRouterHandle::new();
    assert!(!router.is_ready().expect("ready"));
    assert_eq!(
        router
            .submit_url("goat2://settings/privacy".into(), 100)
            .expect("buffer"),
        FfiDispatchOutcome::Buffered { pending_count: 1 }
    );
    // P2-1: Foreign-constructed push tap with unsafe relay hint is rejected at the FFI boundary.
    assert!(matches!(
        router.submit_push_tap(
            FfiDeepLinkTarget::Pairing {
                invite_code: Some("abc".into()),
                relay_hint: Some("javascript:CANARY".into()),
            },
            101,
        ),
        Err(FfiCorePlatformError::LinkBlocked {
            reason: FfiBlockedLinkReason::DangerousScheme,
            ..
        })
    ));
    let drained = router.mark_ready().expect("mark_ready");
    assert_eq!(drained.len(), 1);
    assert!(router.is_ready().expect("ready now"));
}

#[test]
fn preferences_handle_defaults_and_atomic_json_patch() {
    let store = PreferencesStoreHandle::new();
    let defaults = store.snapshot().expect("snapshot");
    assert_eq!(defaults.theme, FfiThemePreference::System);
    assert_eq!(
        defaults.agent_visibility,
        FfiAgentVisibilityScope::OwnedAgentsOnly
    );
    assert_eq!(
        defaults.notification_privacy,
        FfiNotificationPrivacyMode::SafeGeneric
    );

    let updated = store
        .apply_patch_json(r#"{"theme":"dark","compactDensity":true}"#.into())
        .expect("patch");
    assert_eq!(updated.theme, FfiThemePreference::Dark);
    assert!(updated.compact_density);
    assert_eq!(store.revision().expect("rev"), 1);

    let err = store
        .apply_patch_json(r#"{"Bearer CANARY":1}"#.into())
        .expect_err("unknown key");
    assert!(matches!(
        err,
        FfiCorePlatformError::InvalidPreference { .. }
    ));
    assert!(!err.to_string().contains("CANARY"));

    // P2-5: duplicate / conflicting privacy keys fail closed without changing privacy mode.
    assert!(matches!(
        store.apply_patch_json(
            r#"{"notificationPrivacy":"safe_generic","notification_privacy":"full_preview"}"#
                .into()
        ),
        Err(FfiCorePlatformError::InvalidPreference { .. })
    ));
    assert_eq!(
        store.snapshot().expect("snap").notification_privacy,
        FfiNotificationPrivacyMode::SafeGeneric
    );

    let json = store.to_json().expect("to_json");
    let restored = PreferencesStoreHandle::from_json(json).expect("from_json");
    assert_eq!(restored.snapshot().expect("snap"), updated);
}

#[test]
fn diagnostics_handle_redacts_secrets_in_entries_and_support_bundle() {
    let secret = "Bearer\tTOP_SECRET_FFI_TOKEN_8899";
    assert!(!redact_diagnostic_text(secret.into()).contains("TOP_SECRET_FFI_TOKEN_8899"));

    let diag = DiagnosticsCollectorHandle::with_capacity(4);
    let long_key = format!("{}Token", "a".repeat(64));
    let entry = diag
        .record(
            500,
            FfiDiagnosticSeverity::Error,
            "auth".into(),
            format!(
                "token refresh failed: Authorization: {secret} {{\"password\":\n\"PW_CANARY\"}}"
            ),
            vec![
                FfiDiagnosticField {
                    key: "cookie".into(),
                    value: "sid=COOKIE_SECRET_VALUE".into(),
                },
                FfiDiagnosticField {
                    key: long_key,
                    value: "LONG_KEY_CANARY".into(),
                },
            ],
        )
        .expect("record");
    assert!(!entry.message.contains("TOP_SECRET_FFI_TOKEN_8899"));
    assert!(!entry.message.contains("PW_CANARY"));
    assert!(entry.fields.iter().all(|f| f.value == "[REDACTED]"));

    let bundle = diag
        .export_support_bundle_json("2.5.0".into(), "android".into(), 600)
        .expect("export");
    assert!(!bundle.contains("TOP_SECRET_FFI_TOKEN_8899"));
    assert!(!bundle.contains("COOKIE_SECRET_VALUE"));
    assert!(!bundle.contains("LONG_KEY_CANARY"));
    assert!(!bundle.contains("PW_CANARY"));
    assert!(!bundle.contains("[REDACTED]]"));
    assert!(bundle.contains("\"redacted\":true"));
}
