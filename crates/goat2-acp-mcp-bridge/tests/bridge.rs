use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Stdio},
    sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

fn command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_goat2-acp-mcp-bridge"))
}
fn read_request(stream: &mut TcpStream) -> (String, Value) {
    let mut data = Vec::new();
    let mut b = [0; 1];
    while !data.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut b).unwrap();
        data.push(b[0]);
    }
    let headers = String::from_utf8(data).unwrap().to_lowercase();
    let length: usize = headers
        .lines()
        .find_map(|l| l.strip_prefix("content-length: "))
        .unwrap()
        .parse()
        .unwrap();
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    (headers, serde_json::from_slice(&body).unwrap())
}
fn reply(stream: &mut TcpStream, status: &str, headers: &str, body: &str) {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    )
    .unwrap();
}
#[test]
fn real_binary_relays_session_sse_errors_concurrency_and_eof() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let stage = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(Barrier::new(2));
    let server = thread::spawn(move || {
        let mut threads = Vec::new();
        for _ in 0..6 {
            let (mut stream, _) = listener.accept().unwrap();
            let stage = stage.clone();
            let gate = gate.clone();
            threads.push(thread::spawn(move || {
                let (headers, message) = read_request(&mut stream);
                assert!(headers.contains("authorization: bearer test-secret\r\n"));
                let method = message["method"].as_str().unwrap();
                if method == "initialize" {
                    assert_eq!(stage.load(Ordering::SeqCst), 0);
                    stage.store(1, Ordering::SeqCst);
                    reply(&mut stream, "200 OK", "Content-Type: application/json\r\nMcp-Session-Id: session-1\r\n", &json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26"}}).to_string());
                } else {
                    assert!(headers.contains("mcp-session-id: session-1\r\n"));
                    assert!(headers.contains("mcp-protocol-version: 2025-03-26\r\n"));
                    if method == "notifications/initialized" {
                        assert_eq!(stage.swap(2, Ordering::SeqCst), 1);
                        reply(&mut stream, "202 Accepted", "", "");
                    } else {
                        assert_eq!(stage.load(Ordering::SeqCst), 2);
                        match method {
                            "slow" => { gate.wait(); reply(&mut stream, "200 OK", "Content-Type: application/json\r\n", &json!({"jsonrpc":"2.0","id":2,"result":"slow"}).to_string()); }
                            "fast" => { gate.wait(); reply(&mut stream, "200 OK", "Content-Type: text/event-stream; charset=utf-8\r\n", "data: {\"jsonrpc\":\"2.0\",\"method\":\"notice\"}\n\ndata: {\"jsonrpc\":\"2.0\",\"id\":3,\"result\":\"fast\"}\n\n"); }
                            _ => reply(&mut stream, "500 Internal Server Error", "", "failure"),
                        }
                    }
                }
            }));
        }
        for task in threads {
            task.join().unwrap();
        }
    });
    let mut cmd = command();
    cmd.env("GOAT_ACP_MCP_ENDPOINT", endpoint)
        .env("GOAT_ACP_MCP_AUTHORIZATION", "Bearer test-secret")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    assert!(
        cmd.get_args()
            .all(|a| !a.to_string_lossy().contains("test-secret"))
    );
    let mut child = cmd.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    for message in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize"}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"slow"}),
        json!({"jsonrpc":"2.0","id":3,"method":"fast"}),
        json!({"jsonrpc":"2.0","method":"bad-note"}),
        json!({"jsonrpc":"2.0","id":4,"method":"bad"}),
    ] {
        writeln!(input, "{message}").unwrap();
    }
    drop(input);
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    server.join().unwrap();
    let values: Vec<Value> = String::from_utf8(result.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(values.len(), 5);
    assert!(values.iter().any(|v| v["id"] == 2 && v["result"] == "slow"));
    assert!(values.iter().any(|v| v["id"] == 3 && v["result"] == "fast"));
    assert!(values.iter().any(|v| v["method"] == "notice"));
    assert!(
        values.iter().any(|v| v["id"] == 4
            && v["error"]["message"] == "GOAT MCP endpoint responded with HTTP 500.")
    );
}
#[test]
fn missing_environment_exits_two() {
    let out = command()
        .env_remove("GOAT_ACP_MCP_ENDPOINT")
        .env_remove("GOAT_ACP_MCP_AUTHORIZATION")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "acp-mcp-bridge requires GOAT_ACP_MCP_ENDPOINT and GOAT_ACP_MCP_AUTHORIZATION.\n"
    );
}
#[test]
fn bad_and_oversized_lines_are_rejected() {
    let mut child = command()
        .env("GOAT_ACP_MCP_ENDPOINT", "http://127.0.0.1:1")
        .env("GOAT_ACP_MCP_AUTHORIZATION", "token")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "bad json").unwrap();
    input.write_all(&vec![b'x'; 16 * 1024 * 1024 + 1]).unwrap();
    writeln!(input).unwrap();
    drop(input);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let lines: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["error"]["code"], -32700);
    assert_eq!(lines[1]["error"]["code"], -32600);
}

