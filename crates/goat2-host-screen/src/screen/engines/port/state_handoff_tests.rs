use super::super::*;
use crate::direct_cdp::state_handoff::{
    StateHandoffConsentRegistry, StateHandoffOp, StateHandoffReceipt, open_consented_state,
    seal_consented_state,
};
use crate::screen::engines::chrome_authorizer::{NoConsent, TestChromeAuthorizer};
use crate::screen::state_handoff::BrowserStateImportSource;
use goat2_contracts::screen_relay::{
    ScreenRelayTabId, ScreenRelayThreadKey, ScreenRelayValue, ScreenTabOutcome, ScreenTabRef,
    ScreenTabRequest,
};
use goat2_contracts::{BrowserEngine, EngineDiagnosis, EngineDiagnosisState, ThreadId};
use goat2_host_secrets::state_seal::{
    BrowserCookieRecord, BrowserStatePayload, SealedBrowserStateEnvelope, StateSealKey,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const THREAD: &str = "thr_a";

fn key(thread: &str) -> String {
    format!("goat2-local:{thread}")
}

fn thread() -> ThreadId {
    ThreadId::new(THREAD)
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn opened(thread_key: &str, id: &str) -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: Some(ScreenTabRef {
            thread_id: ThreadId::new(thread_key),
            tab_id: ScreenRelayTabId::new(id).unwrap(),
            generation: 1,
        }),
        value: ScreenRelayValue::new(serde_json::json!({"url": "x"})),
        truncated: false,
        receipt: None,
    })
}

fn ok() -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: None,
        value: None,
        truncated: false,
        receipt: None,
    })
}

fn is_ok(sent: &TabSend) -> bool {
    matches!(sent, TabSend::Answered(ScreenTabOutcome::Ok { .. }))
}

fn claim(engine: BrowserEngine, id: &str) -> ScreenTabRequest {
    ScreenTabRequest::ClaimExternalTab {
        engine,
        profile: None,
        tab_id: ScreenRelayTabId::new(id).unwrap(),
        expected_origin: None,
        expected_url: None,
        mention_id: None,
    }
}

