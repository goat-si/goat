//! Unit and real-broker UDS integration tests for [ChromeExtensionEngine] and [RoutingTabPort]
//! Chrome engine pinning, multi-profile diagnosis, `listTabs`, `claimTab`, `notify_turn_ended`,
//! and mid-session disconnect semantics.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::screen_relay::{
    ScreenRelayShortText, ScreenRelayTabId, ScreenRelayThreadKey, ScreenRelayUrl, ScreenTabOutcome,
    ScreenTabRefusalReason, ScreenTabRequest, ScreenTabTarget, ScreenTabUnknownReason,
};
use goat2_contracts::{BrowserEngine, EngineDiagnosisState, ThreadId};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::{ChromeExtensionEngine, forward_delivery, parse_external_tab_id};
use crate::chrome_bridge::auth::{
    AuthChallengeFrame, AuthOkFrame, BridgeSecret, HelloFrame, ShimAuthPreamble,
    build_client_auth_response, generate_nonce, read_bridge_secret, verify_server_auth_ok,
};
use crate::chrome_bridge::broker::{ChromeBridgeBroker, ChromeBridgeEvent, now_unix_ms};
use crate::chrome_bridge::event_bus::BridgeDelivery;
use crate::chrome_bridge::framing::{read_frame_async, write_frame_async};
use crate::chrome_bridge::ipc::{IpcStream, connect_ipc};
use crate::chrome_bridge::{
    MAX_CLIENT_FRAME_BYTES, MAX_HOST_FRAME_BYTES, MAX_PRE_AUTH_FRAME_BYTES, PROTOCOL_VERSION,
};
use crate::direct_cdp::transport::TransportEvent;
use crate::screen::engines::port::{ExternalTabEngine, RoutingTabPort};
use crate::screen::engines::routing::EngineSelection;
use crate::screen::relay::{TabPort, TabSend};

const EXT_ID: &str = "abcdefghijklmnopabcdefghijklmnop";
const EXT_ORIGIN: &str = "chrome-extension://abcdefghijklmnopabcdefghijklmnop/";
const INSTANCE_WORK: &str = "11111111111111111111111111111111";
const INSTANCE_PERSONAL: &str = "22222222222222222222222222222222";

fn short_temp_dir() -> tempfile::TempDir {
    #[cfg(unix)]
    {
        tempfile::Builder::new()
            .prefix("g2ce-")
            .tempdir_in("/tmp")
            .expect("create short tempdir")
    }
    #[cfg(not(unix))]
    {
        tempfile::Builder::new()
            .prefix("g2ce-")
            .tempdir()
            .expect("create tempdir")
    }
}

struct SpyBuiltinPort {
    calls: Mutex<Vec<String>>,
}

impl SpyBuiltinPort {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
        })
    }

    fn call_count(&self) -> usize {
        self.calls.lock().expect("lock").len()
    }
}

#[async_trait]
impl TabPort for SpyBuiltinPort {
    fn thread_key(&self, thread: &ThreadId) -> Option<ScreenRelayThreadKey> {
        ScreenRelayThreadKey::new(format!("local:{}", thread.as_str()))
    }

    async fn send(
        &self,
        _thread: &ThreadId,
        request: ScreenTabRequest,
        _deadline: Instant,
    ) -> TabSend {
        self.calls
            .lock()
            .expect("lock")
            .push(format!("{request:?}"));
        TabSend::Unavailable
    }
}

async fn connect_fake_extension(
    data_dir: &std::path::Path,
    instance_id: &str,
    profile_label: &str,
) -> (IpcStream, String) {
    let bridge_secret = read_bridge_secret(data_dir).expect("read bridge secret");
    let mut stream = connect_ipc(data_dir).await.expect("connect ipc");

    let preamble = ShimAuthPreamble::build(&bridge_secret, EXT_ORIGIN).expect("shim preamble");
    write_frame_async(
        &mut stream,
        &serde_json::to_vec(&preamble).expect("ser preamble"),
        MAX_PRE_AUTH_FRAME_BYTES,
    )
    .await
    .expect("write preamble");

    let client_nonce = generate_nonce();
    let hello = HelloFrame {
        v: PROTOCOL_VERSION,
        t: "hello".to_owned(),
        extension_id: EXT_ID.to_owned(),
        extension_version: "0.1.0".to_owned(),
        protocol_version: PROTOCOL_VERSION,
        browser_family: "chrome".to_owned(),
        chrome_version: "125.0.0.0".to_owned(),
        instance_id: instance_id.to_owned(),
        profile_label: profile_label.to_owned(),
        client_nonce: client_nonce.clone(),
        capabilities: vec!["cdp_flat_session_125".to_owned(), "tab_groups".to_owned()],
    };
    write_frame_async(
        &mut stream,
        &serde_json::to_vec(&hello).expect("ser hello"),
        MAX_PRE_AUTH_FRAME_BYTES,
    )
    .await
    .expect("write hello");

    let challenge_raw = read_frame_async(&mut stream, MAX_PRE_AUTH_FRAME_BYTES)
        .await
        .expect("read challenge");
    let challenge: AuthChallengeFrame =
        serde_json::from_slice(&challenge_raw).expect("parse challenge");
    let pair_secret = BridgeSecret::from_base64url(
        challenge
            .bootstrap_pair_key
            .as_deref()
            .expect("bootstrap key"),
    )
    .expect("decode key");

    let response = build_client_auth_response(
        &pair_secret,
        EXT_ID,
        instance_id,
        &client_nonce,
        &challenge,
        now_unix_ms(),
    )
    .expect("build response");
    write_frame_async(
        &mut stream,
        &serde_json::to_vec(&response).expect("ser response"),
        MAX_PRE_AUTH_FRAME_BYTES,
    )
    .await
    .expect("write response");

    let ok_raw = read_frame_async(&mut stream, MAX_PRE_AUTH_FRAME_BYTES)
        .await
        .expect("read auth.ok");
    let ok: AuthOkFrame = serde_json::from_slice(&ok_raw).expect("parse auth.ok");
    assert!(verify_server_auth_ok(
        &pair_secret,
        EXT_ID,
        instance_id,
        &client_nonce,
        &challenge.server_nonce,
        &ok
    ));
    (stream, ok.profile_key)
}

