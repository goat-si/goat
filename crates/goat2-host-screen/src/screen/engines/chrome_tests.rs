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
use tokio::time::Instant;

use super::{ChromeExtensionEngine, parse_external_tab_id};
use crate::chrome_bridge::auth::{
    AuthChallengeFrame, AuthOkFrame, BridgeSecret, HelloFrame, ShimAuthPreamble,
    build_client_auth_response, generate_nonce, read_bridge_secret, verify_server_auth_ok,
};
use crate::chrome_bridge::broker::{ChromeBridgeBroker, now_unix_ms};
use crate::chrome_bridge::framing::{read_frame_async, write_frame_async};
use crate::chrome_bridge::ipc::{IpcStream, connect_ipc};
use crate::chrome_bridge::{
    MAX_CLIENT_FRAME_BYTES, MAX_HOST_FRAME_BYTES, MAX_PRE_AUTH_FRAME_BYTES, PROTOCOL_VERSION,
};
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
