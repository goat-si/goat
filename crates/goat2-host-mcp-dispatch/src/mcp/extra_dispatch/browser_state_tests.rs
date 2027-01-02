// discipline-allow: test-bloat-ratio security & wire harness requires fake TabPort and host setup
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::screen_relay::{
    ScreenRelayThreadKey, ScreenRelayValue, ScreenTabOutcome, ScreenTabRef, ScreenTabRefusalReason,
    ScreenTabRequest,
};
use goat2_contracts::{RunId, ThreadId, ThreadKind};
use goat2_host_screen::direct_cdp::state_handoff::{
    StateHandoffConsentRegistry, StateHandoffOp, StateHandoffReceipt, open_consented_state,
    seal_consented_state,
};
use goat2_host_screen::screen::engines::{EngineSelection, RoutingTabPort};
use goat2_host_screen::screen::relay::{TabPort, TabSend};
use goat2_host_secrets::state_seal::{
    BrowserCookieRecord, BrowserStatePayload, OriginStorageRecords, SealedBrowserStateEnvelope,
    StateSealKey,
};
use serde_json::json;
use tokio::time::Instant;

use crate::api::{Caller, SurfaceResult};
use crate::mcp::extra_dispatch;
use crate::mcp::extra_dispatch::test_support::make_host_with_desk_and_engine;

const CANARY_COOKIE: &str = "MCP_CANARY_COOKIE_SECRET_9999";
const CANARY_STORAGE: &str = "MCP_CANARY_STORAGE_SECRET_8888";

struct FakePort {
    consents: StateHandoffConsentRegistry,
    seal_key: Arc<StateSealKey>,
    imported: Mutex<Option<BrowserStatePayload>>,
}

impl FakePort {
    fn new() -> Self {
        Self {
            consents: StateHandoffConsentRegistry::new(),
            seal_key: Arc::new(StateSealKey::generate().unwrap()),
            imported: Mutex::new(None),
        }
    }
}

#[async_trait]
impl TabPort for FakePort {
    fn thread_key(&self, thread: &ThreadId) -> Option<ScreenRelayThreadKey> {
        ScreenRelayThreadKey::new(format!("goat2-local:{}", thread.as_str()))
    }

    async fn send(
        &self,
        _thread: &ThreadId,
        _request: ScreenTabRequest,
        _deadline: Instant,
    ) -> TabSend {
        TabSend::Unavailable
    }

    fn state_consents(&self) -> Option<&StateHandoffConsentRegistry> {
        Some(&self.consents)
    }

    fn state_seal_key(&self) -> Option<Arc<StateSealKey>> {
        Some(self.seal_key.clone())
    }

    async fn export_browser_state_raw(
        &self,
        thread: &ThreadId,
        _tab_ref: ScreenTabRef,
        consent_id: &str,
        _deadline: Instant,
    ) -> TabSend {
        let key = self.thread_key(thread).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let Ok((consent, _)) =
            self.consents
                .verify(consent_id, key.as_str(), StateHandoffOp::Export, now_ms)
        else {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::Unknown("state_handoff_consent_required".into()),
                receipt: None,
                diagnostic: None,
            });
        };
        let payload = BrowserStatePayload {
            cookies: vec![
                BrowserCookieRecord {
                    name: "auth".into(),
                    value: CANARY_COOKIE.into(),
                    domain: "app.example.test".into(),
                    path: "/".into(),
                    secure: true,
                    http_only: true,
                    same_site: Some("Lax".into()),
                    expires: None,
                },
                BrowserCookieRecord {
                    name: "other".into(),
                    value: "OTHER_ORIGIN_SECRET".into(),
                    domain: "other.example.test".into(),
                    path: "/".into(),
                    secure: true,
                    http_only: true,
                    same_site: Some("Strict".into()),
                    expires: None,
                },
            ],
            storage: vec![OriginStorageRecords {
                origin: "https://app.example.test".into(),
                local_storage: vec![("token".into(), CANARY_STORAGE.into())],
                session_storage: vec![],
            }],
        };
        let receipt =
            seal_consented_state(&self.seal_key, key.as_str(), &consent, now_ms, &payload).unwrap();
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: Some(ScreenRelayValue::new(serde_json::to_value(receipt).unwrap()).unwrap()),
            truncated: false,
            receipt: None,
        })
    }

    async fn import_browser_state_raw(
        &self,
        thread: &ThreadId,
        _tab_ref: ScreenTabRef,
        consent_id: &str,
        sealed_state: SealedBrowserStateEnvelope,
        navigate_url: Option<&str>,
        _deadline: Instant,
    ) -> TabSend {
        let key = self.thread_key(thread).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let Ok((consent, _)) =
            self.consents
                .verify(consent_id, key.as_str(), StateHandoffOp::Import, now_ms)
        else {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::Unknown("state_handoff_consent_required".into()),
                receipt: None,
                diagnostic: None,
            });
        };
        let Ok(opened) = open_consented_state(
            &self.seal_key,
            key.as_str(),
            &consent,
            now_ms,
            &sealed_state,
        ) else {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::ParamsNotAllowed,
                receipt: None,
                diagnostic: None,
            });
        };
        let applied_cookies = opened.cookies.len() as u64;
        let applied_storage: u64 = opened
            .storage
            .iter()
            .map(|s| (s.local_storage.len() + s.session_storage.len()) as u64)
            .sum();
        *self.imported.lock().unwrap() = Some(opened);
        let receipt = StateHandoffReceipt {
            ok: true,
            applied_cookies,
            deleted_cookies: 0,
            applied_storage,
            navigated_url: navigate_url.map(str::to_owned),
        };
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: Some(ScreenRelayValue::new(serde_json::to_value(receipt).unwrap()).unwrap()),
            truncated: false,
            receipt: None,
        })
    }
}