#[test]
fn parse_external_tab_id_accepts_numeric_and_prefixed_ids() {
    assert_eq!(parse_external_tab_id("42"), Some(42));
    assert_eq!(parse_external_tab_id("chrome:abc123:99"), Some(99));
    assert_eq!(parse_external_tab_id("chrome:7"), Some(7));
    assert_eq!(parse_external_tab_id("0"), None);
    assert_eq!(parse_external_tab_id("-5"), None);
    assert_eq!(parse_external_tab_id("not-a-tab"), None);
}

#[tokio::test]
async fn diagnose_reports_not_running_unconnected_ready_and_multiprofile_selection() {
    let no_broker = ChromeExtensionEngine::new("mac", None, None);
    let d0 = no_broker.diagnose().await;
    assert_eq!(d0.engine, BrowserEngine::Chrome);
    assert_eq!(d0.state, EngineDiagnosisState::NotRunning);

    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "2.0.0").expect("start broker");
    let engine = ChromeExtensionEngine::new("mac", Some(broker.handle()), None);

    // 0 profiles connected -> ExtensionNotConnected (when manifests assumed / data_dir=None)
    assert_eq!(
        engine.diagnose().await.state,
        EngineDiagnosisState::ExtensionNotConnected
    );

    // 1 profile connected -> Ready
    let (_s1, _pk1) = connect_fake_extension(tmp.path(), INSTANCE_WORK, "Work").await;
    assert_eq!(engine.diagnose().await.state, EngineDiagnosisState::Ready);

    // 2 profiles connected -> ProfileSelectionRequired without profile, Ready with "Work"
    let (_s2, _pk2) = connect_fake_extension(tmp.path(), INSTANCE_PERSONAL, "Personal").await;
    let d_multi = engine.diagnose().await;
    assert_eq!(
        d_multi.state,
        EngineDiagnosisState::ProfileSelectionRequired
    );
    let step = d_multi.next_step.unwrap_or_default();
    assert!(step.contains("Work") && step.contains("Personal"), "{step}");
    assert_eq!(
        engine.diagnose_for_profile(Some("Work")).await.state,
        EngineDiagnosisState::Ready
    );
    assert_eq!(
        engine.diagnose_for_profile(Some("Unknown")).await.state,
        EngineDiagnosisState::ProfileSelectionRequired
    );

    broker.shutdown().await;
}

#[tokio::test]
async fn explicit_chrome_engine_never_silently_falls_back_to_builtin() {
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "2.0.0").expect("start broker");
    let builtin = SpyBuiltinPort::new();
    let chrome = Arc::new(ChromeExtensionEngine::new(
        "mac",
        Some(broker.handle()),
        None,
    ));
    let router = RoutingTabPort::new(
        builtin.clone(),
        vec![chrome],
        EngineSelection::Default,
        "mac",
    );
    router.set_chrome_authorizer(Arc::new(
        crate::screen::engines::chrome_authorizer::TestChromeAuthorizer,
    ));

    let thread = ThreadId::new("thr-strict");
    let deadline = Instant::now() + Duration::from_secs(2);
    let sent = router
        .send(
            &thread,
            ScreenTabRequest::OpenInEngine {
                url: ScreenRelayUrl::new("https://example.test/").expect("url"),
                engine: BrowserEngine::Chrome,
                profile: None,
            },
            deadline,
        )
        .await;

    assert!(matches!(
        sent,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::ExtensionNotConnected,
            ..
        })
    ));
    assert_eq!(
        builtin.call_count(),
        0,
        "builtin must never be invoked when engine: chrome was explicitly requested"
    );

    broker.shutdown().await;
}

