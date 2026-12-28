use goat2_host_testkit as _;

use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use goat2_contracts::ThreadId;
use goat2_host_secrets::keyring::{
    KEYCHAIN_WAIT_NOTICE_THRESHOLD, KeychainProbeFailure, KeychainWaitNotice, KeychainWaitPhase,
    classify_linux_secret_service_error, classify_macos_status, classify_windows_cred_error,
    run_with_keychain_wait_notice,
};
use goat2_host_secrets::otp_handle::{
    OtpHandle, OtpHandleError, OtpHandleStore, OtpSnapshotPin, OtpUseError,
};
use goat2_host_secrets::state_seal::{
    BrowserCookieRecord, BrowserStatePayload, OriginStorageRecords, StateSealError, StateSealKey,
    open_browser_state, seal_browser_state,
};
use goat2_host_secrets::{LoginDelivery, SecretValue};

#[test]
fn otp_handle_requires_snapshot_pinned_approval_and_blocks_cross_site_reuse_without_leaking_code() {
    let store = OtpHandleStore::new();
    let thread = ThreadId::new("thr-otp-1");
    let canary_code = "849201";
    let origin = "https://signin.example.test";

    let handle = store
        .issue(
            &thread,
            origin,
            SecretValue::new(canary_code),
            Duration::from_secs(300),
        )
        .expect("issue opaque otp handle");

    let token = handle.as_str();
    assert!(token.starts_with("[otp-handle:") && token.ends_with(']'));
    assert!(!token.contains(canary_code));
    assert!(!format!("{handle:?}").contains(canary_code));
    assert!(OtpHandle::parse(token).is_some());

    let pin = OtpSnapshotPin {
        snapshot_id: "snap-42".into(),
        origin: origin.into(),
        tab_id: "tab-1".into(),
        frame_id: None,
        surface_generation: Some(7),
    };

    // Unapproved fill MUST fail closed.
    let unapproved = store.consume_for_fill(&handle, &thread, origin, &pin, |_code| {
        Ok::<_, ()>(LoginDelivery::Complete)
    });
    assert!(matches!(
        unapproved,
        Err(OtpUseError::Handle(OtpHandleError::ApprovalRequired))
    ));

    // Cross-site approval MUST fail closed.
    let evil_pin = OtpSnapshotPin {
        origin: "https://evil.example.test".into(),
        ..pin.clone()
    };
    assert_eq!(
        store.approve(&handle, &thread, &evil_pin).unwrap_err(),
        OtpHandleError::CrossSiteOriginMismatch
    );

    // Valid snapshot-pinned approval succeeds without echoing plaintext OTP.
    let receipt = store
        .approve(&handle, &thread, &pin)
        .expect("approve matching snapshot");
    assert!(receipt.approved);
    assert_eq!(receipt.handle, handle);
    assert_eq!(receipt.snapshot_id, "snap-42");
    assert!(!format!("{receipt:?}").contains(canary_code));

    // Cross-site fill attempt after approval MUST fail closed and never release OTP bytes.
    let mut released_cross_site = false;
    let cross_site = store.consume_for_fill(
        &handle,
        &thread,
        "https://attacker.example.test",
        &pin,
        |_code| {
            released_cross_site = true;
            Ok::<_, ()>(LoginDelivery::Complete)
        },
    );
    assert!(!released_cross_site);
    assert!(matches!(
        cross_site,
        Err(OtpUseError::Handle(OtpHandleError::CrossSiteOriginMismatch))
    ));

    // Wrong snapshot pin MUST fail closed.
    let stale_pin = OtpSnapshotPin {
        snapshot_id: "snap-999".into(),
        ..pin.clone()
    };
    let stale = store.consume_for_fill(&handle, &thread, origin, &stale_pin, |_code| {
        Ok::<_, ()>(LoginDelivery::Complete)
    });
    assert!(matches!(
        stale,
        Err(OtpUseError::Handle(OtpHandleError::SnapshotMismatch))
    ));

    // Pre-typing refusal refunds handle so legitimate fill still works once.
    let pre_refused = store.consume_for_fill(&handle, &thread, origin, &pin, |_code| {
        Ok::<_, ()>(LoginDelivery::None)
    });
    assert_eq!(pre_refused.unwrap(), LoginDelivery::None);

    // Legitimate fill on matching originating origin + snapshot pin delivers code and spends handle.
    let mut delivered = String::new();
    let filled = store
        .consume_for_fill(&handle, &thread, origin, &pin, |code| {
            delivered = code.expose().to_owned();
            Ok::<_, ()>(LoginDelivery::Complete)
        })
        .unwrap();
    assert_eq!(filled, LoginDelivery::Complete);
    assert_eq!(delivered, canary_code);

    // Reuse after spend MUST fail closed.
    let reuse = store.consume_for_fill(&handle, &thread, origin, &pin, |_code| {
        Ok::<_, ()>(LoginDelivery::Complete)
    });
    assert!(matches!(
        reuse,
        Err(OtpUseError::Handle(OtpHandleError::HandleUnavailable))
    ));
}