#[test]
fn agent_response_bypasses_open_initialize_stream() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut initialize, _) = listener.accept().unwrap();
        let (_, value) = read_request(&mut initialize);
        assert_eq!(value["method"], "initialize");
        write!(initialize, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
        let event = "data: {\"jsonrpc\":\"2.0\",\"id\":99,\"method\":\"ping\"}\n\n";
        write!(initialize, "{:x}\r\n{}\r\n", event.len(), event).unwrap();
        let (mut response, _) = listener.accept().unwrap();
        let (_, value) = read_request(&mut response);
        assert_eq!(value["id"], 99);
        assert_eq!(value["result"], json!({}));
        reply(&mut response, "202 Accepted", "", "");
        let event = "data: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n\n";
        write!(initialize, "{:x}\r\n{}\r\n0\r\n\r\n", event.len(), event).unwrap();
    });
    let mut child = command()
        .env("GOAT_ACP_MCP_ENDPOINT", endpoint)
        .env("GOAT_ACP_MCP_AUTHORIZATION", "token")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"initialize"})
    )
    .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut first = String::new();
    stdout.read_line(&mut first).unwrap();
    let first: Value = serde_json::from_str(&first).unwrap();
    assert_eq!(first["method"], "ping");
    writeln!(input, "{}", json!({"jsonrpc":"2.0","id":99,"result":{}})).unwrap();
    drop(input);
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).unwrap();
    assert!(child.wait().unwrap().success());
    server.join().unwrap();
    let values: Vec<Value> = rest
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert!(values.iter().any(|v| v["id"] == 1));
}

#[test]
fn transport_failure_replies_to_request() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_request(&mut stream);
    });
    let mut child = command()
        .env("GOAT_ACP_MCP_ENDPOINT", endpoint)
        .env("GOAT_ACP_MCP_AUTHORIZATION", "token")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"jsonrpc":"2.0","id":4,"method":"test"})
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    server.join().unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["id"], 4);
    assert!(
        value["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("GOAT MCP bridge request failed: ")
    );
}

/// A non-SSE response body is bounded like an input line (final review finding 18): an
/// oversized body fails the request instead of growing the bridge without limit.
#[test]
fn oversized_json_response_fails_the_request() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_request(&mut stream);
        let body =
            json!({"jsonrpc":"2.0","id":7,"result":"x".repeat(16 * 1024 * 1024)}).to_string();
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(body.as_bytes());
    });
    let mut child = command()
        .env("GOAT_ACP_MCP_ENDPOINT", endpoint)
        .env("GOAT_ACP_MCP_AUTHORIZATION", "token")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"jsonrpc":"2.0","id":7,"method":"big"})
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    server.join().unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["id"], 7);
    assert!(
        value.get("result").is_none(),
        "an oversized body was relayed"
    );
    assert!(
        value["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("GOAT MCP bridge request failed: ")
    );
}

enum Event {
    Connection(TcpStream),
    Refused,
}