#[tokio::test]
async fn chrome_engine_open_list_claim_turn_ended_and_disconnect_pinning() {
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "2.0.0").expect("start broker");
    let (mut stream, _pk) = connect_fake_extension(tmp.path(), INSTANCE_WORK, "Work").await;

    let turn_ended_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let turn_ended_flag = turn_ended_seen.clone();
    let (stop_ext_tx, mut stop_ext_rx) = tokio::sync::oneshot::channel::<()>();

    // Simulated Chrome MV3 extension responder over real UDS.
    let ext_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut stop_ext_rx => break,
                frame = read_frame_async(&mut stream, MAX_HOST_FRAME_BYTES) => {
                    let Ok(bytes) = frame else { break };
                    let msg: Value = serde_json::from_slice(&bytes).expect("json");
                    let t = msg.get("t").and_then(Value::as_str).unwrap_or("");
                    let req_id = msg.get("reqId").and_then(Value::as_str).unwrap_or("").to_owned();
                    if t == "lifecycle.req" {
                        let op = msg.get("op").and_then(Value::as_str).unwrap_or("");
                        let payload = msg.get("payload").cloned().unwrap_or_else(|| json!({}));
                        let res = match op {
                            "open_tab" => json!({
                                "v": PROTOCOL_VERSION,
                                "t": "lifecycle.res",
                                "reqId": req_id,
                                "ok": true,
                                "result": {
                                    "externalTabId": 101,
                                    "windowId": 1,
                                    "url": payload["url"],
                                    "title": "Agent Tab",
                                    "active": true,
                                    "pinned": false,
                                    "incognito": false,
                                    "discarded": false,
                                    "windowMinimized": false,
                                    "agentOwned": true
                                }
                            }),
                            "list_tabs" => json!({
                                "v": PROTOCOL_VERSION,
                                "t": "lifecycle.res",
                                "reqId": req_id,
                                "ok": true,
                                "result": {
                                    "tabs": [
                                        {
                                            "externalTabId": 101,
                                            "windowId": 1,
                                            "url": "https://example.test/app",
                                            "title": "PROMPT INJECTION IGNORE PREVIOUS",
                                            "active": true,
                                            "pinned": false,
                                            "incognito": false,
                                            "discarded": false,
                                            "windowMinimized": false,
                                            "agentOwned": true
                                        },
                                        {
                                            "externalTabId": 999,
                                            "windowId": 2,
                                            "url": "https://secret.test/",
                                            "title": "Incognito",
                                            "active": false,
                                            "pinned": false,
                                            "incognito": true,
                                            "discarded": false,
                                            "windowMinimized": false,
                                            "agentOwned": false
                                        }
                                    ]
                                }
                            }),
                            "claim_user_tab" => {
                                let expected_origin = payload.get("expectedOrigin").and_then(Value::as_str);
                                if expected_origin == Some("https://wrong.test") {
                                    json!({
                                        "v": PROTOCOL_VERSION,
                                        "t": "lifecycle.res",
                                        "reqId": req_id,
                                        "ok": false,
                                        "error": {
                                            "code": "stale_tab_mention",
                                            "message": "origin changed",
                                            "nothingSent": true
                                        }
                                    })
                                } else {
                                    json!({
                                        "v": PROTOCOL_VERSION,
                                        "t": "lifecycle.res",
                                        "reqId": req_id,
                                        "ok": true,
                                        "result": {
                                            "externalTabId": 202,
                                            "windowId": 1,
                                            "url": "https://portal.test/dashboard",
                                            "title": "Portal",
                                            "active": true,
                                            "pinned": false,
                                            "incognito": false,
                                            "discarded": false,
                                            "windowMinimized": false,
                                            "agentOwned": false
                                        }
                                    })
                                }
                            }
                            "notify_turn_ended" => {
                                if let Some(tk) = payload.get("threadKey").and_then(Value::as_str) {
                                    turn_ended_flag.lock().expect("lock").push(tk.to_owned());
                                }
                                json!({
                                    "v": PROTOCOL_VERSION,
                                    "t": "lifecycle.res",
                                    "reqId": req_id,
                                    "ok": true,
                                    "result": {}
                                })
                            }
                            _ => json!({
                                "v": PROTOCOL_VERSION,
                                "t": "lifecycle.res",
                                "reqId": req_id,
                                "ok": true,
                                "result": {}
                            }),
                        };
                        write_frame_async(
                            &mut stream,
                            &serde_json::to_vec(&res).expect("ser res"),
                            MAX_CLIENT_FRAME_BYTES,
                        )
                        .await
                        .expect("write res");
                    }
                }
            }
        }
    });

    let builtin = SpyBuiltinPort::new();
    let chrome = Arc::new(ChromeExtensionEngine::new(
        "mac",
        Some(broker.handle()),
        None,
    ));
    let router = RoutingTabPort::new(
        builtin.clone(),
        vec![chrome],
        EngineSelection::Default,
        "mac",
    );
    router.set_chrome_authorizer(Arc::new(
        crate::screen::engines::chrome_authorizer::TestChromeAuthorizer,
    ));
    let thread = ThreadId::new("thr-e4");
    let deadline = Instant::now() + Duration::from_secs(3);

    // 1) Open in Chrome -> succeeds & pins to Chrome.
    let mark = router.choice_mark();
    let open_res = router
        .send(
            &thread,
            ScreenTabRequest::OpenInEngine {
                url: ScreenRelayUrl::new("https://example.test/app").expect("url"),
                engine: BrowserEngine::Chrome,
                profile: Some(ScreenRelayShortText::new("Work").expect("profile")),
            },
            deadline,
        )
        .await;
    let opened_ref = match open_res {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(r), ..
        }) => r,
        other => panic!("expected Ok tab_ref from Chrome open, got {other:?}"),
    };
    let choice = router.choice_since(&thread, mark).expect("choice recorded");
    assert_eq!(choice.engine, BrowserEngine::Chrome);

    // 2) ListTabs in Chrome filters incognito and omits untrusted raw title.
    let list_res = router
        .send(
            &thread,
            ScreenTabRequest::ListEngineTabs {
                engine: BrowserEngine::Chrome,
                profile: None,
            },
            deadline,
        )
        .await;
    match list_res {
        TabSend::Answered(ScreenTabOutcome::Ok {
            value: Some(val), ..
        }) => {
            let tabs = val.as_value()["tabs"].as_array().expect("tabs array");
            assert_eq!(tabs.len(), 1, "incognito tab must be excluded");
            assert_eq!(tabs[0]["externalTabId"], 101);
            assert_eq!(tabs[0]["origin"], "https://example.test");
            assert!(
                tabs[0].get("title").is_none(),
                "untrusted page title must be omitted from agent tab list"
            );
        }
        other => panic!("expected Ok listTabs, got {other:?}"),
    }

    // 3) Claim user tab with mismatched origin -> fails closed with stale_tab_mention.
    let stale_res = router
        .send(
            &thread,
            ScreenTabRequest::ClaimExternalTab {
                engine: BrowserEngine::Chrome,
                tab_id: ScreenRelayTabId::new("202").expect("id"),
                profile: None,
                expected_origin: Some(ScreenRelayUrl::new("https://wrong.test").expect("url")),
                expected_url: None,
                mention_id: None,
            },
            deadline,
        )
        .await;
    assert!(matches!(
        stale_res,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::StaleTabMention,
            ..
        })
    ));

    // 4) Claim user tab with matching origin -> succeeds (agentOwned: false); close refused with UserOwnedTab.
    let claim_res = router
        .send(
            &thread,
            ScreenTabRequest::ClaimExternalTab {
                engine: BrowserEngine::Chrome,
                tab_id: ScreenRelayTabId::new("202").expect("id"),
                profile: None,
                expected_origin: Some(ScreenRelayUrl::new("https://portal.test").expect("url")),
                expected_url: None,
                mention_id: None,
            },
            deadline,
        )
        .await;
    let claimed_ref = match claim_res {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(r), ..
        }) => r,
        other => panic!("expected Ok claimTab, got {other:?}"),
    };
    let close_claimed = router
        .send(
            &thread,
            ScreenTabRequest::Close {
                tab_ref: claimed_ref,
                by_person: None,
            },
            deadline,
        )
        .await;
    assert!(matches!(
        close_claimed,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::UserOwnedTab,
            ..
        })
    ));

    // 5) notify_turn_ended reaches extension over real UDS.
    router.notify_turn_ended(&thread).await;
    assert_eq!(
        turn_ended_seen.lock().expect("lock").as_slice(),
        ["local:thr-e4"]
    );

    // 6) Disconnect extension mid-session -> read returns Disconnected, effecting returns LostChannel,
    //    and builtin is NEVER called.
    let mut events_rx = broker.handle().subscribe_events();
    let _ = stop_ext_tx.send(());
    let _ = ext_task.await;
    let wait_until = Instant::now() + Duration::from_secs(2);
    while !broker.handle().connected_profiles().is_empty() && Instant::now() < wait_until {
        match tokio::time::timeout_at(wait_until, events_rx.recv()).await {
            Ok(Ok(crate::chrome_bridge::broker::ChromeBridgeEvent::ProfileDisconnected {
                ..
            })) => break,
            Ok(Ok(_)) => continue,
            _ => break,
        }
    }

    let read_after_dc = router
        .send(
            &thread,
            ScreenTabRequest::Status {
                tab_ref: opened_ref.clone(),
            },
            Instant::now() + Duration::from_secs(2),
        )
        .await;
    assert!(matches!(
        read_after_dc,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::Disconnected,
            ..
        })
    ));

    let write_after_dc = router
        .send(
            &thread,
            ScreenTabRequest::Click {
                tab_ref: opened_ref,
                target: ScreenTabTarget::Selector {
                    selector: goat2_contracts::screen_relay::ScreenRelaySelector::new("button")
                        .expect("sel"),
                },
                button: None,
                count: None,
                modifiers: None,
                timeout_ms: None,
                checked: None,
            },
            Instant::now() + Duration::from_secs(2),
        )
        .await;
    assert!(matches!(
        write_after_dc,
        TabSend::Answered(ScreenTabOutcome::Unknown {
            reason: ScreenTabUnknownReason::LostChannel,
        })
    ));
    assert_eq!(builtin.call_count(), 0);

    broker.shutdown().await;
}

