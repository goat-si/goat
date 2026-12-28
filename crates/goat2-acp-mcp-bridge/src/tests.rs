use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
};

#[test]
fn default_timeouts_exceed_slowest_legitimate_mcp_calls() {
    let defaults = HttpTimeouts::default();
    assert_eq!(defaults.connect, Duration::from_secs(10));
    // Must stay safely above thread.wait (60s), screen.run (~62s), and operation.wait (300s).
    assert!(defaults.request > Duration::from_secs(300));
}

#[test]
fn handoff_create_extends_request_timeout_without_aborting_interactive_waits() {
    let relay = HttpRelay::build(
        "http://127.0.0.1:1",
        "Bearer t",
        HttpTimeouts::default(),
        false,
    );
    let normal = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"goat_call","arguments":{"path":"thread.wait","args":{"threadId":"t1","timeoutMs":60000}}}}).to_string();
    assert_eq!(
        relay.effective_request_timeout(&normal),
        DEFAULT_REQUEST_TIMEOUT
    );

    // Default handoff.create (wait omitted) gets 10 min + 30s headroom = 630s.
    let handoff_default = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"goat_call","arguments":{"path":"handoff.create","args":{"label":"API key","reason":"needed","clientRequestId":"k1"}}}}).to_string();
    assert_eq!(
        relay.effective_request_timeout(&handoff_default),
        Duration::from_secs(630)
    );

    // Direct request_secret with explicit timeoutMs gets timeoutMs + 30s (clamped to 3600s + 30s).
    let handoff_custom = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"request_secret","arguments":{"label":"API key","reason":"needed","clientRequestId":"k2","timeoutMs":1_800_000}}}).to_string();
    assert_eq!(
        relay.effective_request_timeout(&handoff_custom),
        Duration::from_secs(1830)
    );
    let handoff_clamped = json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"goat_handoff_create","arguments":{"timeoutMs":9_999_999}}}).to_string();
    assert_eq!(
        relay.effective_request_timeout(&handoff_clamped),
        Duration::from_secs(3630)
    );

    // Non-blocking handoff (wait: false) keeps the standard 330s timeout.
    let handoff_nowait = json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"goat_call","arguments":{"path":"handoff.create","args":{"wait":false}}}}).to_string();
    assert_eq!(
        relay.effective_request_timeout(&handoff_nowait),
        DEFAULT_REQUEST_TIMEOUT
    );

    // An MCP 2026-07-28 subscriptions/listen stream lives as long as the client listens.
    let listen = json!({"jsonrpc":"2.0","id":6,"method":"subscriptions/listen","params":{"notifications":{"resourceSubscriptions":["goat://threads/t1/replies"]}}}).to_string();
    assert_eq!(
        relay.effective_request_timeout(&listen),
        LISTEN_REQUEST_TIMEOUT
    );

    // Explicit caller/env timeout override always wins (for deterministic tests / ops).
    let overridden = HttpRelay::with_timeouts(
        "http://127.0.0.1:1",
        "Bearer t",
        HttpTimeouts {
            connect: Duration::from_secs(5),
            request: Duration::from_millis(250),
        },
    );
    assert_eq!(
        overridden.effective_request_timeout(&handoff_default),
        Duration::from_millis(250)
    );
}

#[tokio::test]
async fn relay_times_out_when_sse_body_stalls_after_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf);
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n"
        );
        let _ = stream.flush();
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
    });

    let relay = HttpRelay::with_timeouts(
        endpoint,
        "Bearer token",
        HttpTimeouts {
            connect: Duration::from_millis(200),
            request: Duration::from_millis(200),
        },
    );
    let err = relay
        .send_raw(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call"}"#, |_| {})
        .await
        .expect_err("stalled SSE body must time out");
    let _ = release_tx.send(());
    server.join().unwrap();
    assert_eq!(err.kind, ErrorKind::UnknownOutcome, "the call had arrived");
    assert!(err.rpc_may_have_started);
    assert!(
        err.message.to_lowercase().contains("timed out"),
        "unexpected error: {}",
        err.message
    );
}