/// At most MAX_CONCURRENT_REQUESTS requests are in flight; one more is refused at once, and a
/// finished request frees its slot without waiting for end of input (v1
/// AcpMcpStdioBridge.ts:500-510 drops finished work; final review finding 18).
#[test]
fn in_flight_requests_are_bounded_and_finished_ones_are_reaped() {
    // goat2_acp_mcp_bridge::MAX_CONCURRENT_REQUESTS
    const LIMIT: usize = 64;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let endpoint = format!("http://{addr}");
    let (events, received) = std::sync::mpsc::channel();
    let accepted = events.clone();
    let acceptor = thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            if accepted.send(Event::Connection(stream)).is_err() {
                return;
            }
        }
    });
    let server = thread::spawn(move || {
        // Hold requests until all LIMIT have arrived AND the test saw the refusal, or until one
        // more than the limit arrived (a broken bound). Waiting for both matters: under load the
        // refusal can be seen before every held request has connected.
        let mut held = Vec::new();
        let mut refused = false;
        while held.len() <= LIMIT && !(refused && held.len() == LIMIT) {
            match received.recv().unwrap() {
                Event::Connection(stream) => held.push(stream),
                Event::Refused => refused = true,
            }
        }
        let forwarded = held.len();
        for mut stream in held {
            let (_, value) = read_request(&mut stream);
            reply(
                &mut stream,
                "200 OK",
                "Content-Type: application/json\r\n",
                &json!({"jsonrpc":"2.0","id":value["id"],"result":"held"}).to_string(),
            );
        }
        let Event::Connection(mut stream) = received.recv().unwrap() else {
            panic!("expected the late request")
        };
        let (_, value) = read_request(&mut stream);
        reply(
            &mut stream,
            "200 OK",
            "Content-Type: application/json\r\n",
            &json!({"jsonrpc":"2.0","id":value["id"],"result":"late"}).to_string(),
        );
        forwarded
    });
    let mut child = command()
        .env("GOAT_ACP_MCP_ENDPOINT", endpoint)
        .env("GOAT_ACP_MCP_AUTHORIZATION", "token")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for id in 1..=LIMIT + 1 {
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":"work"})
        )
        .unwrap();
    }
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let first: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(first["id"], LIMIT + 1, "{first}");
    assert!(first.get("error").is_some(), "{first}");
    events.send(Event::Refused).unwrap();
    for _ in 0..LIMIT {
        line.clear();
        stdout.read_line(&mut line).unwrap();
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["result"], "held", "{value}");
    }
    // Every held request finished: a new one is admitted before input ends.
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","id":1000,"method":"work"})
    )
    .unwrap();
    line.clear();
    stdout.read_line(&mut line).unwrap();
    let late: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(late["id"], 1000);
    assert_eq!(late["result"], "late", "{late}");
    drop(input);
    assert!(child.wait().unwrap().success());
    assert_eq!(server.join().unwrap(), LIMIT);
    // The server is gone, so the acceptor's next hand-off fails and it returns: wake it once and
    // join it, closing the listener.
    drop(events);
    let _ = std::net::TcpStream::connect(addr);
    acceptor.join().unwrap();
}

