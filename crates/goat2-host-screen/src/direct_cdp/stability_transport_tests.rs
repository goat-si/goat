//! Fail-first tests for session & transport stability:
//! scoped CallFence, WsInstanceGuard, binary WS UTF-8 frame decoding, `-32001` & Target.crashed
//! single re-attach, DevToolsActivePort TCP probe, 3-state TabLiveness, BrowserOwnership +
//! atomic PID/heartbeat profile lock, and 0-window `newWindow: true` fallback.

use super::browser::{Browser, SessionRole};
use super::egress::AgentPolicy;
use super::guard::LoopbackGrants;
use super::lifecycle::HeadlessChromiumLifecycle;
use super::profile_lock::{
    ProfileLock, ProfileLockError, parse_devtools_active_port, probe_devtools_active_port,
};
use super::socks::{EgressProxy, ProxyConfig};
use super::stability::{
    BrowserOwnership, CallFence, TabLiveness, WsInstanceGuard, create_target_with_window_fallback,
    is_no_window_create_target_error, is_session_not_found_error, probe_tab_liveness,
    reattach_session_once, recover_crashed_target_once,
};
use super::tab::{Context, Controller, TabEntry, TabLifecycleState};
use super::transport::{CdpConnection, CdpError, CdpTarget, CdpTransport};
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

#[tokio::test]
async fn scoped_call_fence_drops_late_commands_while_keeping_ws_alive() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let received_methods = Arc::new(Mutex::new(Vec::<String>::new()));
    let rec_clone = received_methods.clone();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let frame: Value = serde_json::from_str(text.as_str()).unwrap();
            let id = frame["id"].as_u64().unwrap();
            let method = frame["method"].as_str().unwrap().to_owned();
            rec_clone.lock().unwrap().push(method.clone());
            if method == "Test.slow" {
                continue;
            }
            ws.send(Message::Text(
                json!({"id": id, "result": {"ok": method}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        }
    });

    let url = format!("ws://{addr}/devtools/browser/fence");
    let (conn, _events) = CdpConnection::connect_ws(&url, soon()).await.unwrap();

    let fence = CallFence::new();
    fence.cancel();
    assert!(fence.is_cancelled());

    // A late CDP command under a cancelled fence must fail immediately without touching the wire.
    let err = conn
        .call_fenced(
            None,
            "Test.shouldNeverSend",
            json!({}),
            soon(),
            Some(&fence),
        )
        .await
        .unwrap_err();
    assert_eq!(err, CdpError::Timeout);
    assert!(
        !received_methods
            .lock()
            .unwrap()
            .iter()
            .any(|m| m == "Test.shouldNeverSend")
    );

    // Underlying WS socket remains alive for fresh unfenced/new-fence calls.
    let fresh_fence = CallFence::new();
    let ok = conn
        .call_fenced(
            None,
            "Browser.getVersion",
            json!({}),
            soon(),
            Some(&fresh_fence),
        )
        .await
        .unwrap();
    assert_eq!(ok["ok"], "Browser.getVersion");
    assert!(!conn.is_closed());
}

#[test]
fn ws_instance_identity_guard_rejects_stale_socket_events() {
    let guard = WsInstanceGuard::new();
    let ws1 = guard.activate_new();
    assert!(guard.is_current(ws1));
    let ws2 = guard.activate_new();
    assert_ne!(ws1, ws2);
    assert!(!guard.is_current(ws1), "stale WS id must be rejected");
    assert!(guard.is_current(ws2), "current WS id must be accepted");
}

