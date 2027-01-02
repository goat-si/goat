// discipline-allow: test-bloat-ratio Socket tests cover relay.rs framing at actual HTTP EOF and truncated SSE responses.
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

#[tokio::test]
async fn sse_response_without_trailing_blank_line_or_newline_is_delivered_at_eof() {
    let cases: [(&str, Option<&str>); 4] = [
        // Single LF without trailing blank line before EOF
        (
            "data: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":\"no-blank-line\"}\n",
            Some("no-blank-line"),
        ),
        // No trailing newline at all before EOF
        (
            "data: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":\"no-newline\"}",
            Some("no-newline"),
        ),
        // Multi-line data: payload without trailing blank line before EOF
        (
            "data: {\"jsonrpc\":\"2.0\",\ndata: \"id\":3,\"result\":\"multiline\"}",
            Some("multiline"),
        ),
        // Truncated/invalid JSON at SSE EOF must fail instead of being silently dropped
        ("data: {\"jsonrpc\":\"2.0\",\"id\":4", None),
    ];

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for (body, _) in cases {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.flush();
        }
    });

    let relay = HttpRelay::with_timeouts(
        endpoint,
        "Bearer token",
        HttpTimeouts {
            connect: Duration::from_secs(2),
            request: Duration::from_secs(5),
        },
    );

    for (idx, (_, expected)) in cases.iter().enumerate() {
        let id = (idx + 1) as i64;
        let req = json!({"jsonrpc":"2.0","id":id,"method":"tools/list"}).to_string();
        let mut received = Vec::new();
        let res = relay.send_raw(&req, |v| received.push(v)).await;
        match expected {
            Some(want) => {
                assert!(res.is_ok(), "case {id} failed: {res:?}");
                assert_eq!(received.len(), 1, "case {id} emitted {received:?}");
                assert_eq!(received[0]["id"], id);
                assert_eq!(received[0]["result"], *want);
            }
            None => {
                let err = res.expect_err("truncated SSE JSON at EOF must fail");
                assert_eq!(err.kind, ErrorKind::Transport, "{err:?}");
                assert!(received.is_empty());
            }
        }
    }
    server.join().unwrap();
}

#[tokio::test]
async fn empty_http_response_for_read_only_request_fails_instead_of_hanging() {
    let responses = [
        // 1: 200 OK 0B JSON for tools/list
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        // 2: 204 No Content for tools/list
        "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n",
        // 3: 202 Accepted for tools/list
        "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        // 4: 200 OK 0B SSE for tools/list
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        // 5: 200 OK SSE with only a notification (no answer for id)
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 56\r\nConnection: close\r\n\r\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/ping\"}\n\n",
        // 6: 200 OK JSON batch missing one answer
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 39\r\nConnection: close\r\n\r\n[{\"jsonrpc\":\"2.0\",\"id\":10,\"result\":{}}]",
        // 7: 202 Accepted for notification must still succeed
        "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ];
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for raw in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(raw.as_bytes());
            let _ = stream.flush();
        }
    });

    let relay = HttpRelay::with_timeouts(
        endpoint,
        "Bearer token",
        HttpTimeouts {
            connect: Duration::from_secs(2),
            request: Duration::from_secs(5),
        },
    );

    // Cases 1..=5: single read-only request must return Transport error (not Ok(()), not UnknownOutcome).
    for id in 1..=5 {
        let req = json!({"jsonrpc":"2.0","id":id,"method":"tools/list"}).to_string();
        let err = relay.send_raw(&req, |_| {}).await.expect_err(&format!(
            "case {id} must not silently succeed with no answer"
        ));
        assert_eq!(err.kind, ErrorKind::Transport, "case {id}: {err:?}");
        assert!(!err.rpc_may_have_started, "case {id}: {err:?}");
    }

    // Case 6: batch of read-only requests where id 11 is unanswered -> error emitted for id 11.
    let batch = json!([
        {"jsonrpc":"2.0","id":10,"method":"tools/list"},
        {"jsonrpc":"2.0","id":11,"method":"resources/list"}
    ])
    .to_string();
    let mut batch_out = Vec::new();
    relay
        .send_raw(&batch, |v| batch_out.push(v))
        .await
        .expect("batch emits per-id error");
    assert!(
        batch_out
            .iter()
            .any(|v| v["id"] == 11 && v.get("error").is_some()),
        "unanswered read-only batch entry must get an error: {batch_out:?}"
    );

    // Case 7: notification receiving 202 Accepted still succeeds cleanly.
    let note = json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string();
    relay
        .send_raw(&note, |_| {})
        .await
        .expect("notification 202 must succeed");

    server.join().unwrap();
}