/// A wedged MCP HTTP server that accepts and reads the request but never replies must not hang
/// the ACP bridge indefinitely; the per-request timeout fails the JSON-RPC call cleanly.
#[test]
fn stalled_http_server_fails_within_configured_request_timeout() {
    use std::sync::mpsc;
    use std::time::Duration;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (req_seen_tx, req_seen_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_request(&mut stream);
        let _ = req_seen_tx.send(());
        // Hold the socket open without replying until the test finishes.
        let _ = release_rx.recv_timeout(Duration::from_secs(10));
    });

    struct ChildGuard(Option<std::process::Child>);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if let Some(mut child) = self.0.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    let mut child = ChildGuard(Some(
        command()
            .env("GOAT_ACP_MCP_ENDPOINT", endpoint)
            .env("GOAT_ACP_MCP_AUTHORIZATION", "token")
            .env("GOAT_ACP_MCP_CONNECT_TIMEOUT_MS", "5000")
            .env("GOAT_ACP_MCP_REQUEST_TIMEOUT_MS", "200")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    ));
    let mut input = child.0.as_mut().unwrap().stdin.take().unwrap();
    let stdout = child.0.as_mut().unwrap().stdout.take().unwrap();
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","id":42,"method":"tools/call"})
    )
    .unwrap();
    input.flush().unwrap();

    // First wait for the bridge process to start and deliver the HTTP request to the server
    // before arming the timeout assertion.
    req_seen_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("bridge never delivered HTTP request to stalled server");

    let (line_tx, line_rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let res = reader.read_line(&mut line).map(|_| line);
        let _ = line_tx.send(res);
    });

    let reply_line = match line_rx.recv_timeout(Duration::from_secs(3)) {
        Ok(Ok(line)) => line,
        Ok(Err(e)) => panic!("stdout read error: {e}"),
        Err(_) => {
            drop(child);
            let _ = release_tx.send(());
            let _ = server.join();
            let _ = reader.join();
            panic!("bridge hung waiting on stalled HTTP server instead of timing out");
        }
    };

    drop(input);
    let _ = release_tx.send(());
    assert!(child.0.take().unwrap().wait().unwrap().success());
    server.join().unwrap();
    reader.join().unwrap();

    let value: Value = serde_json::from_str(&reply_line).unwrap();
    assert_eq!(value["id"], 42, "{value}");
    assert_eq!(value["error"]["code"], -32603, "{value}");
    let message = value["error"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("GOAT MCP bridge request failed: ")
            && message.to_lowercase().contains("timed out"),
        "expected timeout error message, got: {message}"
    );
}

fn read_http_request(stream: &mut TcpStream) -> (String, Option<Value>) {
    let mut data = Vec::new();
    let mut b = [0; 1];
    while !data.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut b).unwrap();
        data.push(b[0]);
    }
    let headers = String::from_utf8(data).unwrap().to_lowercase();
    let length: usize = headers
        .lines()
        .find_map(|l| l.strip_prefix("content-length: "))
        .and_then(|raw| raw.trim().parse().ok())
        .unwrap_or(0);
    if length == 0 {
        return (headers, None);
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    (headers, Some(serde_json::from_slice(&body).unwrap()))
}