#[tokio::test]
async fn binary_ws_utf8_frame_decoding_handles_valid_multibyte_and_rejects_invalid_utf8() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        // Send a binary UTF-8 CDP event with multi-byte CJK + emoji characters.
        let evt = json!({"method": "Page.frameNavigated", "params": {"title": "한국어🚀"}})
            .to_string()
            .into_bytes();
        ws.send(Message::Binary(evt.into())).await.unwrap();
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let frame: Value = serde_json::from_str(text.as_str()).unwrap();
            let id = frame["id"].as_u64().unwrap();
            let method = frame["method"].as_str().unwrap();
            if method == "Test.badBinary" {
                ws.send(Message::Binary(vec![0xff, 0xfe, 0xfd].into()))
                    .await
                    .unwrap();
                break;
            }
            let reply = json!({"id": id, "result": {"echo": "한글-ok"}})
                .to_string()
                .into_bytes();
            ws.send(Message::Binary(reply.into())).await.unwrap();
        }
    });

    let url = format!("ws://{addr}/devtools/browser/bin");
    let (conn, mut events) = CdpConnection::connect_ws(&url, soon()).await.unwrap();
    let ev = events.recv().await.unwrap();
    assert_eq!(ev.method, "Page.frameNavigated");
    assert_eq!(ev.params["title"], "한국어🚀");

    let res = conn
        .call(None, "Test.binaryOk", json!({}), soon())
        .await
        .unwrap();
    assert_eq!(res["echo"], "한글-ok");

    let err = conn
        .call(None, "Test.badBinary", json!({}), soon())
        .await
        .unwrap_err();
    assert_eq!(err, CdpError::Closed);
}

#[tokio::test]
async fn devtools_active_port_tcp_liveness_check() {
    let dir = tempfile::tempdir().unwrap();
    assert!(parse_devtools_active_port("invalid").is_none());
    assert!(parse_devtools_active_port("9222\n/not-devtools").is_none());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let live_port = listener.local_addr().unwrap().port();
    let parsed = parse_devtools_active_port(&format!("{live_port}\n/devtools/browser/abc-123\n"));
    assert_eq!(
        parsed,
        Some((live_port, "/devtools/browser/abc-123".to_owned()))
    );

    std::fs::write(
        dir.path().join("DevToolsActivePort"),
        format!("{live_port}\n/devtools/browser/abc-123\n"),
    )
    .unwrap();
    let live_url = probe_devtools_active_port(dir.path(), Duration::from_secs(1)).await;
    assert_eq!(
        live_url.as_deref(),
        Some(format!("ws://127.0.0.1:{live_port}/devtools/browser/abc-123").as_str())
    );

    // Drop listener so TCP port is dead -> liveness check MUST return None.
    drop(listener);
    let dead_url = probe_devtools_active_port(dir.path(), Duration::from_millis(300)).await;
    assert!(dead_url.is_none(), "dead port must fail TCP liveness check");
}

#[test]
fn atomic_pid_heartbeat_profile_lock_prevents_collision_and_reclaims_stale() {
    let dir = tempfile::tempdir().unwrap();
    let lock1 = ProfileLock::acquire(dir.path(), Duration::from_secs(30)).unwrap();
    assert!(lock1.lock_path().exists());
    lock1.touch_heartbeat().unwrap();

    // Second acquire while live PID holds lock MUST fail with AlreadyHeld.
    let err = ProfileLock::acquire(dir.path(), Duration::from_secs(30)).unwrap_err();
    assert!(matches!(err, ProfileLockError::AlreadyHeld { .. }));

    // Dropping lock1 cleans up its lockfile.
    let path = lock1.lock_path().to_path_buf();
    drop(lock1);
    assert!(!path.exists(), "dropping ProfileLock must remove lockfile");

    // Stale lock with dead PID / expired heartbeat MUST be atomically reclaimed.
    std::fs::write(
        &path,
        json!({
            "pid": 999_999_999u32,
            "startedAtMs": 1u64,
            "heartbeatMs": 1u64,
            "nonce": "stale-nonce"
        })
        .to_string(),
    )
    .unwrap();
    let reclaimed = ProfileLock::acquire(dir.path(), Duration::from_secs(1)).unwrap();
    assert!(reclaimed.lock_path().exists());
    drop(reclaimed);
    assert!(!path.exists());
}

struct MockStabilityTransport {
    mode: Mutex<String>,
    calls: Mutex<Vec<(CdpTarget, String, Value)>>,
    create_attempts: AtomicUsize,
}