fn caller(thread_id: &str) -> Caller {
    Caller {
        thread_id: ThreadId::new(thread_id),
        run_id: RunId::new("run-1"),
        kind: ThreadKind::User,
        process_generation: 0,
    }
}

#[tokio::test]
async fn mcp_browser_state_dispatch_enforces_consent_rejects_tampering_and_never_leaks_plaintext() {
    let (host, engine, tmp) = make_host_with_desk_and_engine(None, None).await;
    let cwd = tmp.path().to_string_lossy().into_owned();
    let (_tid_host_a, caller_a) = crate::mcp::extra_dispatch::test_support::start_thread_with_mode(
        &host,
        &engine,
        "thr-state-a",
        &cwd,
        goat2_contracts::RuntimeMode::FullAccess,
    )
    .await;
    let (_tid_host_b, caller_b) = crate::mcp::extra_dispatch::test_support::start_thread_with_mode(
        &host,
        &engine,
        "thr-state-b",
        &cwd,
        goat2_contracts::RuntimeMode::FullAccess,
    )
    .await;

    // 0. Unregistered / non-local-owner caller is refused before touching browser state.
    let unknown_caller = caller("thr-unregistered");
    let denied = extra_dispatch::handle_host(
        &host,
        &unknown_caller,
        "browser.export_state",
        json!({ "tabId": "tab-1", "consentId": "forged-consent-id" }),
    )
    .await
    .expect("handled");
    match denied {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "not_allowed"),
        other => panic!("expected not_allowed for unregistered caller, got {other:?}"),
    }

    // 1. Unconsented export via MCP dispatch fails closed.
    let res = extra_dispatch::handle_host(
        &host,
        &caller_a,
        "browser.export_state",
        json!({
            "tabId": "tab-1",
            "consentId": "forged-consent-id"
        }),
    )
    .await
    .expect("handled");
    match res {
        SurfaceResult::Error { error } => {
            assert_eq!(error.reason, "state_handoff_consent_required")
        }
        other => panic!("expected consent error, got {other:?}"),
    }

    // 2. Test full consented export -> cross-origin tamper rejection -> consented import via RoutingTabPort.
    let fake_port = Arc::new(FakePort::new());
    let router = RoutingTabPort::new(
        fake_port.clone(),
        vec![],
        EngineSelection::Default,
        "test-host",
    );
    let tid_a = ThreadId::new("thr-state-a");
    let tid_b = ThreadId::new("thr-state-b");
    let export_consent = router
        .register_state_handoff_consent(
            &tid_a,
            StateHandoffOp::Export,
            &["https://app.example.test".into()],
            true,
            true,
            60_000,
            None,
        )
        .unwrap();
    let exported = router
        .export_browser_state_handle(
            &tid_a,
            "tab-src",
            &export_consent.consent_id,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .await
        .expect("consented export");
    let exported_json = serde_json::to_string(&exported).unwrap();
    assert!(!exported_json.contains(CANARY_COOKIE));
    assert!(!exported_json.contains(CANARY_STORAGE));
    assert!(!exported_json.contains("OTHER_ORIGIN_SECRET"));
    assert_eq!(exported.cookie_count, 1);
    assert_eq!(exported.storage_entry_count, 1);

    // Cross-thread handle replay is rejected.
    let import_b = router
        .register_state_handoff_consent(
            &tid_b,
            StateHandoffOp::Import,
            &["https://app.example.test".into()],
            true,
            true,
            60_000,
            None,
        )
        .unwrap();
    let err_b = router
        .import_browser_state_handle(
            &tid_b,
            "tab-b",
            &import_b.consent_id,
            crate::screen::state_handoff::BrowserStateImportSource::Handle(
                exported.state_handle.clone(),
            ),
            None,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .await
        .unwrap_err();
    assert_eq!(err_b.wire_code(), "state_handoff_consent_required");

    // Cross-origin consent mismatch is rejected.
    let import_wrong_origin = router
        .register_state_handoff_consent(
            &tid_a,
            StateHandoffOp::Import,
            &["https://evil.example.test".into()],
            true,
            true,
            60_000,
            None,
        )
        .unwrap();
    let err_origin = router
        .import_browser_state_handle(
            &tid_a,
            "tab-dst",
            &import_wrong_origin.consent_id,
            crate::screen::state_handoff::BrowserStateImportSource::Handle(
                exported.state_handle.clone(),
            ),
            None,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .await
        .unwrap_err();
    assert_eq!(err_origin.wire_code(), "state_handoff_consent_required");

    // Matching import consent transfers authenticated session cleanly without printing plaintext.
    let import_ok = router
        .register_state_handoff_consent(
            &tid_a,
            StateHandoffOp::Import,
            &["https://app.example.test".into()],
            true,
            true,
            60_000,
            None,
        )
        .unwrap();
    let receipt = router
        .import_browser_state_handle(
            &tid_a,
            "tab-dst",
            &import_ok.consent_id,
            crate::screen::state_handoff::BrowserStateImportSource::Handle(
                exported.state_handle.clone(),
            ),
            Some("https://app.example.test/home"),
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .await
        .expect("consented import");
    let receipt_json = serde_json::to_string(&receipt).unwrap();
    assert!(!receipt_json.contains(CANARY_COOKIE));
    assert!(!receipt_json.contains(CANARY_STORAGE));
    assert_eq!(receipt.applied_cookies, 1);
    assert_eq!(receipt.applied_storage, 1);
    assert_eq!(
        receipt.navigated_url.as_deref(),
        Some("https://app.example.test/home")
    );
    let transferred = fake_port.imported.lock().unwrap().clone().unwrap();
    assert_eq!(transferred.cookies.len(), 1);
    assert_eq!(transferred.cookies[0].value, CANARY_COOKIE);

    // 3. Missing stateHandle & sealedState on MCP import_state fails closed.
    let bad_import = extra_dispatch::handle_host(
        &host,
        &caller_b,
        "browser.import_state",
        json!({
            "tabId": "tab-dst",
            "consentId": "bsc_1234",
            "clientRequestId": "req-1"
        }),
    )
    .await
    .expect("handled");
    match bad_import {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "params_not_allowed"),
        other => panic!("expected invalid_request, got {other:?}"),
    }

    // 4. Missing both consentId and origins fails closed with state_handoff_consent_required.
    let missing_scope = extra_dispatch::handle_host(
        &host,
        &caller_b,
        "browser.export_state",
        json!({
            "tabId": "tab-src"
        }),
    )
    .await
    .expect("handled");
    match missing_scope {
        SurfaceResult::Error { error } => {
            assert_eq!(error.reason, "state_handoff_consent_required")
        }
        other => panic!("expected consent refusal, got {other:?}"),
    }

    // 5. Passing explicit `origins` on an approval-required thread opens a GOAT human approval card
    //    displaying normalized origins, direction, and target tab/engine (never leaking plaintext).
    let (approval_host, _approval_codex, approval_tmp) =
        make_host_with_desk_and_engine(None, None).await;
    let (_approval_tid, approval_caller) =
        crate::mcp::extra_dispatch::test_support::start_thread_with_mode(
            &approval_host,
            &_approval_codex,
            "approval-browser-state",
            &approval_tmp.path().to_string_lossy(),
            goat2_contracts::RuntimeMode::ApprovalRequired,
        )
        .await;
    let needs_approval = extra_dispatch::handle_host(
        &approval_host,
        &approval_caller,
        "browser.export_state",
        json!({
            "tabId": "tab-src",
            "origins": ["https://APP.EXAMPLE.TEST/dashboard"],
            "includeCookies": true,
            "includeStorage": false
        }),
    )
    .await
    .expect("handled");
    match needs_approval {
        SurfaceResult::NeedsHuman { handoff, .. } => {
            assert_eq!(handoff.kind, "approval");
            assert!(
                handoff.title.contains("https://app.example.test"),
                "approval card must display normalized origin: {:?}",
                handoff.title
            );
            assert!(
                handoff.title.contains("export"),
                "approval card must display direction: {:?}",
                handoff.title
            );
            assert!(
                handoff.title.contains("tab-src"),
                "approval card must display target tab: {:?}",
                handoff.title
            );
        }
        other => {
            panic!("expected NeedsHuman approval card in ApprovalRequired mode, got {other:?}")
        }
    }
}
