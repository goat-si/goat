use std::path::PathBuf;
// discipline-allow: test-bloat-ratio HTTP auth & origin-isolation security test requires FakeWsHost harness
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use goat2_contracts::screen_relay::{
    ScreenRelayThreadKey, ScreenRelayValue, ScreenTabOutcome, ScreenTabRef, ScreenTabRefusalReason,
    ScreenTabRequest,
};
use goat2_contracts::{BotProfile, MachineRef, ThreadId};
use goat2_host_screen::direct_cdp::state_handoff::{
    StateHandoffConsentRegistry, StateHandoffOp, StateHandoffReceipt, open_consented_state,
    seal_consented_state,
};
use goat2_host_screen::screen::engines::{EngineSelection, RoutingTabPort};
use goat2_host_screen::screen::relay::{TabPort, TabSend};
use goat2_host_screen::screen::supervisor::Supervisor;
use goat2_host_secrets::state_seal::{
    BrowserCookieRecord, BrowserStatePayload, OriginStorageRecords, SealedBrowserStateEnvelope,
    StateSealKey,
};
use serde_json::{Value, json};
use tokio::time::Instant;
use tower_service::Service as _;

use crate::api::{Command, CommandReply, WsHost};
use crate::http_guard::{HttpGuard, HttpGuardConfig};

const CANARY_COOKIE: &str = "CANARY_SECRET_SESSION_TOKEN_987654321";
const CANARY_STORAGE: &str = "CANARY_LOCAL_STORAGE_SECRET_ABCDEF";

struct FakeStateTabPort {
    consents: StateHandoffConsentRegistry,
    seal_key: Arc<StateSealKey>,
    source_cookies: Mutex<Vec<BrowserCookieRecord>>,
    source_storage: Mutex<Vec<OriginStorageRecords>>,
    imported_payload: Mutex<Option<BrowserStatePayload>>,
}

impl FakeStateTabPort {
    fn new() -> Self {
        Self {
            consents: StateHandoffConsentRegistry::new(),
            seal_key: Arc::new(StateSealKey::generate().expect("seal key")),
            source_cookies: Mutex::new(vec![
                BrowserCookieRecord {
                    name: "session_id".into(),
                    value: CANARY_COOKIE.into(),
                    domain: "app.example.test".into(),
                    path: "/".into(),
                    secure: true,
                    http_only: true,
                    same_site: Some("Lax".into()),
                    expires: None,
                },
                BrowserCookieRecord {
                    name: "bank_sid".into(),
                    value: "UNCONSENTED_BANK_SECRET".into(),
                    domain: "bank.example.test".into(),
                    path: "/".into(),
                    secure: true,
                    http_only: true,
                    same_site: Some("Strict".into()),
                    expires: None,
                },
            ]),
            source_storage: Mutex::new(vec![
                OriginStorageRecords {
                    origin: "https://app.example.test".into(),
                    local_storage: vec![("auth_token".into(), CANARY_STORAGE.into())],
                    session_storage: vec![],
                },
                OriginStorageRecords {
                    origin: "https://bank.example.test".into(),
                    local_storage: vec![("bank_secret".into(), "BANK_STORAGE_SECRET".into())],
                    session_storage: vec![],
                },
            ]),
            imported_payload: Mutex::new(None),
        }
    }
}

#[async_trait]
impl TabPort for FakeStateTabPort {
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
        let Some(thread_key) = self.thread_key(thread) else {
            return TabSend::Unavailable;
        };
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let Ok((consent, _)) = self.consents.verify(
            consent_id,
            thread_key.as_str(),
            StateHandoffOp::Export,
            now_ms,
        ) else {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::Unknown(
                    goat2_host_screen::direct_cdp::state_handoff::STATE_HANDOFF_CONSENT_REQUIRED_CODE
                        .into(),
                ),
                receipt: None,
                diagnostic: None,
            });
        };
        let payload = BrowserStatePayload {
            cookies: self.source_cookies.lock().unwrap().clone(),
            storage: self.source_storage.lock().unwrap().clone(),
        };
        let Ok(receipt) = seal_consented_state(
            &self.seal_key,
            thread_key.as_str(),
            &consent,
            now_ms,
            &payload,
        ) else {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::ParamsNotAllowed,
                receipt: None,
                diagnostic: None,
            });
        };
        let val = ScreenRelayValue::new(serde_json::to_value(receipt).unwrap()).unwrap();
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: Some(val),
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
        let Some(thread_key) = self.thread_key(thread) else {
            return TabSend::Unavailable;
        };
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let Ok((consent, _)) = self.consents.verify(
            consent_id,
            thread_key.as_str(),
            StateHandoffOp::Import,
            now_ms,
        ) else {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::Unknown(
                    goat2_host_screen::direct_cdp::state_handoff::STATE_HANDOFF_CONSENT_REQUIRED_CODE
                        .into(),
                ),
                receipt: None,
                diagnostic: None,
            });
        };
        let Ok(opened) = open_consented_state(
            &self.seal_key,
            thread_key.as_str(),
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
        *self.imported_payload.lock().unwrap() = Some(opened);
        let receipt = StateHandoffReceipt {
            ok: true,
            applied_cookies,
            deleted_cookies: 0,
            applied_storage,
            navigated_url: navigate_url.map(str::to_owned),
        };
        let val = ScreenRelayValue::new(serde_json::to_value(receipt).unwrap()).unwrap();
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: Some(val),
            truncated: false,
            receipt: None,
        })
    }
}