impl MockStabilityTransport {
    fn new(mode: &str) -> Self {
        Self {
            mode: Mutex::new(mode.to_owned()),
            calls: Mutex::new(Vec::new()),
            create_attempts: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl CdpTransport for MockStabilityTransport {
    async fn call(
        &self,
        target: &CdpTarget,
        method: &str,
        params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        self.calls
            .lock()
            .unwrap()
            .push((target.clone(), method.to_owned(), params.clone()));
        let mode = self.mode.lock().unwrap().clone();
        match method {
            "Target.createTarget" => {
                let n = self.create_attempts.fetch_add(1, Ordering::SeqCst);
                if n == 0 && params.get("newWindow").and_then(Value::as_bool) != Some(true) {
                    return Err(CdpError::Protocol {
                        code: -32000,
                        message: "Failed to open a new tab: no browser window".to_owned(),
                    });
                }
                Ok(json!({"targetId": "tgt-new-win"}))
            }
            "Target.getTargetInfo" => match mode.as_str() {
                "alive" => Ok(json!({"targetInfo": {"targetId": "tgt-1", "type": "page"}})),
                "gone" => Err(CdpError::Protocol {
                    code: -32001,
                    message: "No target with given id found".to_owned(),
                }),
                _ => Err(CdpError::Timeout),
            },
            "Target.attachToTarget" => Ok(json!({"sessionId": "sess-reattached"})),
            _ => Ok(json!({})),
        }
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}
}

#[tokio::test]
async fn zero_window_macos_fallback_and_liveness_and_reattach_recovery() {
    assert!(is_session_not_found_error(&CdpError::Protocol {
        code: -32001,
        message: "Session with given id not found.".to_owned()
    }));
    assert!(is_no_window_create_target_error(&CdpError::Protocol {
        code: -32000,
        message: "Failed to open a new tab: no browser window".to_owned()
    }));
    assert_ne!(BrowserOwnership::Managed, BrowserOwnership::External);

    let transport = Arc::new(MockStabilityTransport::new("alive"));
    let created = create_target_with_window_fallback(
        transport.as_ref(),
        "about:blank",
        Some("ctx-1"),
        soon(),
    )
    .await
    .unwrap();
    assert_eq!(created["targetId"], "tgt-new-win");
    assert_eq!(transport.create_attempts.load(Ordering::SeqCst), 2);
    let calls = transport.calls.lock().unwrap().clone();
    assert_eq!(calls[1].2["newWindow"], json!(true));

    // Build browser + tab to test 3-state TabLiveness + single reattach + crash recovery.
    let policy = Arc::new(|| AgentPolicy {
        agent_access: true,
        blocked_hosts: Vec::new(),
        capture_redaction: None,
    });
    let lifecycle = Arc::new(HeadlessChromiumLifecycle::new(transport.clone()));
    let (_tx, rx) = mpsc::unbounded_channel();
    let browser = Browser::from_external_transport(
        transport.clone(),
        lifecycle,
        rx,
        policy.clone(),
        true,
        "st".to_owned(),
        (8, 32),
    );
    let proxy = EgressProxy::start(ProxyConfig {
        allow_loopback: true,
        authorize_loopback: None,
        policy,
        lookup: None,
    })
    .await
    .unwrap();
    let ctx = Arc::new(Context {
        id: "ctx-1".to_owned(),
        thread_key: "thread-1".to_owned(),
        ephemeral: false,
        grants: LoopbackGrants::default(),
        _proxy: Some(proxy),
    });
    {
        let mut state = browser.state.lock().unwrap();
        state
            .sessions
            .insert("sess-old".to_owned(), SessionRole::Tab("tab-1".to_owned()));
        state.tabs.insert(
            "tab-1".to_owned(),
            TabEntry {
                tab_id: "tab-1".to_owned(),
                thread_key: "thread-1".to_owned(),
                generation: 1,
                target_id: "tgt-1".to_owned(),
                session_id: "sess-old".to_owned(),
                external_tab_id: None,
                agent_owned: true,
                lifecycle_state: TabLifecycleState::Attached,
                must_look_again: false,
                frame_sessions: HashMap::new(),
                main_frame_id: "main-1".to_owned(),
                context: ctx,
                url: "https://example.org/".to_owned(),
                title: String::new(),
                loader_id: None,
                nav_phase: "loaded",
                surface_generation: 1,
                doc_generation: 1,
                controller: Controller::Agent,
                live: Default::default(),
                logs: Default::default(),
                network: Default::default(),
                routes: Default::default(),
                downloads: Default::default(),
                uploads: Default::default(),
                popup: None,
                seen_secrets: Vec::new(),
                seen_overflow: false,
                sweep: (false, false),
                needs_fresh_observe: false,
                unknown_effect: false,
                kept: None,
                dialog: None,
                dialog_seq: 0,
                emulation: None,
                world: None,
                pierced_closed_nodes: Default::default(),
                oopif: Default::default(),
                pending_file_chooser: None,
                screenshot_scale: None,
                op_lock: Arc::new(tokio::sync::Mutex::new(())),
                paint_state: Default::default(),
                changed: Arc::new(Notify::new()),
                load_fired: true,
            },
        );
    }

    assert_eq!(
        probe_tab_liveness(&browser, "tab-1", soon()).await,
        TabLiveness::Alive
    );
    *transport.mode.lock().unwrap() = "gone".to_owned();
    assert_eq!(
        probe_tab_liveness(&browser, "tab-1", soon()).await,
        TabLiveness::Gone
    );
    *transport.mode.lock().unwrap() = "timeout".to_owned();
    assert_eq!(
        probe_tab_liveness(&browser, "tab-1", soon()).await,
        TabLiveness::Unknown
    );

    let new_sid = reattach_session_once(&browser, "tab-1", "sess-old", soon())
        .await
        .unwrap();
    assert_eq!(new_sid, "sess-reattached");
    assert_eq!(
        browser.with_tab("tab-1", |t| t.session_id.clone()),
        Some("sess-reattached".to_owned())
    );

    let recovered = recover_crashed_target_once(&browser, "tab-1", soon())
        .await
        .unwrap();
    assert_eq!(recovered, "sess-reattached");
    assert!(
        transport
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|(_, m, _)| m == "Page.reload"),
        "Target.crashed recovery must reload the re-attached session"
    );
    assert!(
        transport
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|(_, m, _)| m == "Emulation.setDeviceMetricsOverride"),
        "reattach must restore viewport emulation"
    );

    // P0 #4: Duplicate in-flight crash recovery returns AlreadyInFlight and must NOT drop the tab.
    browser
        .reattaching_tabs
        .lock()
        .unwrap()
        .insert("tab-1".to_owned());
    let dup = recover_crashed_target_once(&browser, "tab-1", soon()).await;
    assert_eq!(dup, Err(super::stability::ReattachError::AlreadyInFlight));
    assert!(
        browser.with_tab("tab-1", |_| ()).is_some(),
        "AlreadyInFlight must not drop the live tab"
    );
    browser.reattaching_tabs.lock().unwrap().remove("tab-1");
}

#[tokio::test]
async fn shared_ws_instance_guard_suppresses_stale_socket_and_timeout_preserves_siblings() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let frame: Value = serde_json::from_str(text.as_str()).unwrap();
                    let id = frame["id"].as_u64().unwrap();
                    let method = frame["method"].as_str().unwrap().to_owned();
                    if method == "Test.silent" {
                        continue;
                    }
                    ws.send(Message::Text(
                        json!({"id": id, "result": {"ok": method}})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
                }
            });
        }
    });

    let url = format!("ws://{addr}/devtools/browser/shared");
    let shared_guard = WsInstanceGuard::new();
    let (conn1, _ev1) = CdpConnection::connect_ws_guarded(&url, soon(), shared_guard.clone())
        .await
        .unwrap();
    // P1 #5: Single-call deadline timeout on a shared CallFence must NOT cancel sibling calls.
    let fence = CallFence::new();
    let short_deadline = Instant::now() + Duration::from_millis(40);
    let (timed_out, sibling) = tokio::join!(
        conn1.call_fenced(None, "Test.silent", json!({}), short_deadline, Some(&fence)),
        conn1.call_fenced(None, "Test.fast", json!({}), soon(), Some(&fence)),
    );
    assert_eq!(timed_out.unwrap_err(), CdpError::Timeout);
    assert_eq!(sibling.unwrap()["ok"], "Test.fast");

    // P1 #6 / R2 P0 #1: Closing superseded conn1 must NOT invalidate active conn2 on shared guard.
    let (conn2, _ev2) = CdpConnection::connect_ws_guarded(&url, soon(), shared_guard)
        .await
        .unwrap();
    conn1.close_now();
    assert!(!conn2.is_closed());
    assert_eq!(
        conn2
            .call(None, "Test.activeAfterOldClose", json!({}), soon())
            .await
            .unwrap()["ok"],
        "Test.activeAfterOldClose",
        "active conn2 must still answer CDP calls after superseded conn1.close_now()"
    );
}