#[test]
fn acp_mcp_call_invokes_goat_call_with_args_and_default_empty_object() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        // Two full call lifecycles: initialize -> initialized -> tools/call -> DELETE.
        let mut calls = Vec::new();
        for run in 0..2 {
            let (mut init_stream, _) = listener.accept().unwrap();
            let (headers, msg) = read_http_request(&mut init_stream);
            assert!(headers.contains("authorization: bearer call-secret-123\r\n"));
            let msg = msg.unwrap();
            assert_eq!(msg["method"], "initialize");
            reply(
                &mut init_stream,
                "200 OK",
                &format!("Content-Type: application/json\r\nMcp-Session-Id: sess-{run}\r\n"),
                &json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26"}})
                    .to_string(),
            );

            let (mut note_stream, _) = listener.accept().unwrap();
            let (headers, msg) = read_http_request(&mut note_stream);
            assert!(headers.contains(&format!("mcp-session-id: sess-{run}\r\n")));
            assert!(headers.contains("mcp-protocol-version: 2025-03-26\r\n"));
            assert_eq!(msg.unwrap()["method"], "notifications/initialized");
            reply(&mut note_stream, "202 Accepted", "", "");

            let (mut call_stream, _) = listener.accept().unwrap();
            let (headers, msg) = read_http_request(&mut call_stream);
            assert!(headers.contains(&format!("mcp-session-id: sess-{run}\r\n")));
            let msg = msg.unwrap();
            assert_eq!(msg["method"], "tools/call");
            calls.push(msg["params"].clone());
            let envelope = json!({"status":"ok","value":{"run":run}});
            reply(
                &mut call_stream,
                "200 OK",
                "Content-Type: application/json\r\n",
                &json!({
                    "jsonrpc":"2.0",
                    "id":2,
                    "result":{
                        "content":[{"type":"text","text":envelope.to_string()}],
                        "structuredContent":envelope,
                        "isError":false
                    }
                })
                .to_string(),
            );

            let (mut del_stream, _) = listener.accept().unwrap();
            let (headers, _) = read_http_request(&mut del_stream);
            assert!(headers.starts_with("delete "));
            assert!(headers.contains(&format!("mcp-session-id: sess-{run}\r\n")));
            reply(&mut del_stream, "204 No Content", "", "");
        }
        calls
    });

    // 1. Explicit JSON args
    let out1 = command()
        .args(["acp-mcp-call", "thread.read", r#"{"threadId":"t1"}"#])
        .env("GOAT_ACP_MCP_ENDPOINT", &endpoint)
        .env("GOAT_ACP_MCP_AUTHORIZATION", "Bearer call-secret-123")
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let parsed1: Value = serde_json::from_slice(&out1.stdout).unwrap();
    assert_eq!(parsed1, json!({"status":"ok","value":{"run":0}}));

    // 2. Omitted args default to {}
    let out2 = command()
        .args(["acp-mcp-call", "thread.list"])
        .env("GOAT_ACP_MCP_ENDPOINT", &endpoint)
        .env("GOAT_ACP_MCP_AUTHORIZATION", "Bearer call-secret-123")
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let parsed2: Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(parsed2, json!({"status":"ok","value":{"run":1}}));

    let calls = server.join().unwrap();
    assert_eq!(
        calls[0],
        json!({"name":"goat_call","arguments":{"path":"thread.read","args":{"threadId":"t1"}}})
    );
    assert_eq!(
        calls[1],
        json!({"name":"goat_call","arguments":{"path":"thread.list","args":{}}})
    );
}

#[test]
fn acp_mcp_call_reads_stdin_and_routes_direct_surface_tools() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut calls = Vec::new();
        for _ in 0..2 {
            let (mut s, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut s);
            reply(
                &mut s,
                "200 OK",
                "Content-Type: application/json\r\nMcp-Session-Id: sess-stdin\r\n",
                &json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26"}})
                    .to_string(),
            );
            let (mut s, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut s);
            reply(&mut s, "202 Accepted", "", "");

            let (mut s, _) = listener.accept().unwrap();
            let (_, msg) = read_http_request(&mut s);
            calls.push(msg.unwrap()["params"].clone());
            reply(
                &mut s,
                "200 OK",
                "Content-Type: text/event-stream\r\n",
                "data: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"{\\\"ok\\\":true}\"}]}}\n\n",
            );

            let (mut s, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut s);
            reply(&mut s, "204 No Content", "", "");
        }
        calls
    });

    // Stdin "-" with JSON payload + direct goat_describe routing
    let mut child1 = command()
        .args(["acp-mcp-call", "surface.describe", "-"])
        .env("GOAT_ACP_MCP_ENDPOINT", &endpoint)
        .env("GOAT_ACP_MCP_AUTHORIZATION", "Bearer stdin-secret")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child1
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"query":"threads"}"#)
        .unwrap();
    let out1 = child1.wait_with_output().unwrap();
    assert!(out1.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&out1.stdout).unwrap(),
        json!({"ok": true})
    );

    // Stdin "-" with empty stdin defaults to {} + direct screen.run routing
    let mut child2 = command()
        .args(["acp-mcp-call", "screen.run", "-"])
        .env("GOAT_ACP_MCP_ENDPOINT", &endpoint)
        .env("GOAT_ACP_MCP_AUTHORIZATION", "Bearer stdin-secret")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child2.stdin.take());
    let out2 = child2.wait_with_output().unwrap();
    assert!(out2.status.success());

    let calls = server.join().unwrap();
    assert_eq!(
        calls[0],
        json!({"name":"goat_describe","arguments":{"query":"threads"}})
    );
    assert_eq!(calls[1], json!({"name":"goat_screen_run","arguments":{}}));
}