#[test]
fn keychain_probe_classifies_biometric_and_locked_distinct_from_missing() {
    // macOS Security.framework OSStatus codes
    assert_eq!(
        classify_macos_status(-25300),
        KeychainProbeFailure::CredentialMissing
    );
    assert_eq!(
        classify_macos_status(-25308),
        KeychainProbeFailure::KeychainLocked
    );
    assert_eq!(
        classify_macos_status(-25291),
        KeychainProbeFailure::KeychainLocked
    );
    assert_eq!(
        classify_macos_status(-25293),
        KeychainProbeFailure::BiometricAuthRequired
    );
    assert_eq!(
        classify_macos_status(-128),
        KeychainProbeFailure::BiometricAuthRequired
    );
    assert_eq!(
        classify_macos_status(-25260),
        KeychainProbeFailure::BiometricAuthRequired
    );

    // Linux Secret Service & Windows Credential Manager classification
    assert_eq!(
        classify_linux_secret_service_error(true, false),
        KeychainProbeFailure::KeychainLocked
    );
    assert_eq!(
        classify_linux_secret_service_error(false, true),
        KeychainProbeFailure::BiometricAuthRequired
    );
    assert_eq!(
        classify_windows_cred_error(1168),
        KeychainProbeFailure::CredentialMissing
    );
    assert_eq!(
        classify_windows_cred_error(1223),
        KeychainProbeFailure::BiometricAuthRequired
    );
    assert_eq!(
        classify_windows_cred_error(5),
        KeychainProbeFailure::KeychainLocked
    );
}

#[test]
fn keychain_wait_notice_threshold_is_1500ms_and_emits_waiting_then_auto_clears() {
    assert_eq!(KEYCHAIN_WAIT_NOTICE_THRESHOLD, Duration::from_millis(1500));

    // Fast lookup emits zero wait notices.
    let fast_events: Arc<Mutex<Vec<KeychainWaitNotice>>> = Arc::default();
    let fast_sink = fast_events.clone();
    let fast_val = run_with_keychain_wait_notice(
        "probe-fast",
        Duration::from_millis(1500),
        Duration::from_secs(5),
        move |ev| fast_sink.lock().unwrap().push(ev),
        || Ok::<_, KeychainProbeFailure>(42u32),
    )
    .unwrap();
    assert_eq!(fast_val, 42);
    assert!(fast_events.lock().unwrap().is_empty());

    // Slow lookup exceeding threshold emits Waiting while still blocked, then auto-clears on resolve.
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let (waiting_tx, waiting_rx) = mpsc::channel::<()>();
    let slow_events: Arc<Mutex<Vec<KeychainWaitNotice>>> = Arc::default();
    let slow_sink = slow_events.clone();

    let join = std::thread::spawn(move || {
        run_with_keychain_wait_notice(
            "probe-slow",
            Duration::from_millis(15),
            Duration::from_secs(5),
            move |ev| {
                let waiting = ev.phase == KeychainWaitPhase::Waiting;
                slow_sink.lock().unwrap().push(ev);
                // Told only once the event is recorded, because the receiver counts the events.
                if waiting {
                    let _ = waiting_tx.send(());
                }
            },
            move || {
                release_rx.recv().expect("released after waiting notice");
                Ok::<_, KeychainProbeFailure>(7u32)
            },
        )
    });

    // Wait for Waiting notice BEFORE releasing the blocked OS call.
    waiting_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("must emit non-blocking Waiting notice while OS call is blocked");
    assert_eq!(
        slow_events.lock().unwrap().len(),
        1,
        "only Waiting should be emitted before resolve"
    );

    release_tx.send(()).unwrap();
    assert_eq!(join.join().unwrap().unwrap(), 7);

    let events = slow_events.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].phase, KeychainWaitPhase::Waiting);
    assert_eq!(events[1].phase, KeychainWaitPhase::Cleared);
    assert_eq!(events[0].operation_id, events[1].operation_id);
}