struct FakeWsHost {
    data_dir: PathBuf,
    store: Arc<dyn goat2_host_store::ThreadStore>,
    supervisor: Arc<Supervisor>,
}

#[async_trait]
impl WsHost for FakeWsHost {
    crate::empty_status_feeds!();
    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
    }
    fn ui_token(&self) -> String {
        "ui-secret-token-for-test".into()
    }
    fn store(&self) -> Arc<dyn goat2_host_store::ThreadStore> {
        self.store.clone()
    }
    fn bots(&self) -> Vec<BotProfile> {
        Vec::new()
    }
    crate::empty_thread_feeds!();
    crate::no_running_items!();
    fn files_internal_dir(&self) -> Option<PathBuf> {
        Some(self.data_dir.clone())
    }
    fn this_machine(&self) -> Option<MachineRef> {
        Some(MachineRef {
            node_id: "local-node".into(),
            name: "Local".into(),
        })
    }
    async fn command(&self, _: Command) -> CommandReply {
        unreachable!()
    }
    fn desktop_screen_supervisor(&self) -> Option<Arc<Supervisor>> {
        Some(self.supervisor.clone())
    }
}

async fn post_json(
    app: &mut axum::Router,
    uri: &str,
    token: Option<&str>,
    body: Value,
) -> (StatusCode, Value, String) {
    let mut req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(tok) = token {
        req = req.header("authorization", format!("Bearer {tok}"));
    }
    let resp = app
        .call(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let raw = String::from_utf8(
        axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let parsed: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({"raw": raw}));
    (status, parsed, raw)
}

#[tokio::test]
async fn browser_state_http_enforces_consent_origin_isolation_tamper_resistance_and_zero_plaintext()
{
    let tmp = tempfile::tempdir().unwrap();
    let (store, _) = goat2_host_store::LaneAStore::open(tmp.path()).unwrap();
    let fake_port = Arc::new(FakeStateTabPort::new());
    let router_port = Arc::new(RoutingTabPort::new(
        fake_port.clone(),
        vec![],
        EngineSelection::Default,
        "test-machine",
    ));
    let supervisor = Arc::new(
        Supervisor::new(tmp.path().join("screen-cells")).with_tab_port(Some(router_port.clone())),
    );
    let host: Arc<dyn WsHost> = Arc::new(FakeWsHost {
        data_dir: tmp.path().to_path_buf(),
        store: Arc::new(store),
        supervisor,
    });
    let token = "ui-secret-token-for-test";
    let mut app = super::router(
        host,
        token.into(),
        HttpGuard::new(HttpGuardConfig::for_server(Some(0))),
    );

    // 1. Unauthenticated consent registration is refused before touching registry.
    let (status, _, _) = post_json(
        &mut app,
        "/api/browser/state-handoff/consent",
        None,
        json!({
            "threadId": "thr-1",
            "op": "export",
            "origins": ["https://app.example.test"],
            "includeCookies": true,
            "includeStorage": true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 2. Unconsented export fails closed.
    let (status, body, _) = post_json(
        &mut app,
        "/api/browser/state-handoff/export",
        Some(token),
        json!({
            "threadId": "thr-1",
            "tabId": "tab-src",
            "consentId": "forged-consent"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "state_handoff_consent_required");

    // 3. Register explicit export consent scoped strictly to https://app.example.test.
    let (status, consent_body, _) = post_json(
        &mut app,
        "/api/browser/state-handoff/consent",
        Some(token),
        json!({
            "threadId": "thr-1",
            "op": "export",
            "origins": ["https://APP.EXAMPLE.TEST/some/path?q=1"],
            "includeCookies": true,
            "includeStorage": true,
            "ttlMs": 60000
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{consent_body}");
    let export_consent_id = consent_body["consentId"].as_str().unwrap().to_owned();
    assert_eq!(
        consent_body["allowedOrigins"],
        json!(["https://app.example.test"])
    );

    // 4. Export returns opaque stateHandle and NEVER leaks plaintext cookie or storage values.
    let (status, export_body, export_raw) = post_json(
        &mut app,
        "/api/browser/state-handoff/export",
        Some(token),
        json!({
            "threadId": "thr-1",
            "tabId": "tab-src",
            "consentId": export_consent_id
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{export_body}");
    assert!(!export_raw.contains(CANARY_COOKIE), "cookie value leaked!");
    assert!(
        !export_raw.contains(CANARY_STORAGE),
        "storage value leaked!"
    );
    assert!(!export_raw.contains("UNCONSENTED_BANK_SECRET"));
    assert_eq!(export_body["cookieCount"], 1);
    assert_eq!(export_body["storageEntryCount"], 1);
    let state_handle = export_body["stateHandle"].as_str().unwrap().to_owned();
    assert!(state_handle.starts_with("bsh_"));

    // 5. Cross-origin tampering: import consent for another origin MUST reject the handle.
    let (status, wrong_origin_consent, _) = post_json(
        &mut app,
        "/api/browser/state-handoff/consent",
        Some(token),
        json!({
            "threadId": "thr-1",
            "op": "import",
            "origins": ["https://evil.example.test"],
            "includeCookies": true,
            "includeStorage": true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let wrong_import_id = wrong_origin_consent["consentId"].as_str().unwrap();
    let (status, wrong_import_body, _) = post_json(
        &mut app,
        "/api/browser/state-handoff/import",
        Some(token),
        json!({
            "threadId": "thr-1",
            "tabId": "tab-dst",
            "consentId": wrong_import_id,
            "stateHandle": state_handle
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        wrong_import_body["error"]["code"],
        "state_handoff_consent_required"
    );

    // 6. Register matching import consent and transfer the authenticated session cleanly.
    let (status, import_consent, _) = post_json(
        &mut app,
        "/api/browser/state-handoff/consent",
        Some(token),
        json!({
            "threadId": "thr-1",
            "op": "import",
            "origins": ["https://app.example.test"],
            "includeCookies": true,
            "includeStorage": true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let import_consent_id = import_consent["consentId"].as_str().unwrap().to_owned();

    // Tampered navigateUrl outside consented origin is rejected.
    let (status, nav_bad, _) = post_json(
        &mut app,
        "/api/browser/state-handoff/import",
        Some(token),
        json!({
            "threadId": "thr-1",
            "tabId": "tab-dst",
            "consentId": import_consent_id,
            "stateHandle": state_handle,
            "navigateUrl": "https://evil.example.test/steal"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(nav_bad["error"]["code"], "state_handoff_consent_required");

    // Valid import succeeds, transfers ONLY consented origin state, and prints zero plaintext.
    let (status, import_body, import_raw) = post_json(
        &mut app,
        "/api/browser/state-handoff/import",
        Some(token),
        json!({
            "threadId": "thr-1",
            "tabId": "tab-dst",
            "consentId": import_consent_id,
            "stateHandle": state_handle,
            "navigateUrl": "https://app.example.test/dashboard"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{import_body}");
    assert!(!import_raw.contains(CANARY_COOKIE));
    assert!(!import_raw.contains(CANARY_STORAGE));
    assert_eq!(import_body["ok"], true);
    assert_eq!(import_body["appliedCookies"], 1);
    assert_eq!(import_body["appliedStorage"], 1);
    assert_eq!(
        import_body["navigatedUrl"],
        "https://app.example.test/dashboard"
    );

    let imported = fake_port
        .imported_payload
        .lock()
        .unwrap()
        .clone()
        .expect("payload imported");
    assert_eq!(imported.cookies.len(), 1);
    assert_eq!(imported.cookies[0].name, "session_id");
    assert_eq!(imported.cookies[0].value, CANARY_COOKIE);
    assert_eq!(imported.storage.len(), 1);
    assert_eq!(imported.storage[0].origin, "https://app.example.test");
    assert_eq!(
        imported.storage[0].local_storage,
        vec![("auth_token".into(), CANARY_STORAGE.into())]
    );

    // 7. Revoking consent immediately blocks subsequent use.
    let (status, revoke_body, _) = post_json(
        &mut app,
        "/api/browser/state-handoff/consent/revoke",
        Some(token),
        json!({ "consentId": import_consent_id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(revoke_body["revoked"], true);

    let (status, after_revoke, _) = post_json(
        &mut app,
        "/api/browser/state-handoff/import",
        Some(token),
        json!({
            "threadId": "thr-1",
            "tabId": "tab-dst",
            "consentId": import_consent_id,
            "stateHandle": state_handle
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        after_revoke["error"]["code"],
        "state_handoff_consent_required"
    );

    // 8. Tampered AEAD sealedState envelope is rejected.
    let mut tampered = goat2_host_secrets::state_seal::seal_browser_state(
        &fake_port.seal_key,
        "goat2-local:thr-1",
        &["https://app.example.test".into()],
        &BrowserStatePayload {
            cookies: vec![],
            storage: vec![],
        },
    )
    .unwrap();
    let (status, fresh_import, _) = post_json(
        &mut app,
        "/api/browser/state-handoff/consent",
        Some(token),
        json!({
            "threadId": "thr-1",
            "op": "import",
            "origins": ["https://app.example.test"],
            "includeCookies": true,
            "includeStorage": false
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let fresh_id = fresh_import["consentId"].as_str().unwrap();
    tampered.ciphertext_b64 = "AAAA".into();
    let (status, tamper_body, _) = post_json(
        &mut app,
        "/api/browser/state-handoff/import",
        Some(token),
        json!({
            "threadId": "thr-1",
            "tabId": "tab-dst",
            "consentId": fresh_id,
            "sealedState": tampered
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{tamper_body}");
    assert_eq!(tamper_body["error"]["code"], "params_not_allowed");
}
