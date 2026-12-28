use std::collections::BTreeSet;
use std::time::Duration;

use goat2_host_screen::direct_cdp::origin_grants::{
    ORIGIN_GRANT_REVOKED_CODE, OriginGrantError, OriginGrantTable,
};
use goat2_host_screen::direct_cdp::state_handoff::{
    StateHandoffConsent, StateHandoffConsentRegistry, StateHandoffError, StateHandoffOp,
    StateHandoffReceipt, filter_cookies_for_consented_origins,
    filter_storage_for_consented_origins,
};
use goat2_host_screen::screen::auth_diagnostics::{
    AuthRetryPolicy, LocatorError, SubmissionDiagnosticsBuilder, SubmissionMode, SubmissionPhase,
    SubmissionRejectionReason,
};
use goat2_host_secrets::state_seal::{BrowserCookieRecord, OriginStorageRecords};

#[test]
fn locator_error_and_submission_diagnostics_match_wire_schema_and_retry_bounds() {
    let not_vis = serde_json::to_value(LocatorError::NotUserVisible {
        field_id: "pw-1".into(),
    })
    .unwrap();
    assert_eq!(
        not_vis,
        serde_json::json!({"field_id": "pw-1", "reason": "not_user_visible"})
    );

    for (err, expected_reason) in [
        (LocatorError::ElementNotFound, "element_not_found"),
        (LocatorError::UnsupportedFrame, "unsupported_frame"),
        (LocatorError::FieldTypeMismatch, "field_type_mismatch"),
        (LocatorError::FieldInvalid, "field_invalid"),
        (LocatorError::FieldNotEditable, "field_not_editable"),
        (LocatorError::SubmitInvalid, "submit_invalid"),
    ] {
        assert_eq!(
            serde_json::to_value(err).unwrap(),
            serde_json::json!({"reason": expected_reason})
        );
    }

    let mut builder = SubmissionDiagnosticsBuilder::new("req-1", SubmissionMode::Ordinary);
    builder.record_ok(SubmissionPhase::Prompt);
    builder.record_ok(SubmissionPhase::Settled);
    builder.record_retry(SubmissionPhase::Filling, LocatorError::ElementNotFound);
    builder.record_rejection(
        SubmissionPhase::BeforeSubmit,
        SubmissionRejectionReason::PausedIframe,
        None,
    );
    builder.record_rejection(
        SubmissionPhase::Submitting,
        SubmissionRejectionReason::ChildFrameOrigin,
        Some(LocatorError::SubmitInvalid),
    );
    let diag = builder.build();
    assert_eq!(diag.schema_version, 1);
    assert_eq!(diag.request_id, "req-1");
    assert_eq!(diag.submission_mode, SubmissionMode::Ordinary);
    assert_eq!(diag.attempt_events.len(), 5);
    assert_eq!(
        diag.first_rejection,
        Some(SubmissionRejectionReason::PausedIframe)
    );
    assert_eq!(
        diag.terminal_rejection,
        Some(SubmissionRejectionReason::ChildFrameOrigin)
    );

    let mut policy = AuthRetryPolicy::new();
    assert!(policy.allow_retry_for_locator_error(&LocatorError::ElementNotFound));
    policy.record_retry();
    assert!(
        !policy.allow_retry_for_locator_error(&LocatorError::ElementNotFound),
        "at most 1 automatic retry allowed"
    );

    let mut released = AuthRetryPolicy::new();
    released.mark_credential_released();
    assert!(!released.allow_retry_for_locator_error(&LocatorError::FieldInvalid));

    let mut submitted = AuthRetryPolicy::new();
    submitted.mark_submit_started();
    assert!(!submitted.allow_retry_for_locator_error(&LocatorError::SubmitInvalid));

    let mut origin_shifted = AuthRetryPolicy::new();
    origin_shifted.mark_origin_changed();
    assert!(!origin_shifted.allow_retry_for_locator_error(&LocatorError::ElementNotFound));
}