#[test]
fn acp_mcp_call_errors_never_leak_authorization_header() {
    let secret = "super-secret-acp-bearer-99999";
    let auth = format!("Bearer {secret}");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let secret_clone = secret.to_owned();
    let auth_clone = auth.clone();
    let server = thread::spawn(move || {
        // Case 1: JSON-RPC error echoing the secret
        let (mut s, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut s);
        reply(
            &mut s,
            "200 OK",
            "Content-Type: application/json\r\nMcp-Session-Id: s-err\r\n",
            &json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26"}}).to_string(),
        );
        let (mut s, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut s);
        reply(&mut s, "202 Accepted", "", "");
        let (mut s, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut s);
        reply(
            &mut s,
            "200 OK",
            "Content-Type: application/json\r\n",
            &json!({
                "jsonrpc":"2.0",
                "id":2,
                "error":{"code":-32000,"message":format!("denied header {auth_clone} token {secret_clone}")}
            })
            .to_string(),
        );
        let (mut s, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut s);
        reply(&mut s, "204 No Content", "", "");

        // Case 2: MCP isError: true tool result echoing the secret
        let (mut s, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut s);
        reply(
            &mut s,
            "200 OK",
            "Content-Type: application/json\r\nMcp-Session-Id: s-err-2\r\n",
            &json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26"}}).to_string(),
        );
        let (mut s, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut s);
        reply(&mut s, "202 Accepted", "", "");
        let (mut s, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut s);
        reply(
            &mut s,
            "200 OK",
            "Content-Type: application/json\r\n",
            &json!({
                "jsonrpc":"2.0",
                "id":2,
                "result":{"content":[{"type":"text","text":format!("bad auth {secret_clone}")}],"isError":true}
            })
            .to_string(),
        );
        let (mut s, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut s);
        reply(&mut s, "204 No Content", "", "");
    });

    for _ in 0..2 {
        let out = command()
            .args(["acp-mcp-call", "thread.read", "{}"])
            .env("GOAT_ACP_MCP_ENDPOINT", &endpoint)
            .env("GOAT_ACP_MCP_AUTHORIZATION", &auth)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(
            !stderr.contains(secret) && !stderr.contains(&auth),
            "authorization leaked to stderr: {stderr}"
        );
        assert!(
            stderr.contains("[redacted]"),
            "expected redaction: {stderr}"
        );
    }
    server.join().unwrap();
}

#[test]
fn acp_mcp_call_rejects_missing_env_or_invalid_args() {
    let missing = command()
        .args(["acp-mcp-call", "thread.list"])
        .env_remove("GOAT_ACP_MCP_ENDPOINT")
        .env_remove("GOAT_ACP_MCP_AUTHORIZATION")
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(2));

    let no_path = command()
        .args(["acp-mcp-call"])
        .env("GOAT_ACP_MCP_ENDPOINT", "http://127.0.0.1:1")
        .env("GOAT_ACP_MCP_AUTHORIZATION", "Bearer tok")
        .output()
        .unwrap();
    assert_eq!(no_path.status.code(), Some(2));

    let non_object = command()
        .args(["acp-mcp-call", "thread.list", "[1,2]"])
        .env("GOAT_ACP_MCP_ENDPOINT", "http://127.0.0.1:1")
        .env("GOAT_ACP_MCP_AUTHORIZATION", "Bearer tok")
        .output()
        .unwrap();
    assert_eq!(non_object.status.code(), Some(2));
}