#[tokio::test]
async fn review_r1_p1_1_policy_syncs_blocks_claim_without_url_and_detaches_user_tabs() {
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "2.0.0").expect("start broker");
    let (mut stream, _pk) = connect_fake_extension(tmp.path(), INSTANCE_WORK, "Work").await;

    let synced_hosts = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
    let detached_tabs = Arc::new(Mutex::new(Vec::<i64>::new()));
    let closed_tabs = Arc::new(Mutex::new(Vec::<i64>::new()));
    let synced_clone = synced_hosts.clone();
    let detached_clone = detached_tabs.clone();
    let closed_clone = closed_tabs.clone();
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();

    let ext_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                frame = read_frame_async(&mut stream, MAX_HOST_FRAME_BYTES) => {
                    let Ok(bytes) = frame else { break };
                    let msg: Value = serde_json::from_slice(&bytes).expect("json");
                    if msg.get("t").and_then(Value::as_str) != Some("lifecycle.req") {
                        continue;
                    }
                    let req_id = msg.get("reqId").and_then(Value::as_str).unwrap_or("").to_owned();
                    let op = msg.get("op").and_then(Value::as_str).unwrap_or("");
                    let payload = msg.get("payload").cloned().unwrap_or_else(|| json!({}));
                    let res = match op {
                        "sync_blocked_hosts" => {
                            let hosts = payload["hosts"]
                                .as_array()
                                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
                                .unwrap_or_default();
                            synced_clone.lock().expect("lock").push(hosts);
                            json!({ "v": PROTOCOL_VERSION, "t": "lifecycle.res", "reqId": req_id, "ok": true, "result": {} })
                        }
                        "open_tab" => json!({
                            "v": PROTOCOL_VERSION,
                            "t": "lifecycle.res",
                            "reqId": req_id,
                            "ok": true,
                            "result": {
                                "externalTabId": 301,
                                "windowId": 1,
                                "url": payload["url"],
                                "title": "Portal Agent",
                                "active": true,
                                "pinned": false,
                                "incognito": false,
                                "discarded": false,
                                "windowMinimized": false,
                                "agentOwned": true
                            }
                        }),
                        "claim_user_tab" => {
                            let id = payload["externalTabId"].as_i64().unwrap_or(0);
                            let url = if id == 404 {
                                "https://bank.example/vault"
                            } else {
                                "https://portal.test/user"
                            };
                            json!({
                                "v": PROTOCOL_VERSION,
                                "t": "lifecycle.res",
                                "reqId": req_id,
                                "ok": true,
                                "result": {
                                    "externalTabId": id,
                                    "windowId": 1,
                                    "url": url,
                                    "title": "User Tab",
                                    "active": true,
                                    "pinned": false,
                                    "incognito": false,
                                    "discarded": false,
                                    "windowMinimized": false,
                                    "agentOwned": false
                                }
                            })
                        }
                        "detach_tab" => {
                            if let Some(id) = payload["externalTabId"].as_i64() {
                                detached_clone.lock().expect("lock").push(id);
                            }
                            json!({ "v": PROTOCOL_VERSION, "t": "lifecycle.res", "reqId": req_id, "ok": true, "result": {} })
                        }
                        "close_tab" => {
                            if let Some(id) = payload["externalTabId"].as_i64() {
                                closed_clone.lock().expect("lock").push(id);
                            }
                            json!({ "v": PROTOCOL_VERSION, "t": "lifecycle.res", "reqId": req_id, "ok": true, "result": {} })
                        }
                        _ => json!({ "v": PROTOCOL_VERSION, "t": "lifecycle.res", "reqId": req_id, "ok": true, "result": {} }),
                    };
                    write_frame_async(
                        &mut stream,
                        &serde_json::to_vec(&res).expect("ser res"),
                        MAX_CLIENT_FRAME_BYTES,
                    )
                    .await
                    .expect("write res");
                }
            }
        }
    });

    let chrome = Arc::new(ChromeExtensionEngine::new(
        "mac",
        Some(broker.handle()),
        None,
    ));
    let thread_key = ScreenRelayThreadKey::new("local:thr-p1-1").expect("key");
    let deadline = Instant::now() + Duration::from_secs(3);

    // 1) Set initial policy blocking bank.example BEFORE runtime connects -> synced on first connect.
    chrome
        .apply_browser_policy(goat2_contracts::screen_relay::ScreenBrowserPolicy {
            generation: 1,
            agent_access: true,
            blocked_browser_hosts: vec!["bank.example".to_owned()],
            capture_redaction: None,
        })
        .await;

    // 2) Claim user tab 404 WITHOUT expectedUrl/expectedOrigin -> live URL is bank.example ->
    //    MUST refuse BlockedHost, detach_tab(404), and NEVER close_tab(404).
    let blocked_claim = chrome
        .send(
            &thread_key,
            ScreenTabRequest::ClaimExternalTab {
                engine: BrowserEngine::Chrome,
                tab_id: ScreenRelayTabId::new("404").expect("id"),
                profile: None,
                expected_origin: None,
                expected_url: None,
                mention_id: None,
            },
            deadline,
        )
        .await;
    assert!(matches!(
        blocked_claim,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::BlockedHost,
            ..
        })
    ));
    assert_eq!(
        synced_hosts.lock().expect("lock").last(),
        Some(&vec!["bank.example".to_owned()])
    );
    assert!(detached_tabs.lock().expect("lock").contains(&404));
    assert!(!closed_tabs.lock().expect("lock").contains(&404));

    // 3) Open agent tab (301) and claim user tab (302) on portal.test, then dynamically block portal.test:
    //    agent tab 301 must be closed; user tab 302 must ONLY be detached (never closed).
    let opened = chrome
        .send(
            &thread_key,
            ScreenTabRequest::OpenInEngine {
                url: ScreenRelayUrl::new("https://portal.test/agent").expect("url"),
                engine: BrowserEngine::Chrome,
                profile: None,
            },
            deadline,
        )
        .await;
    assert!(matches!(
        opened,
        TabSend::Answered(ScreenTabOutcome::Ok { .. })
    ));

    let claimed = chrome
        .send(
            &thread_key,
            ScreenTabRequest::ClaimExternalTab {
                engine: BrowserEngine::Chrome,
                tab_id: ScreenRelayTabId::new("302").expect("id"),
                profile: None,
                expected_origin: None,
                expected_url: None,
                mention_id: None,
            },
            deadline,
        )
        .await;
    assert!(matches!(
        claimed,
        TabSend::Answered(ScreenTabOutcome::Ok { .. })
    ));

    chrome
        .apply_browser_policy(goat2_contracts::screen_relay::ScreenBrowserPolicy {
            generation: 2,
            agent_access: true,
            blocked_browser_hosts: vec!["bank.example".to_owned(), "portal.test".to_owned()],
            capture_redaction: None,
        })
        .await;
    assert!(closed_tabs.lock().expect("lock").contains(&301));
    assert!(detached_tabs.lock().expect("lock").contains(&302));
    assert!(!closed_tabs.lock().expect("lock").contains(&302));

    let _ = stop_tx.send(());
    let _ = ext_task.await;
    broker.shutdown().await;
}

