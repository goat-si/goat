use super::{
    DeepLinkRouterHandle, DiagnosticsCollectorHandle, FfiAgentVisibilityScope, FfiAppLinkScheme,
    FfiApprovalQrScan, FfiApprovalQrTarget, FfiApprovalTranscriptError, FfiBlockedLinkReason,
    FfiCorePlatformError, FfiDeepLinkPrompt, FfiDeepLinkTarget, FfiDiagnosticField,
    FfiDiagnosticSeverity, FfiDispatchOutcome, FfiMeshJoinApproveV1, FfiNotificationPrivacyMode,
    FfiRefusedPromptReason, FfiTempWebGrantV1, FfiThemePreference, PreferencesStoreHandle,
    approval_mesh_join_approve_v1_transcript, approval_phone_bind_pair_v1_transcript,
    approval_phone_bind_session_v1_transcript, approval_temp_web_grant_v1_transcript,
    classify_approval_qr_payload, parse_deep_link_url, redact_diagnostic_text,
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

#[test]
fn deep_link_ffi_carries_new_schemes_and_the_thread_prompt() {
    let parsed = parse_deep_link_url("goat2-preview://threads/env-1/thr-5?prompt=a%0Ab".into())
        .expect("preview thread link");
    assert_eq!(parsed.scheme, FfiAppLinkScheme::Goat2Preview);
    let text = Some(FfiDeepLinkPrompt::Text {
        text: "a\nb".into(),
        hidden_characters: 0,
    });
    assert_eq!(parsed.prompt, text);

    let router = DeepLinkRouterHandle::new();
    router
        .submit_url("goat2-dev://threads/env-1/thr-5?prompt=a%0Ab".into(), 1)
        .expect("buffered");
    let pending = router.mark_ready().expect("ready");
    assert_eq!(pending[0].scheme, Some(FfiAppLinkScheme::Goat2Dev));
    assert_eq!(pending[0].prompt, text);

    let refused = parse_deep_link_url("goat2://threads/env-1/thr-5?prompt=%E2%80%8B".into())
        .expect("the thread still opens");
    assert_eq!(
        refused.prompt,
        Some(FfiDeepLinkPrompt::Refused {
            reason: FfiRefusedPromptReason::OnlyHiddenCharacters
        })
    );
}

fn seq32(start: u8) -> Vec<u8> {
    (0..32).map(|i| start.wrapping_add(i)).collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The hashes pinned in `packages/shared/src/qrApproval.test.ts` and `crates/goat2-host-mesh/src/qr_crypto.rs`.
#[test]
fn approval_transcripts_match_the_cross_language_golden_hashes() {
    let pair = approval_phone_bind_pair_v1_transcript(seq32(0x01), seq32(0x21), seq32(0x41))
        .expect("pair");
    assert_eq!(
        sha256_hex(&pair),
        "01c13c8cb542fab4b7ee4b5a13c1f326df29d02077bb508c62c082c4ca7f44e3"
    );

    let session = approval_phone_bind_session_v1_transcript(
        "mesh-golden-1".into(),
        "phone-golden-1".into(),
        7,
        seq32(0x01),
        seq32(0x41),
    )
    .expect("session");
    assert_eq!(
        sha256_hex(&session),
        "a7c5e0a30d675c6aed92eb193c8922192393ee866a3204bf6ab0719e3350744c"
    );

    let mesh = approval_mesh_join_approve_v1_transcript(FfiMeshJoinApproveV1 {
        mesh_id: "mesh-golden-1".into(),
        account_id: "acct-golden-1".into(),
        approver_node_id: "node-approver-1".into(),
        request_id: "req_0123456789abcdef01".into(),
        join_challenge: "abcdefghijklmnopqrstuv".into(),
        qr_expires_at_ms: 1_765_497_690_000,
        new_device_sign_pub: seq32(0x11),
        new_device_noise_pub: seq32(0x31),
        host_fingerprint: "fp-sha256-deadbeef".into(),
        verify_code: "482913".into(),
        approver_phone_id: "phone-golden-1".into(),
        approver_sign_pub: seq32(0x51),
        approved_at_ms: 1_765_497_642_123,
    })
    .expect("mesh");
    assert_eq!(
        sha256_hex(&mesh),
        "28bab026022fde730ce008f1131dc13ab9450bd0ec2aaf77ed48b5b3978bbf02"
    );

    let grant = FfiTempWebGrantV1 {
        account_id: "acct-golden-1".into(),
        mesh_id: "mesh-golden-1".into(),
        target_node_id: "node-target-1".into(),
        grant_id: "grant-golden-1".into(),
        session_id: "sess_0123456789abcdef0".into(),
        nonce: "0123456789abcdefghijkl".into(),
        origin: "https://app.trygoat.ai".into(),
        web_sign_pub: seq32(0x71),
        web_noise_pub: seq32(0x91),
        issued_at_ms: 1_765_497_600_000,
        expires_at_ms: 1_765_504_800_000,
        idle_timeout_ms: 1_800_000,
        approver_phone_id: "phone-golden-1".into(),
        approver_sign_pub: seq32(0xb1),
    };
    assert_eq!(
        sha256_hex(&approval_temp_web_grant_v1_transcript(grant.clone()).expect("web")),
        "d8dfa2a87b5b76725ade89cb2cb23e9dea5c538f57c97313b8361d8626e66c69"
    );

    let short_key = FfiTempWebGrantV1 {
        web_noise_pub: vec![0; 31],
        ..grant
    };
    assert_eq!(
        approval_temp_web_grant_v1_transcript(short_key),
        Err(FfiApprovalTranscriptError::KeyLength {
            field: "web_noise_pub".into(),
            actual: 31
        })
    );
}

/// QR strings and time of Android's `Wave12GQrApprovalProtocolTest.kt`.
#[test]
fn approval_qr_ffi_classifies_scans_the_deep_link_parser_blocks() {
    let mesh = "goat2-approve:mesh/v1?c=abcdefghijklmnopqrstuv&p=10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c&m=mesh_1&a=node_a&r=req_1234567890ab&e=1765497690";
    let web = "goat2-approve:web/v1?s=sess_1234567890&n=abcdefghijklmnopqrstuv&p=10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c&o=https%3A%2F%2Fapp.trygoat.ai&e=1765497670";
    let now_ms = 1_765_497_610_000;

    let FfiApprovalQrScan::MeshJoin { payload } = classify_approval_qr_payload(mesh.into(), now_ms)
    else {
        panic!("mesh join");
    };
    assert_eq!(payload.approver_node_id, "node_a");
    assert_eq!(payload.request_id, "req_1234567890ab");
    let FfiApprovalQrScan::TempWeb { payload } = classify_approval_qr_payload(web.into(), now_ms)
    else {
        panic!("temporary web");
    };
    assert_eq!(payload.origin, "https://app.trygoat.ai");

    assert_eq!(
        classify_approval_qr_payload(web.into(), 1_765_497_670_000),
        FfiApprovalQrScan::Expired {
            target: FfiApprovalQrTarget::TempWeb,
            exp_sec: 1_765_497_670,
            reason: "Temporary web QR code has expired".into(),
        }
    );
    assert_eq!(
        classify_approval_qr_payload("goat2://pair?pen=abc".into(), now_ms),
        FfiApprovalQrScan::NotApprovalQr
    );
    for raw in [mesh, web] {
        assert!(matches!(
            parse_deep_link_url(raw.into()),
            Err(FfiCorePlatformError::LinkBlocked {
                reason: FfiBlockedLinkReason::ExternalApprovalForbidden,
                ..
            })
        ));
    }
}