/// Lane goat2_mcp_reply_delivery S2a review round 1 P1: an MCP 2026-07-28 `subscriptions/listen`
/// stream lives long, so it must not hold the bridge's request slots: listens have their own bound
/// (goat2_acp_mcp_bridge::MAX_CONCURRENT_LISTENS), ordinary requests still flow while it is full,
/// a client's `notifications/cancelled` for a listen closes its HTTP stream, and end of input
/// closes the open ones instead of waiting for them.
#[test]
fn listens_have_their_own_bound_close_on_cancel_and_do_not_hold_eof() {
    const LISTENS: usize = 16;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (closed_tx, closed) = std::sync::mpsc::channel::<u64>();
    let server = thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let (_, value) = read_request(&mut stream);
            if value["method"] == "stop" {
                return;
            }
            if value["method"] == "subscriptions/listen" {
                let id = value["id"].as_u64().unwrap();
                let ack = json!({"jsonrpc":"2.0","method":"notifications/subscriptions/acknowledged","params":{"id":id}});
                let event = format!("data: {ack}\n\n");
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{event}\r\n",
                    event.len()
                )
                .unwrap();
                let closed_tx = closed_tx.clone();
                // Held open; report when the bridge closes it.
                thread::spawn(move || {
                    let mut sink = [0u8; 64];
                    while matches!(stream.read(&mut sink), Ok(n) if n > 0) {}
                    let _ = closed_tx.send(id);
                });
            } else {
                reply(
                    &mut stream,
                    "200 OK",
                    "Content-Type: application/json\r\n",
                    &json!({"jsonrpc":"2.0","id":value["id"],"result":"ok"}).to_string(),
                );
            }
        }
    });
    let mut child = command()
        .env("GOAT_ACP_MCP_ENDPOINT", format!("http://{addr}"))
        .env("GOAT_ACP_MCP_AUTHORIZATION", "token")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut next = || {
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    let listen = |id: usize| json!({"jsonrpc":"2.0","id":id,"method":"subscriptions/listen","params":{"notifications":{"resourceSubscriptions":["goat://threads/t/replies"]}}});
    for id in 1..=LISTENS {
        writeln!(input, "{}", listen(id)).unwrap();
        assert_eq!(next()["method"], "notifications/subscriptions/acknowledged");
    }
    // The listen bound is full: one more listen is refused, an ordinary request still runs.
    writeln!(input, "{}", listen(100)).unwrap();
    let refused = next();
    assert_eq!(refused["id"], 100, "{refused}");
    assert!(refused.get("error").is_some(), "{refused}");
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","id":200,"method":"work"})
    )
    .unwrap();
    assert_eq!(next()["result"], "ok");
    // Cancelling listen 3 closes its HTTP stream.
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3}})
    )
    .unwrap();
    assert_eq!(
        closed.recv_timeout(std::time::Duration::from_secs(10)),
        Ok(3),
        "a cancelled listen keeps its stream open"
    );
    // End of input: the bridge closes the other listens and exits at once.
    drop(input);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("the bridge waited for open listens at end of input");
        }
        thread::sleep(std::time::Duration::from_millis(20));
    };
    assert!(status.success());
    let mut rest: Vec<u64> = (0..LISTENS - 1)
        .map(|_| {
            closed
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap()
        })
        .collect();
    rest.sort_unstable();
    assert_eq!(
        rest,
        (1..=LISTENS as u64)
            .filter(|id| *id != 3)
            .collect::<Vec<_>>()
    );
    let mut stop = TcpStream::connect(addr).unwrap();
    let body = json!({"jsonrpc":"2.0","id":0,"method":"stop"}).to_string();
    write!(
        stop,
        "POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    server.join().unwrap();
}

/// The files a bridge keeps in its ready folder while the agent holds GOAT's tools.
fn ready_files(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir).unwrap().count()
}

#[test]
fn the_ready_file_follows_a_delivered_tool_list_until_stdin_closes() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for result in [
            json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}),
            json!({"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"not yet"}}),
            json!({"jsonrpc":"2.0","id":3,"result":{"tools":[{"name":"goat_call"}]}}),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            reply(
                &mut stream,
                "200 OK",
                "Content-Type: application/json\r\n",
                &result.to_string(),
            );
        }
    });
    let ready = tempfile::tempdir().unwrap();
    let mut child = command()
        .env("GOAT_ACP_MCP_ENDPOINT", &endpoint)
        .env("GOAT_ACP_MCP_AUTHORIZATION", "Bearer test-secret")
        .env("GOAT_ACP_MCP_READY_DIR", ready.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut ask = |id: u64, method: &str| {
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":method})
        )
        .unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["id"], id);
    };
    ask(1, "initialize");
    ask(2, "tools/list");
    assert_eq!(ready_files(ready.path()), 0, "no tools were delivered yet");
    ask(3, "tools/list");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while ready_files(ready.path()) == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the delivered tool list never became visible"
        );
        // discipline-allow: test-fixed-sleep polls another process's file, bounded by 10 s
        thread::sleep(std::time::Duration::from_millis(5));
    }
    drop(stdin);
    assert!(child.wait().unwrap().success());
    assert_eq!(ready_files(ready.path()), 0, "the agent closed the bridge");
    server.join().unwrap();
}