/// State handoff must re-run live Chrome authorization (refusing once authorizer revokes),
/// support cross-engine AEAD re-sealing between distinct keys, and evict handles on consent revoke.
#[tokio::test]
async fn state_handoff_enforces_live_chrome_auth_cross_engine_reseal_and_revoke() {
    struct SealedExternal {
        engine: BrowserEngine,
        consents: StateHandoffConsentRegistry,
        seal_key: Arc<StateSealKey>,
        export_calls: AtomicUsize,
        import_calls: AtomicUsize,
    }

    #[async_trait]
    impl ExternalTabEngine for SealedExternal {
        fn engine(&self) -> BrowserEngine {
            self.engine.clone()
        }
        async fn diagnose(&self) -> EngineDiagnosis {
            EngineDiagnosis {
                device: "mac".into(),
                engine: self.engine.clone(),
                next_step: None,
                state: EngineDiagnosisState::Ready,
                checked_at: "2026-12-09T00:00:00Z".into(),
            }
        }
        async fn send(
            &self,
            thread_key: &ScreenRelayThreadKey,
            request: ScreenTabRequest,
            _: Instant,
        ) -> TabSend {
            match request {
                ScreenTabRequest::ClaimExternalTab { tab_id, .. } => {
                    opened(thread_key.as_str(), tab_id.as_str())
                }
                _ => ok(),
            }
        }
        fn state_consents(&self) -> Option<&StateHandoffConsentRegistry> {
            Some(&self.consents)
        }
        fn state_seal_key(&self) -> Option<Arc<StateSealKey>> {
            Some(self.seal_key.clone())
        }
        async fn export_browser_state(
            &self,
            thread_key: &ScreenRelayThreadKey,
            _tab_ref: ScreenTabRef,
            consent_id: &str,
            _deadline: Instant,
        ) -> TabSend {
            self.export_calls.fetch_add(1, Ordering::SeqCst);
            let now_ms = chrono::Utc::now().timestamp_millis();
            let (consent, _) = self
                .consents
                .verify(
                    consent_id,
                    thread_key.as_str(),
                    StateHandoffOp::Export,
                    now_ms,
                )
                .expect("consent registered on external");
            let payload = BrowserStatePayload {
                cookies: vec![BrowserCookieRecord {
                    name: "sid".into(),
                    value: "CHROME_SECRET_CANARY".into(),
                    domain: "app.example.test".into(),
                    path: "/".into(),
                    secure: true,
                    http_only: true,
                    same_site: Some("Lax".into()),
                    expires: None,
                }],
                storage: vec![],
            };
            let receipt = seal_consented_state(
                &self.seal_key,
                thread_key.as_str(),
                &consent,
                now_ms,
                &payload,
            )
            .expect("seal");
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: ScreenRelayValue::new(serde_json::to_value(receipt).unwrap()),
                truncated: false,
                receipt: None,
            })
        }
        async fn import_browser_state(
            &self,
            _thread_key: &ScreenRelayThreadKey,
            _tab_ref: ScreenTabRef,
            _consent_id: &str,
            _sealed_state: SealedBrowserStateEnvelope,
            _navigate_url: Option<&str>,
            _deadline: Instant,
        ) -> TabSend {
            self.import_calls.fetch_add(1, Ordering::SeqCst);
            ok()
        }
    }

    struct SealedBuiltin {
        consents: StateHandoffConsentRegistry,
        seal_key: Arc<StateSealKey>,
        imported: Mutex<Option<BrowserStatePayload>>,
    }

    #[async_trait]
    impl TabPort for SealedBuiltin {
        fn thread_key(&self, thread: &ThreadId) -> Option<ScreenRelayThreadKey> {
            ScreenRelayThreadKey::new(key(thread.as_str()))
        }
        async fn send(&self, _: &ThreadId, _: ScreenTabRequest, _: Instant) -> TabSend {
            ok()
        }
        fn state_consents(&self) -> Option<&StateHandoffConsentRegistry> {
            Some(&self.consents)
        }
        fn state_seal_key(&self) -> Option<Arc<StateSealKey>> {
            Some(self.seal_key.clone())
        }
        async fn import_browser_state_raw(
            &self,
            thread: &ThreadId,
            _tab_ref: ScreenTabRef,
            consent_id: &str,
            sealed_state: SealedBrowserStateEnvelope,
            _navigate_url: Option<&str>,
            _deadline: Instant,
        ) -> TabSend {
            let tk = self.thread_key(thread).unwrap();
            let now_ms = chrono::Utc::now().timestamp_millis();
            let (consent, _) = self
                .consents
                .verify(consent_id, tk.as_str(), StateHandoffOp::Import, now_ms)
                .expect("consent on builtin");
            let opened =
                open_consented_state(&self.seal_key, tk.as_str(), &consent, now_ms, &sealed_state)
                    .expect("re-sealed envelope must open under builtin key");
            *self.imported.lock().unwrap() = Some(opened);
            let receipt = StateHandoffReceipt {
                ok: true,
                applied_cookies: 1,
                deleted_cookies: 0,
                applied_storage: 0,
                navigated_url: None,
            };
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: ScreenRelayValue::new(serde_json::to_value(receipt).unwrap()),
                truncated: false,
                receipt: None,
            })
        }
    }

    let chrome_key = Arc::new(StateSealKey::generate().unwrap());
    let builtin_key = Arc::new(StateSealKey::generate().unwrap());
    assert_ne!(chrome_key.key_id(), builtin_key.key_id());

    let chrome = Arc::new(SealedExternal {
        engine: BrowserEngine::Chrome,
        consents: StateHandoffConsentRegistry::new(),
        seal_key: chrome_key,
        export_calls: AtomicUsize::new(0),
        import_calls: AtomicUsize::new(0),
    });
    let builtin = Arc::new(SealedBuiltin {
        consents: StateHandoffConsentRegistry::new(),
        seal_key: builtin_key,
        imported: Mutex::new(None),
    });
    let port = RoutingTabPort::new(
        builtin.clone(),
        vec![chrome.clone()],
        EngineSelection::Default,
        "mac",
    );
    port.set_chrome_authorizer(Arc::new(TestChromeAuthorizer));

    // Claim a real Chrome tab with valid Chrome authorization.
    let claimed = port
        .send(
            &thread(),
            claim(BrowserEngine::Chrome, "chrome-tab-7"),
            soon(),
        )
        .await;
    assert!(is_ok(&claimed), "{claimed:?}");

    let export_consent = port
        .register_state_handoff_consent(
            &thread(),
            StateHandoffOp::Export,
            &["https://app.example.test".into()],
            true,
            false,
            60_000,
            None,
        )
        .unwrap();
    let import_consent = port
        .register_state_handoff_consent(
            &thread(),
            StateHandoffOp::Import,
            &["https://app.example.test".into()],
            true,
            false,
            60_000,
            None,
        )
        .unwrap();

    // 1. Export from Chrome succeeds while authorized, then cross-engine import re-seals for Builtin key.
    let exported = port
        .export_browser_state_handle(
            &thread(),
            "chrome-tab-7",
            &export_consent.consent_id,
            soon(),
        )
        .await
        .expect("authorized Chrome export");
    assert_eq!(chrome.export_calls.load(Ordering::SeqCst), 1);

    let imported = port
        .import_browser_state_handle(
            &thread(),
            "builtin-tab-1",
            &import_consent.consent_id,
            BrowserStateImportSource::Handle(exported.state_handle.clone()),
            None,
            soon(),
        )
        .await
        .expect("cross-engine AEAD re-seal import into builtin");
    assert_eq!(imported.applied_cookies, 1);
    assert_eq!(
        builtin.imported.lock().unwrap().as_ref().unwrap().cookies[0].value,
        "CHROME_SECRET_CANARY"
    );

    // 2. Once Chrome authorizer starts refusing (e.g. thread fenced/stopping/inactive), BOTH export
    //    and import on the claimed Chrome tab are blocked before touching the Chrome engine.
    port.set_chrome_authorizer(Arc::new(NoConsent));
    let err_exp = port
        .export_browser_state_handle(
            &thread(),
            "chrome-tab-7",
            &export_consent.consent_id,
            soon(),
        )
        .await
        .unwrap_err();
    assert_eq!(err_exp.wire_code(), "blocked_host");
    assert_eq!(chrome.export_calls.load(Ordering::SeqCst), 1);

    let err_imp = port
        .import_browser_state_handle(
            &thread(),
            "chrome-tab-7",
            &import_consent.consent_id,
            BrowserStateImportSource::Handle(exported.state_handle.clone()),
            None,
            soon(),
        )
        .await
        .unwrap_err();
    assert_eq!(err_imp.wire_code(), "blocked_host");
    assert_eq!(chrome.import_calls.load(Ordering::SeqCst), 0);

    // 3. Revoking export consent immediately evicts handles minted under that consent.
    assert!(port.revoke_state_handoff_consent(&export_consent.consent_id));
    let err_revoked = port
        .import_browser_state_handle(
            &thread(),
            "builtin-tab-1",
            &import_consent.consent_id,
            BrowserStateImportSource::Handle(exported.state_handle),
            None,
            soon(),
        )
        .await
        .unwrap_err();
    assert_eq!(err_revoked.wire_code(), "params_not_allowed");
}