#[tokio::test]
async fn relay_repairs_safe_tool_args_strips_wrappers_and_rejects_ambiguous_before_dispatch() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (seen_tx, seen_rx) = mpsc::channel::<String>();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap();
        let req = String::from_utf8_lossy(&buf[..n]).into_owned();
        let body = req.split("\r\n\r\n").nth(1).unwrap_or("").to_owned();
        seen_tx.send(body).unwrap();
        let reply = r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#;
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        );
    });

    let relay = HttpRelay::with_timeouts(
        endpoint,
        "Bearer token",
        HttpTimeouts {
            connect: Duration::from_secs(2),
            request: Duration::from_secs(5),
        },
    );

    // 1a. Malformed raw JSON fails closed without touching upstream server.
    let malformed_err = relay.send_raw("{not-json", |_| {}).await.unwrap_err();
    assert_eq!(malformed_err.kind, ErrorKind::Protocol);

    // 1b. Object-typed params.arguments with duplicate keys fails closed locally.
    let dup_obj = r#"{"jsonrpc":"2.0","id":98,"method":"tools/call","params":{"name":"search","arguments":{"q":"a","q":"b"}}}"#;
    let mut dup_out = Vec::new();
    relay.send_raw(dup_obj, |v| dup_out.push(v)).await.unwrap();
    assert_eq!(dup_out[0]["error"]["code"], -32602);
    assert_eq!(dup_out[0]["error"]["data"]["reason"], "duplicate_key");
    assert_eq!(dup_out[0]["error"]["data"]["nothingSent"], true);

    // 1b2. Duplicate "method" smuggling (tools/call shadowed by tools/list) fails closed locally.
    let dup_method = r#"{"jsonrpc":"2.0","id":97,"\u006dethod":"tools/call","method":"tools/list","params":{"name":"search","arguments":{"q":"a"}}}"#;
    let mut dup_method_out = Vec::new();
    relay
        .send_raw(dup_method, |v| dup_method_out.push(v))
        .await
        .unwrap();
    assert_eq!(dup_method_out[0]["error"]["code"], -32602);
    assert_eq!(
        dup_method_out[0]["error"]["data"]["reason"],
        "duplicate_key"
    );
    assert_eq!(dup_method_out[0]["error"]["data"]["nothingSent"], true);

    // 1c. Ambiguous tail fails closed locally without touching upstream server.
    let bad = json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "tools/call",
        "params": {"name": "search", "arguments": r#"{"q":"a"}<parameter name="x">1</parameter>"#}
    })
    .to_string();
    let mut bad_out = Vec::new();
    relay.send_raw(&bad, |v| bad_out.push(v)).await.unwrap();
    assert_eq!(bad_out[0]["error"]["code"], -32602);
    assert_eq!(bad_out[0]["error"]["data"]["reason"], "ambiguous_tail");
    assert_eq!(bad_out[0]["error"]["data"]["nothingSent"], true);

    // 2. Valid leading object + stray delimiter/markup + nested wrapper keys gets repaired & stripped.
    let good = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "search",
            "arguments": r#"{"namespace":"ns","toolName":"search","q":"rust","nested":{"toolName":"inner","k":1}}}</tool_call>"#
        }
    })
    .to_string();
    let mut good_out = Vec::new();
    relay.send_raw(&good, |v| good_out.push(v)).await.unwrap();
    assert_eq!(good_out[0]["result"]["ok"], true);
    let forwarded: Value = serde_json::from_str(&seen_rx.recv().unwrap()).unwrap();
    assert_eq!(
        forwarded["params"]["arguments"],
        json!({"q": "rust", "nested": {"k": 1}})
    );
    server.join().unwrap();
}