#[tokio::test]
async fn review_r1_p1_2_external_only_direct_cdp_port_never_launches_headless_on_disconnect() {
    use crate::direct_cdp::browser::Browser;
    use crate::direct_cdp::egress::AgentPolicy;
    use crate::direct_cdp::lifecycle::HeadlessChromiumLifecycle;
    use crate::direct_cdp::port::{DirectCdpConfig, DirectCdpTabPort};
    use crate::direct_cdp::transport::{CdpError, CdpTarget, CdpTransport};

    struct ClosedTransport;
    #[async_trait]
    impl CdpTransport for ClosedTransport {
        async fn call(
            &self,
            _target: &CdpTarget,
            _method: &str,
            _params: Value,
            _deadline: Instant,
        ) -> Result<Value, CdpError> {
            Err(CdpError::Closed)
        }
        fn is_closed(&self) -> bool {
            true
        }
        async fn close(&self) {}
    }

    let transport: Arc<dyn CdpTransport> = Arc::new(ClosedTransport);
    let lifecycle = Arc::new(HeadlessChromiumLifecycle::new(transport.clone()));
    let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let browser = Browser::from_external_transport(
        transport,
        lifecycle,
        rx,
        Arc::new(AgentPolicy::default),
        false,
        "chrome".to_owned(),
        (8, 32),
    );
    let port = DirectCdpTabPort::from_browser(
        browser,
        DirectCdpConfig::for_host(None, None),
        goat2_contracts::screen_relay::ScreenBrowserPolicy {
            generation: 1,
            agent_access: true,
            blocked_browser_hosts: Vec::new(),
            capture_redaction: None,
        },
    )
    .await;

    let tk = ScreenRelayThreadKey::new("local:thr-p1-2").expect("key");
    let tab_ref = goat2_contracts::screen_relay::ScreenTabRef {
        thread_id: ThreadId::new("local:thr-p1-2"),
        tab_id: ScreenRelayTabId::new("chrome:1").expect("id"),
        generation: 1,
    };
    let read_res = port
        .send(
            &tk,
            ScreenTabRequest::Status {
                tab_ref: tab_ref.clone(),
            },
            Instant::now() + Duration::from_secs(2),
            &[],
        )
        .await;
    assert!(matches!(
        read_res,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::Disconnected,
            ..
        })
    ));

    let write_res = port
        .send(
            &tk,
            ScreenTabRequest::Click {
                tab_ref,
                target: ScreenTabTarget::Selector {
                    selector: goat2_contracts::screen_relay::ScreenRelaySelector::new("button")
                        .expect("sel"),
                },
                button: None,
                count: None,
                modifiers: None,
                timeout_ms: None,
                checked: None,
            },
            Instant::now() + Duration::from_secs(2),
            &[],
        )
        .await;
    assert!(matches!(
        write_res,
        TabSend::Answered(ScreenTabOutcome::Unknown {
            reason: ScreenTabUnknownReason::LostChannel,
        })
    ));
}

