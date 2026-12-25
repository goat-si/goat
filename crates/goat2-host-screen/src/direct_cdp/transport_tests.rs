use super::*;
use std::time::Duration;
use tokio::net::TcpListener;

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

/// Part 4-2 2.7: Accessibility answers are masked at the transport; other domains pass through.
#[test]
fn accessibility_answers_are_masked_at_the_transport() {
    let answer = || {
        json!({"nodes": [{
            "value": {"type": "string", "value": "hunter2"},
            "name": {"type": "string", "value": "PIN \u{2022}\u{2022}\u{2022}\u{2022}"},
            "properties": [{"name": "protected", "value": {"type": "boolean", "value": true}}]
        }]})
    };
    let masked = redact_accessibility_answer("Accessibility.getFullAXTree", answer());
    let node = &masked["nodes"][0];
    assert_ne!(node["value"]["value"], "hunter2");
    let fixed = super::super::redact::FIXED_PASSWORD_MASK;
    assert_eq!(node["value"]["value"], fixed);
    assert_eq!(node["name"]["value"], format!("PIN {fixed}"));
    assert_eq!(
        redact_accessibility_answer("DOM.getDocument", answer()),
        answer()
    );
}

/// The pipes of --remote-debugging-pipe: a zero byte ends each message, however the bytes arrive.
#[cfg(unix)]
#[tokio::test]
async fn a_connection_over_pipes_answers_calls_and_ends_with_the_browser() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let (ours, browser) = tokio::io::duplex(16);
    let (from, to) = tokio::io::split(ours);
    let guard = super::super::stability::WsInstanceGuard::new();
    let (connection, mut events) = CdpConnection::over_pipe_guarded(from, to, guard);
    let browser = tokio::spawn(async move {
        let (from, mut to) = tokio::io::split(browser);
        let mut from = tokio::io::BufReader::new(from);
        to.write_all(b"{\"method\":\"Target.targetCreated\"}\0")
            .await
            .unwrap();
        loop {
            let mut frame = Vec::new();
            from.read_until(0, &mut frame).await.unwrap();
            assert_eq!(frame.pop(), Some(0));
            let call: Value = serde_json::from_slice(&frame).unwrap();
            if call["method"] == "Test.cutOff" {
                to.write_all(b"{\"id\":").await.unwrap();
                return;
            }
            let answer = json!({"id": call["id"], "result": {"echo": call["method"]}});
            to.write_all(format!("{answer}\0").as_bytes())
                .await
                .unwrap();
        }
    });
    for method in ["Browser.getVersion", "Target.getTargets"] {
        let answer = connection.call(None, method, json!({"long": "x".repeat(200)}), soon());
        assert_eq!(answer.await.unwrap(), json!({"echo": method}));
    }
    assert_eq!(events.recv().await.unwrap().method, "Target.targetCreated");
    let cut = connection
        .call(None, "Test.cutOff", json!({}), soon())
        .await;
    assert_eq!(cut, Err(CdpError::Closed));
    browser.await.unwrap();
}

/// A one-connection mock browser: answers every call with its method name echoed, emits one event
/// first, and closes the socket when asked for "Test.hangUp".
async fn mock_browser() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        ws.send(Message::Text(
            json!({"method": "Target.targetCreated", "params": {"targetInfo": {"targetId": "T1"}}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let frame: Value = serde_json::from_str(text.as_str()).unwrap();
            let id = frame["id"].as_u64().unwrap();
            let method = frame["method"].as_str().unwrap().to_owned();
            match method.as_str() {
                "Test.hangUp" => return,
                "Test.silent" => continue,
                "Test.fail" => {
                    ws.send(Message::Text(
                        json!({"id": id, "error": {"code": -32000, "message": "nope"}})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
                }
                _ => {
                    let session = frame.get("sessionId").cloned().unwrap_or(Value::Null);
                    ws.send(Message::Text(
                        json!({"id": id, "result": {"method": method, "session": session}})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
                }
            }
        }
    });
    format!("ws://{addr}/devtools/browser/mock")
}

#[tokio::test]
async fn calls_are_matched_by_id_and_carry_the_session() {
    let url = mock_browser().await;
    let (conn, mut events) = CdpConnection::connect_ws(&url, soon()).await.unwrap();
    let first = events.recv().await.unwrap();
    assert_eq!(first.method, "Target.targetCreated");
    assert_eq!(first.session_id, None);
    let (a, b) = tokio::join!(
        conn.call(None, "Browser.getVersion", json!({}), soon()),
        conn.call(Some("S1"), "Page.enable", json!({}), soon()),
    );
    assert_eq!(a.unwrap()["method"], "Browser.getVersion");
    let b = b.unwrap();
    assert_eq!(b["method"], "Page.enable");
    assert_eq!(b["session"], "S1");
}

#[tokio::test]
async fn protocol_errors_hide_browser_text_in_display() {
    let url = mock_browser().await;
    let (conn, _events) = CdpConnection::connect_ws(&url, soon()).await.unwrap();
    let err = conn
        .call(None, "Test.fail", json!({}), soon())
        .await
        .unwrap_err();
    assert!(matches!(err, CdpError::Protocol { code: -32000, .. }));
    assert!(!err.to_string().contains("nope"));
}

#[tokio::test]
async fn a_silent_call_times_out_and_is_forgotten() {
    let url = mock_browser().await;
    let (conn, _events) = CdpConnection::connect_ws(&url, soon()).await.unwrap();
    let deadline = Instant::now() + Duration::from_millis(100);
    let err = conn
        .call(None, "Test.silent", json!({}), deadline)
        .await
        .unwrap_err();
    assert_eq!(err, CdpError::Timeout);
    assert!(conn.pending.lock().unwrap().is_empty());
    // The connection still works afterwards.
    assert!(
        conn.call(None, "Browser.getVersion", json!({}), soon())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_hang_up_fails_pending_calls_and_marks_closed() {
    let url = mock_browser().await;
    let (conn, _events) = CdpConnection::connect_ws(&url, soon()).await.unwrap();
    let (silent, hang) = tokio::join!(conn.call(None, "Test.silent", json!({}), soon()), async {
        // join! polls the silent call first, so its frame is queued before the hang-up.
        conn.call(None, "Test.hangUp", json!({}), soon()).await
    });
    assert_eq!(silent.unwrap_err(), CdpError::Closed);
    assert_eq!(hang.unwrap_err(), CdpError::Closed);
    tokio::time::timeout(Duration::from_secs(5), conn.closed())
        .await
        .unwrap();
    assert!(conn.is_closed());
    assert_eq!(
        conn.call(None, "Browser.getVersion", json!({}), soon())
            .await
            .unwrap_err(),
        CdpError::Closed
    );
}

#[tokio::test]
async fn only_loopback_ws_endpoints_are_accepted() {
    for url in [
        "wss://127.0.0.1:9222/devtools/browser/x",
        "ws://example.com:9222/devtools/browser/x",
        "ws://10.0.0.1:9222/devtools/browser/x",
        "http://127.0.0.1:9222/",
        "not a url",
    ] {
        assert_eq!(
            CdpConnection::connect_ws(url, soon()).await.unwrap_err(),
            CdpError::Connect,
            "{url}"
        );
    }
}
