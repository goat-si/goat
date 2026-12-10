use super::*;
use std::time::Duration;
use tokio::net::TcpListener;

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(5)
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
        tokio::time::sleep(Duration::from_millis(50)).await;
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

#[tokio::test]
async fn pipe_frames_are_nul_delimited_and_split_across_reads() {
    let (ours, theirs) = tokio::io::duplex(16);
    let (our_read, our_write) = tokio::io::split(ours);
    let (conn, mut events) = CdpConnection::over_pipe(our_read, our_write);
    let (mut their_read, mut their_write) = tokio::io::split(theirs);
    let browser = tokio::spawn(async move {
        // Read the one call frame (up to its NUL), then answer it and send an event, in tiny writes.
        let mut frame = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            their_read.read_exact(&mut byte).await.unwrap();
            if byte[0] == 0 {
                break;
            }
            frame.push(byte[0]);
        }
        let call: Value = serde_json::from_slice(&frame).unwrap();
        let mut out = json!({"method": "Page.loadEventFired", "sessionId": "S9", "params": {}})
            .to_string()
            .into_bytes();
        out.push(0);
        out.extend(
            json!({"id": call["id"], "result": {"ok": true}})
                .to_string()
                .into_bytes(),
        );
        out.push(0);
        for piece in out.chunks(7) {
            their_write.write_all(piece).await.unwrap();
        }
        their_write
    });
    let result = conn
        .call(None, "Page.navigate", json!({"url": "about:blank"}), soon())
        .await;
    assert_eq!(result.unwrap()["ok"], true);
    let event = events.recv().await.unwrap();
    assert_eq!(event.method, "Page.loadEventFired");
    assert_eq!(event.session_id.as_deref(), Some("S9"));
    drop(browser.await.unwrap());
}

#[tokio::test]
async fn an_invalid_pipe_frame_closes_the_connection() {
    let (ours, theirs) = tokio::io::duplex(1024);
    let (our_read, our_write) = tokio::io::split(ours);
    let (conn, _events) = CdpConnection::over_pipe(our_read, our_write);
    let (_their_read, mut their_write) = tokio::io::split(theirs);
    their_write.write_all(b"{not json\0").await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), conn.closed())
        .await
        .unwrap();
    assert!(conn.is_closed());
}