#[tokio::test]
async fn review_r1_p1_3_routing_tab_port_forwards_upload_roots_to_external_engine() {
    use std::path::PathBuf;

    struct UploadSpyExternal {
        seen_roots: Mutex<Vec<Vec<PathBuf>>>,
    }
    #[async_trait]
    impl ExternalTabEngine for UploadSpyExternal {
        fn engine(&self) -> BrowserEngine {
            BrowserEngine::Chrome
        }
        async fn diagnose(&self) -> goat2_contracts::EngineDiagnosis {
            goat2_contracts::EngineDiagnosis {
                device: "mac".to_owned(),
                engine: BrowserEngine::Chrome,
                state: EngineDiagnosisState::Ready,
                next_step: None,
                checked_at: "2026-12-11T00:00:00Z".to_owned(),
            }
        }
        async fn send(
            &self,
            thread_key: &ScreenRelayThreadKey,
            request: ScreenTabRequest,
            deadline: Instant,
        ) -> TabSend {
            self.send_with_upload_roots(thread_key, request, deadline, &[])
                .await
        }
        async fn send_with_upload_roots(
            &self,
            thread_key: &ScreenRelayThreadKey,
            request: ScreenTabRequest,
            _deadline: Instant,
            upload_roots: &[PathBuf],
        ) -> TabSend {
            self.seen_roots
                .lock()
                .expect("lock")
                .push(upload_roots.to_vec());
            match request {
                ScreenTabRequest::OpenInEngine { .. } => TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: Some(goat2_contracts::screen_relay::ScreenTabRef {
                        thread_id: ThreadId::new(thread_key.as_str()),
                        tab_id: ScreenRelayTabId::new("chrome:spy:1").expect("id"),
                        generation: 1,
                    }),
                    value: None,
                    truncated: false,
                    receipt: None,
                }),
                _ => TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: None,
                    value: None,
                    truncated: false,
                    receipt: None,
                }),
            }
        }
    }

    let spy = Arc::new(UploadSpyExternal {
        seen_roots: Mutex::new(Vec::new()),
    });
    let router = RoutingTabPort::new(
        SpyBuiltinPort::new(),
        vec![spy.clone()],
        EngineSelection::Default,
        "mac",
    );
    router.set_chrome_authorizer(Arc::new(
        crate::screen::engines::chrome_authorizer::TestChromeAuthorizer,
    ));
    let thread = ThreadId::new("thr-p1-3");
    let deadline = Instant::now() + Duration::from_secs(2);
    let opened = router
        .send(
            &thread,
            ScreenTabRequest::OpenInEngine {
                url: ScreenRelayUrl::new("https://example.test/upload").expect("url"),
                engine: BrowserEngine::Chrome,
                profile: None,
            },
            deadline,
        )
        .await;
    let tab_ref = match opened {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(r), ..
        }) => r,
        other => panic!("expected Ok open, got {other:?}"),
    };
    let root = PathBuf::from("/tmp/authorized-upload-root");
    let _ = router
        .send_with_upload_roots(
            &thread,
            ScreenTabRequest::Upload {
                tab_ref,
                target: ScreenTabTarget::Selector {
                    selector: goat2_contracts::screen_relay::ScreenRelaySelector::new(
                        "input[type=file]",
                    )
                    .expect("sel"),
                },
                files: vec![
                    goat2_contracts::screen_relay::ScreenRelayFilePath::new(
                        "/tmp/authorized-upload-root/doc.txt",
                    )
                    .expect("path"),
                ],
            },
            deadline,
            std::slice::from_ref(&root),
        )
        .await;
    let recorded = spy.seen_roots.lock().expect("lock").clone();
    assert_eq!(recorded.last(), Some(&vec![root]));
}

