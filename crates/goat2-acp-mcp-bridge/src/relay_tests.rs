use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use super::*;

fn http_reply(stream: &mut TcpStream, status: &str, headers: &str, body: &str) {
    let len = body.len();
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {len}\r\nConnection: close\r\n\r\n{body}"
    );
    let _ = stream.flush();
}

fn test_relay(endpoint: String) -> HttpRelay {
    let timeouts = HttpTimeouts {
        connect: Duration::from_secs(2),
        request: Duration::from_secs(5),
    };
    HttpRelay::with_timeouts(endpoint, "Bearer token", timeouts)
}

#[tokio::test]
async fn cancelled_request_id_is_never_replayed_after_404_session_reconnect() {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_seen = Arc::clone(&calls);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut seq = 0usize;
        for _ in 0..6 {
            let Ok((mut s, _)) = listener.accept() else {
                break;
            };
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let Ok(n) = s.read(&mut buf) else { break };
            if n == 0 {
                continue;
            }
            let raw = String::from_utf8_lossy(&buf[..n]);
            let body = raw.split("\r\n\r\n").nth(1).unwrap_or("");
            let msg: Value = serde_json::from_str(body.trim()).unwrap_or(Value::Null);
            let id = msg.get("id").cloned().unwrap_or(Value::Null);
            match msg.get("method").and_then(Value::as_str).unwrap_or("") {
                "initialize" => {
                    seq += 1;
                    let r =
                        json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-06-18"}})
                            .to_string();
                    http_reply(
                        &mut s,
                        "200 OK",
                        &format!("Content-Type: application/json\r\nMcp-Session-Id: s{seq}\r\n"),
                        &r,
                    );
                }
                "tools/call" => {
                    calls_seen.fetch_add(1, Ordering::SeqCst);
                    if raw.to_ascii_lowercase().contains("mcp-session-id: s1") {
                        http_reply(&mut s, "404 Not Found", "", "");
                    } else {
                        let r = json!({"jsonrpc":"2.0","id":id,"result":{"ok":true}}).to_string();
                        http_reply(&mut s, "200 OK", "Content-Type: application/json\r\n", &r);
                        break;
                    }
                }
                _ => http_reply(&mut s, "202 Accepted", "", ""),
            }
        }
    });
    let relay = test_relay(endpoint);
    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#;
    relay.send_raw(init, |_| {}).await.expect("init");
    relay.record_cancelled_request_id(&json!(7));
    assert!(relay.is_request_cancelled(&json!(7)) && !relay.is_request_cancelled(&json!("7")));
    let c1 = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"write_file"}}"#;
    let err = relay.send_raw(c1, |_| {}).await.expect_err("cancelled");
    assert_eq!(
        (err.kind, calls.load(Ordering::SeqCst)),
        (ErrorKind::Protocol, 1)
    );
    let mut out = Vec::new();
    let c2 = r#"{"jsonrpc":"2.0","id":"7","method":"tools/call","params":{"name":"read_file"}}"#;
    relay
        .send_raw(c2, |v| out.push(v))
        .await
        .expect("string id replays");
    assert_eq!(out[0]["id"], json!("7"));
    server.join().unwrap();
}

#[tokio::test]
async fn streamable_http_post_sse_terminating_without_resumption_token_fails_immediately() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut buf = [0u8; 2048];
        let _ = s.read(&mut buf);
        let body = "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\n";
        http_reply(
            &mut s,
            "200 OK",
            "Content-Type: text/event-stream\r\n",
            body,
        );
    });
    let relay = test_relay(endpoint);
    let req = r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"deploy"}}"#;
    let err = relay.send_raw(req, |_| {}).await.expect_err("sse fail");
    server.join().unwrap();
    assert_eq!(err.kind, ErrorKind::UnknownOutcome);
    assert!(err.rpc_may_have_started && err.message.contains("resumption token"));
}