#[test]
fn aead_browser_state_seal_hides_plaintext_and_rejects_tamper_or_scope_change() {
    let key = StateSealKey::generate().expect("generate key");
    let cookie_canary = "SID_CANARY_SECRET_TOKEN_987654";
    let storage_canary = "LS_CANARY_BEARER_JWT_112233";
    let payload = BrowserStatePayload {
        cookies: vec![BrowserCookieRecord {
            name: "sid".into(),
            value: cookie_canary.into(),
            domain: "app.example.test".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            same_site: Some("Lax".into()),
            expires: None,
        }],
        storage: vec![OriginStorageRecords {
            origin: "https://app.example.test".into(),
            local_storage: vec![("auth_token".into(), storage_canary.into())],
            session_storage: vec![("step".into(), "mfa".into())],
        }],
    };
    let origins = vec!["https://app.example.test".to_owned()];

    let envelope = seal_browser_state(&key, "sess-1", &origins, &payload).expect("seal state");
    let wire = serde_json::to_string(&envelope).unwrap();
    assert!(!wire.contains(cookie_canary));
    assert!(!wire.contains(storage_canary));
    assert!(!format!("{envelope:?}").contains(cookie_canary));
    assert!(!format!("{payload:?}").contains(cookie_canary));

    let opened = open_browser_state(&key, "sess-1", &origins, &envelope).expect("open state");
    assert_eq!(opened.cookies[0].value, cookie_canary);
    assert_eq!(opened.storage[0].local_storage[0].1, storage_canary);

    // Wrong session binding fails closed.
    assert_eq!(
        open_browser_state(&key, "sess-other", &origins, &envelope).unwrap_err(),
        StateSealError::DecryptionFailed
    );
    // Wrong origin scope binding fails closed.
    assert_eq!(
        open_browser_state(
            &key,
            "sess-1",
            &["https://evil.example.test".to_owned()],
            &envelope
        )
        .unwrap_err(),
        StateSealError::DecryptionFailed
    );
    // Tampered ciphertext fails closed.
    let mut tampered = envelope.clone();
    tampered.ciphertext_b64.push('A');
    assert_eq!(
        open_browser_state(&key, "sess-1", &origins, &tampered).unwrap_err(),
        StateSealError::DecryptionFailed
    );
}

#[tokio::test]
async fn secret_requests_code_answer_mints_opaque_otp_handle_without_exposing_plaintext() {
    use goat2_contracts::{
        RequestId, SecretRequest, SecretRequestAnswer, SecretRequestAnswerInput, SecretRequestKind,
        SecretRequestStatus,
    };
    use goat2_host_secrets::{
        FileSecretStore, LedgerError, LedgerRequest, SecretRequestLedger, SecretRequests,
        system_clock,
    };

    struct TestLedger(Mutex<SecretRequest>);

    #[async_trait::async_trait]
    impl SecretRequestLedger for TestLedger {
        async fn load(
            &self,
            _thread_id: &ThreadId,
            _request_id: &RequestId,
        ) -> Result<Option<LedgerRequest>, LedgerError> {
            Ok(Some(LedgerRequest {
                request: self.0.lock().unwrap().clone(),
                asker_active: true,
            }))
        }
        async fn scope(&self, _thread_id: &ThreadId) -> Result<String, LedgerError> {
            Ok("proj-otp".into())
        }
        async fn record(
            &self,
            _thread_id: &ThreadId,
            request: &SecretRequest,
        ) -> Result<(), LedgerError> {
            *self.0.lock().unwrap() = request.clone();
            Ok(())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(FileSecretStore::open(dir.path()).unwrap());
    let thread = ThreadId::new("thr-code-answer");
    let req_id = RequestId::from("req-code-1");
    let origin = "https://auth.example.test";
    let ledger = Arc::new(TestLedger(Mutex::new(SecretRequest {
        request_id: req_id.clone(),
        kind: SecretRequestKind::Code,
        label: "MFA Code".into(),
        reason: "sign in".into(),
        placeholder: None,
        delivery: None,
        status: SecretRequestStatus::Pending,
        site_origin: Some(origin.into()),
        requested_by: thread.clone(),
        device: None,
    })));
    let service = SecretRequests::new(store, ledger, None, system_clock()).unwrap();
    let otp_canary = "492017";
    service
        .answer(SecretRequestAnswerInput {
            thread_id: thread.clone(),
            request_id: req_id.clone(),
            answer: SecretRequestAnswer::Save {
                secret: otp_canary.into(),
            },
        })
        .await
        .expect("answer code request");

    let handle = service
        .saved_otp_handle(&thread, &req_id)
        .expect("code answer must mint an opaque [otp-handle:<id>]");
    assert!(handle.as_str().starts_with("[otp-handle:"));
    assert!(!handle.as_str().contains(otp_canary));

    let pin = OtpSnapshotPin {
        snapshot_id: "snap-code-1".into(),
        origin: origin.into(),
        tab_id: "tab-1".into(),
        frame_id: None,
        surface_generation: Some(1),
    };
    let receipt = service
        .approve_otp_handle(&handle, &thread, &pin)
        .expect("approve minted handle");
    assert!(receipt.approved);
    assert!(!format!("{receipt:?}").contains(otp_canary));

    let mut delivered = String::new();
    service
        .otp_handles()
        .consume_for_fill(&handle, &thread, origin, &pin, |code| {
            delivered = code.expose().to_owned();
            Ok::<_, ()>(LoginDelivery::Complete)
        })
        .expect("consume approved handle");
    assert_eq!(delivered, otp_canary);
}