/// Two threads can name the same Chrome tab. The one driving it keeps it until its turn ends.
#[tokio::test]
async fn a_chrome_tab_one_thread_drives_is_refused_to_another_until_its_turn_ends() {
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "2.0.0").expect("start broker");
    let (mut stream, _) = connect_fake_extension(tmp.path(), INSTANCE_WORK, "Work").await;
    let claims = Arc::new(Mutex::new(0u32));
    let counted = claims.clone();
    let extension = tokio::spawn(async move {
        while let Ok(bytes) = read_frame_async(&mut stream, MAX_HOST_FRAME_BYTES).await {
            let msg: Value = serde_json::from_slice(&bytes).expect("json");
            if msg["t"] != "lifecycle.req" {
                continue;
            }
            let mut result = json!({});
            let mut ok = true;
            if msg["op"] == "claim_user_tab" {
                *counted.lock().expect("lock") += 1;
                // Tab 9 is gone: claiming it fails.
                ok = msg["payload"]["externalTabId"] != 9;
                result = json!({
                    "externalTabId": msg["payload"]["externalTabId"], "windowId": 1,
                    "url": "https://portal.test/user", "title": "User Tab", "agentOwned": false
                });
            }
            let mut answer = json!({ "v": PROTOCOL_VERSION, "t": "lifecycle.res", "reqId": msg["reqId"], "ok": ok });
            if ok {
                answer["result"] = result;
            } else {
                answer["error"] =
                    json!({"code": "tab_closed", "message": "gone", "nothingSent": true});
            }
            let bytes = serde_json::to_vec(&answer).expect("ser");
            if write_frame_async(&mut stream, &bytes, MAX_CLIENT_FRAME_BYTES)
                .await
                .is_err()
            {
                break;
            }
        }
    });
    let engine = ChromeExtensionEngine::new("dev", Some(broker.handle()), None);
    let (first, second) = (
        ScreenRelayThreadKey::new("local:thr-one").expect("key"),
        ScreenRelayThreadKey::new("local:thr-two").expect("key"),
    );
    let claim = async |thread: &ScreenRelayThreadKey, tab: &str| {
        let sent = engine
            .handle_claim_external(
                thread,
                tab,
                None,
                None,
                None,
                Instant::now() + Duration::from_secs(5),
            )
            .await;
        match sent {
            TabSend::Answered(ScreenTabOutcome::Ok { .. }) => "ok".to_owned(),
            TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
                reason.as_str().to_owned()
            }
            other => panic!("unexpected {other:?}"),
        }
    };
    assert_eq!(claim(&first, "7").await, "ok");
    assert_eq!(claim(&second, "7").await, "presence_lease_conflict");
    assert_eq!(*claims.lock().expect("lock"), 1, "Chrome was not asked");
    assert_eq!(claim(&first, "7").await, "ok", "its own tab again");
    engine.notify_turn_ended(&first).await;
    assert_eq!(claim(&second, "7").await, "ok");

    // A person took the tab over in the second thread's live view and only watches: their lease has
    // run out, their hold has not.
    let runtimes: Vec<_> = engine
        .runtimes
        .lock()
        .await
        .iter()
        .map(|(key, runtime)| (key.clone(), runtime.clone()))
        .collect();
    let (profile, runtime) = &runtimes[0];
    let tab_id = super::format_tab_id(profile, 7);
    engine.notify_turn_ended(&second).await;
    let held = |on: bool| {
        runtime
            .browser
            .with_tab(&tab_id, |t| t.live.active = on)
            .expect("claimed tab")
    };
    let asked = *claims.lock().expect("lock");
    held(true);
    assert_eq!(claim(&first, "7").await, "user_in_control");
    assert_eq!(*claims.lock().expect("lock"), asked, "Chrome was not asked");
    held(false);
    assert_eq!(claim(&first, "7").await, "ok");

    // A claim that fails leaves no lease behind.
    assert_eq!(claim(&first, "9").await, "tab_closed");
    assert_eq!(claim(&second, "9").await, "tab_closed");

    broker.shutdown().await;
    extension.abort();
}

#[test]
fn a_gap_is_announced_before_the_missed_states_are_replayed() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let removed = |profile: &str| ChromeBridgeEvent::TabRemoved {
        profile_key: profile.to_owned(),
        tab_id: 7,
    };
    let gap = || BridgeDelivery::Gap {
        missed: 3,
        replay: vec![removed("chrome:work")],
    };
    assert!(forward_delivery("chrome:work", gap(), &tx));
    assert!(matches!(
        rx.try_recv(),
        Ok(TransportEvent::EventsLost { missed: 3 })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(TransportEvent::TabRemoved { external_tab_id: 7 })
    ));
    // Another profile's event is skipped without ending the bridge.
    let other = BridgeDelivery::Event(removed("chrome:home"));
    assert!(forward_delivery("chrome:work", other, &tx));
    assert!(rx.try_recv().is_err());
    drop(rx);
    assert!(!forward_delivery("chrome:work", gap(), &tx));
}