#[tokio::test]
async fn origin_grant_table_revokes_live_and_aborts_in_flight_reads_without_restart() {
    let table = OriginGrantTable::new();
    table
        .grant_origin("sess-1", "https://app.example.test")
        .unwrap();
    table
        .grant_origin("sess-1", "https://docs.example.test")
        .unwrap();

    assert!(
        table
            .check_origin("sess-1", "https://app.example.test/dashboard")
            .is_ok()
    );
    assert!(
        table
            .check_origin("sess-1", "https://docs.example.test/guide")
            .is_ok()
    );
    assert_eq!(
        table
            .check_origin("sess-1", "https://ungranted.example.test/")
            .unwrap_err(),
        OriginGrantError::Revoked {
            origin: "https://ungranted.example.test".into()
        }
    );

    let mut watcher = table.watch_origin("sess-1", "https://app.example.test");
    let unaffected = table.watch_origin("sess-1", "https://docs.example.test");

    // Simulate in-flight read racing against live revocation.
    let abort_task = tokio::spawn(async move {
        watcher.wait_revoked().await;
        ORIGIN_GRANT_REVOKED_CODE
    });

    assert_eq!(
        table.revoke_origin("sess-1", "https://app.example.test"),
        Ok(true)
    );

    let code = tokio::time::timeout(Duration::from_secs(2), abort_task)
        .await
        .expect("in-flight read must abort immediately on revoke")
        .unwrap();
    assert_eq!(code, "origin_grant_revoked");

    // Subsequent calls on revoked origin fail immediately; sibling origin stays alive!
    assert_eq!(
        table
            .check_origin("sess-1", "https://app.example.test/api")
            .unwrap_err()
            .wire_code(),
        "origin_grant_revoked"
    );
    assert!(
        table
            .check_origin("sess-1", "https://docs.example.test/guide")
            .is_ok()
    );
    assert!(
        !unaffected.is_revoked(),
        "unrelated origin must remain granted without Chrome restart"
    );

    // P2-1 regression: revoking and then regranting an idle origin with 0 active readers
    // must NOT leave the retained watch channel stuck at `true` (revoked).
    let idle_table = OriginGrantTable::new();
    idle_table
        .revoke_origin("sess-idle", "https://regrant.example.test")
        .unwrap();
    idle_table
        .grant_origin("sess-idle", "https://regrant.example.test")
        .unwrap();
    let fresh_watcher = idle_table.watch_origin("sess-idle", "https://regrant.example.test");
    assert!(
        !fresh_watcher.is_revoked(),
        "regranted idle origin must yield a live (non-revoked) watcher"
    );
}

#[test]
fn state_handoff_filters_strictly_to_consented_origins_and_formats_deterministic_receipt() {
    let consent = StateHandoffConsent {
        consent_id: "cons-1".into(),
        thread_id: "thr-1".into(),
        op: StateHandoffOp::Export,
        allowed_origins: BTreeSet::from(["https://app.example.test".to_owned()]),
        include_cookies: true,
        include_storage: true,
        expires_at_ms: 200_000,
    };
    assert!(consent.validate_at(100_000).is_ok());
    assert!(consent.validate_at(250_000).is_err());

    // P1-1 regression: consent registry rejects unregistered/forged IDs, wrong thread, wrong op, and revoked IDs.
    let registry = StateHandoffConsentRegistry::new();
    assert_eq!(
        registry
            .verify("forged-id", "thr-1", StateHandoffOp::Export, 100_000)
            .unwrap_err(),
        StateHandoffError::ConsentRequired
    );
    registry.register(consent.clone(), 100_000).unwrap();
    assert!(
        registry
            .verify("cons-1", "thr-1", StateHandoffOp::Export, 100_000)
            .is_ok()
    );
    assert_eq!(
        registry
            .verify("cons-1", "thr-other", StateHandoffOp::Export, 100_000)
            .unwrap_err(),
        StateHandoffError::ConsentRequired
    );
    assert_eq!(
        registry
            .verify("cons-1", "thr-1", StateHandoffOp::Import, 100_000)
            .unwrap_err(),
        StateHandoffError::ConsentRequired
    );
    assert!(registry.revoke("cons-1"));
    assert_eq!(
        registry
            .verify("cons-1", "thr-1", StateHandoffOp::Export, 100_000)
            .unwrap_err(),
        StateHandoffError::ConsentRequired
    );

    let cookies = vec![
        BrowserCookieRecord {
            name: "sid".into(),
            value: "CANARY-CONSENTED".into(),
            domain: "app.example.test".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            same_site: Some("Lax".into()),
            expires: None,
        },
        BrowserCookieRecord {
            name: "other".into(),
            value: "CANARY-UNCONSENTED".into(),
            domain: "bank.example.test".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            same_site: Some("Strict".into()),
            expires: None,
        },
    ];
    let kept_cookies = filter_cookies_for_consented_origins(&cookies, &consent.allowed_origins);
    assert_eq!(kept_cookies.len(), 1);
    assert_eq!(kept_cookies[0].domain, "app.example.test");

    let storage = vec![
        OriginStorageRecords {
            origin: "https://app.example.test".into(),
            local_storage: vec![("k".into(), "v".into())],
            session_storage: vec![],
        },
        OriginStorageRecords {
            origin: "https://bank.example.test".into(),
            local_storage: vec![("pin".into(), "9999".into())],
            session_storage: vec![],
        },
    ];
    let kept_storage = filter_storage_for_consented_origins(&storage, &consent.allowed_origins);
    assert_eq!(kept_storage.len(), 1);
    assert_eq!(kept_storage[0].origin, "https://app.example.test");

    let receipt = StateHandoffReceipt {
        ok: true,
        applied_cookies: 1,
        deleted_cookies: 2,
        applied_storage: 3,
        navigated_url: Some("https://app.example.test/home".into()),
    };
    let wire = serde_json::to_value(&receipt).unwrap();
    assert_eq!(
        wire,
        serde_json::json!({
            "ok": true,
            "appliedCookies": 1,
            "deletedCookies": 2,
            "appliedStorage": 3,
            "navigatedUrl": "https://app.example.test/home"
        })
    );
}
