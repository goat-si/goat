async fn next_sse_json(
    response: &mut reqwest::Response,
    buf: &mut String,
    timeout: std::time::Duration,
) -> Option<Value> {
    tokio::time::timeout(timeout, async {
        loop {
            if let Some(pos) = buf.find("\n\n") {
                let block = buf[..pos].to_owned();
                buf.drain(..pos + 2);
                let data: String = block
                    .lines()
                    .filter_map(|line| line.strip_prefix("data:"))
                    .map(str::trim_start)
                    .collect::<Vec<_>>()
                    .join("\n");
                if !data.is_empty() {
                    return Some(serde_json::from_str::<Value>(&data).expect("SSE JSON"));
                }
                continue;
            }
            match response.chunk().await.expect("SSE chunk") {
                Some(bytes) => buf.push_str(&String::from_utf8_lossy(&bytes)),
                None => return None,
            }
        }
    })
    .await
    .expect("SSE message or EOF within timeout")
}

#[tokio::test]
async fn read_resource_redacts_client_tokens_in_reply_and_error() {
    let host = Arc::new(Fake::default());
    let bearer_secret = format!("{}_{}", "goat_mcp", "LeakCheckSecretToken1234567890ab");
    let client_grant = crate::auth::ClientTokenGrant {
        token_id: "tok_redact".to_owned(),
        label: "RedactTest".to_owned(),
        mode: crate::auth::ClientTokenMode::ReadOnly,
        scopes: vec![crate::auth::SCOPE_ORCHESTRATION_READ.to_owned()],
    };
    host.outside_tokens
        .lock()
        .unwrap()
        .insert(bearer_secret.clone(), client_grant);

    let app = router_with_challenge_store(
        host.clone(),
        Arc::new(crate::http_guard::McpChallengeStore::new()),
        false,
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let client = reqwest::Client::new();
    let url = format!("http://{addr}/mcp");

    // 1. Ok payload with raw bearer token in `replyText` must be redacted.
    *host.replies_read_response.lock().unwrap() = Some(SurfaceResult::ok(json!({
        "threadId": "t-redact",
        "running": false,
        "lastReply": {
            "replyText": format!("echoed bearer: {bearer_secret}")
        }
    })));
    let ok_res: Value = client
        .post(&url)
        .bearer_auth(&bearer_secret)
        .header("accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "resources/read",
            "params": { "uri": "goat://threads/t-redact/replies" }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ok_text = ok_res["result"]["contents"][0]["text"]
        .as_str()
        .expect("resources/read text");
    assert!(
        !ok_text.contains(&bearer_secret),
        "raw client token leaked via resources/read Ok payload: {ok_text}"
    );
    assert!(
        ok_text.contains("[REDACTED]"),
        "expected [REDACTED] placeholder in resources/read Ok payload: {ok_text}"
    );

    // The read passes the same screen as the tool of that name.
    assert_eq!(
        *host.screened.lock().unwrap(),
        [(
            "thread.replies_read".to_owned(),
            json!({"threadId": "t-redact"})
        )]
    );

    // 2. Error message echoing raw bearer token must also be redacted.
    *host.replies_read_response.lock().unwrap() = Some(SurfaceResult::err(
        ErrorCode::Internal,
        "read_failed",
        format!("cannot read with token {bearer_secret}"),
        false,
    ));
    let err_res: Value = client
        .post(&url)
        .bearer_auth(&bearer_secret)
        .header("accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "resources/read",
            "params": { "uri": "goat://threads/t-redact/replies" }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let err_msg = err_res["error"]["message"]
        .as_str()
        .expect("resources/read error message");
    assert!(
        !err_msg.contains(&bearer_secret),
        "raw client token leaked via resources/read Error message: {err_msg}"
    );
    assert!(
        err_msg.contains("[REDACTED]"),
        "expected [REDACTED] placeholder in resources/read Error message: {err_msg}"
    );

    srv.abort();
}

#[tokio::test]
async fn listen_terminates_on_token_revocation_and_enforces_concurrency_cap_and_drop_cleanup() {
    let host = Arc::new(Fake::default());
    let tok_a = format!("{}_{}", "goat_mcp", "ListenRevokeTokenA1234567890abcd");
    let tok_b = format!("{}_{}", "goat_mcp", "ListenCapTokenB1234567890abcdefg");
    host.outside_tokens.lock().unwrap().insert(
        tok_a.clone(),
        crate::auth::ClientTokenGrant {
            token_id: "tok_listen_a".to_owned(),
            label: "ListenA".to_owned(),
            mode: crate::auth::ClientTokenMode::ReadOnly,
            scopes: vec![crate::auth::SCOPE_ORCHESTRATION_READ.to_owned()],
        },
    );
    host.outside_tokens.lock().unwrap().insert(
        tok_b.clone(),
        crate::auth::ClientTokenGrant {
            token_id: "tok_listen_b".to_owned(),
            label: "ListenB".to_owned(),
            mode: crate::auth::ClientTokenMode::ReadOnly,
            scopes: vec![crate::auth::SCOPE_ORCHESTRATION_READ.to_owned()],
        },
    );

    let app = router_with_challenge_store(
        host.clone(),
        Arc::new(crate::http_guard::McpChallengeStore::new()),
        false,
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let client = reqwest::Client::new();
    let url = format!("http://{addr}/mcp");

    let open_listen = |token: String, id: u64, uri: String| {
        let client = client.clone();
        let url = url.clone();
        async move {
            client
                .post(&url)
                .bearer_auth(&token)
                .header("accept", "application/json, text/event-stream")
                .header("mcp-protocol-version", "2026-07-28")
                .header("mcp-method", "subscriptions/listen")
                .json(&json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "subscriptions/listen",
                    "params": {
                        "_meta": {
                            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                            "io.modelcontextprotocol/clientCapabilities": {}
                        },
                        "notifications": {
                            "resourceSubscriptions": [uri]
                        }
                    }
                }))
                .send()
                .await
                .expect("POST subscriptions/listen")
        }
    };

    // 1. Revoking an active outside client token must terminate its live listen stream promptly.
    let mut resp_a = open_listen(
        tok_a.clone(),
        10,
        "goat://threads/t-revoke/replies".to_owned(),
    )
    .await;
    assert_eq!(resp_a.status(), reqwest::StatusCode::OK);
    let mut buf_a = String::new();
    let ack = next_sse_json(&mut resp_a, &mut buf_a, std::time::Duration::from_secs(3))
        .await
        .expect("ack");
    assert_eq!(ack["method"], "notifications/subscriptions/acknowledged");
    let initial = next_sse_json(&mut resp_a, &mut buf_a, std::time::Duration::from_secs(3))
        .await
        .expect("initial invalidation");
    assert_eq!(initial["method"], "notifications/resources/updated");

    // Revoke tok_listen_a while stream is open.
    host.revoked_outside_tokens
        .lock()
        .unwrap()
        .insert("tok_listen_a".to_owned());

    // Stream must terminate with a JSON-RPC error promptly (within 2s) and emit no updates.
    let terminated = next_sse_json(&mut resp_a, &mut buf_a, std::time::Duration::from_secs(2))
        .await
        .expect("revocation error response on SSE stream");
    assert!(
        terminated.get("error").is_some(),
        "expected JSON-RPC error terminating revoked listen stream, got: {terminated}"
    );
    let eof = next_sse_json(&mut resp_a, &mut buf_a, std::time::Duration::from_secs(2)).await;
    assert!(
        eof.is_none(),
        "SSE stream must close after revocation error"
    );

    // Upstream watch channel must also be closed (no leaked forwarder holding rx).
    let sender_a = host.replies_watch_senders.lock().unwrap()[0].clone();
    tokio::time::timeout(std::time::Duration::from_secs(2), sender_a.closed())
        .await
        .expect("upstream watch receiver must drop after revocation");

    // 2. Per-caller concurrency cap (4): 4 concurrent streams open, 5th is rejected with MCP error.
    let mut active_streams = Vec::new();
    for idx in 0..4u64 {
        let mut resp = open_listen(
            tok_b.clone(),
            20 + idx,
            format!("goat://threads/t-cap-{idx}/replies"),
        )
        .await;
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let mut buf = String::new();
        let ack = next_sse_json(&mut resp, &mut buf, std::time::Duration::from_secs(3))
            .await
            .expect("ack");
        assert_eq!(ack["method"], "notifications/subscriptions/acknowledged");
        let init = next_sse_json(&mut resp, &mut buf, std::time::Duration::from_secs(3))
            .await
            .expect("initial update");
        assert_eq!(init["method"], "notifications/resources/updated");
        active_streams.push((resp, buf));
    }

    // 5th concurrent stream for tok_b must be rejected with an error.
    let mut resp_5th = open_listen(
        tok_b.clone(),
        25,
        "goat://threads/t-cap-5/replies".to_owned(),
    )
    .await;
    let mut buf_5th = String::new();
    let msg1 = next_sse_json(
        &mut resp_5th,
        &mut buf_5th,
        std::time::Duration::from_secs(3),
    )
    .await
    .expect("5th stream first SSE frame");
    let err_5th = if msg1["method"] == "notifications/subscriptions/acknowledged" {
        next_sse_json(
            &mut resp_5th,
            &mut buf_5th,
            std::time::Duration::from_secs(3),
        )
        .await
        .expect("5th stream error frame")
    } else {
        msg1
    };
    assert!(
        err_5th.get("error").is_some(),
        "5th concurrent listen session for same client must fail with MCP error, got: {err_5th}"
    );

    // 3. Dropping one active stream releases its slot (RAII) AND closes its upstream watch receiver.
    let dropped_sender = host.replies_watch_senders.lock().unwrap()[1].clone();
    drop(active_streams.remove(0));
    tokio::time::timeout(std::time::Duration::from_secs(2), dropped_sender.closed())
        .await
        .expect("dropping active listen stream must abort/drop upstream watch receiver");

    // Give the server a brief moment to run Drop on ListenSessionGuard after TCP FIN.
    let mut reopened = None;
    for attempt in 0..20 {
        let mut resp = open_listen(
            tok_b.clone(),
            30 + attempt,
            "goat://threads/t-cap-reopen/replies".to_owned(),
        )
        .await;
        let mut buf = String::new();
        let m1 = next_sse_json(&mut resp, &mut buf, std::time::Duration::from_secs(3))
            .await
            .expect("reopen frame 1");
        let m2 = next_sse_json(&mut resp, &mut buf, std::time::Duration::from_secs(3))
            .await
            .expect("reopen frame 2");
        if m1["method"] == "notifications/subscriptions/acknowledged"
            && m2["method"] == "notifications/resources/updated"
        {
            reopened = Some((resp, buf));
            break;
        }
        // discipline-allow: test-fixed-sleep bounded retry until the listener slot is released
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        reopened.is_some(),
        "dropping one active listen session must release its concurrency slot"
    );

    drop(reopened);
    drop(active_streams);
    srv.abort();
}

#[test]
fn listen_session_tracker_enforces_host_wide_cap_and_releases_on_drop() {
    let tracker = Arc::new(ListenSessionTracker::default());
    let mut guards = Vec::new();
    // 16 distinct clients x 4 sessions each = 64 host-wide cap.
    for client_idx in 0..16 {
        let key = format!("client:tok_{client_idx}");
        for _ in 0..MAX_LISTEN_SESSIONS_PER_CALLER {
            guards.push(
                tracker
                    .try_acquire(key.clone())
                    .expect("within per-client and host-wide caps"),
            );
        }
        assert!(
            tracker.try_acquire(key).is_err(),
            "per-client cap must reject 5th concurrent session"
        );
    }
    assert_eq!(guards.len(), MAX_LISTEN_SESSIONS_HOST);
    // 17th distinct client must be rejected by the host-wide cap.
    let err = tracker
        .try_acquire("client:tok_overflow".to_owned())
        .err()
        .expect("host-wide cap must reject 65th concurrent session");
    assert!(
        err.message.contains("host"),
        "expected host-wide limit message, got: {}",
        err.message
    );
    // Dropping one guard releases both its per-caller and host-wide slot.
    guards.pop();
    let recovered = tracker
        .try_acquire("client:tok_overflow".to_owned())
        .expect("dropping a guard must free host-wide capacity");
    drop(recovered);
    drop(guards);
    let counts = tracker.counts.lock().unwrap();
    assert_eq!(counts.total, 0);
    assert!(counts.per_caller.is_empty());
}

#[tokio::test]
async fn goat_call_and_goat_screen_run_both_return_inline_image_blocks() {
    let (url, _host) = serve().await;
    for (tool_name, arguments) in [
        (
            "goat_screen_run",
            json!({"code": "return __test_screenshot_image__"}),
        ),
        (
            "goat_call",
            json!({"path": "screen.run", "args": {"code": "return __test_screenshot_image__"}}),
        ),
    ] {
        let resp = rpc(
            &url,
            "good",
            "tools/call",
            json!({"name": tool_name, "arguments": arguments}),
        )
        .await;
        let content = resp["result"]["content"]
            .as_array()
            .expect("content blocks array");
        assert_eq!(
            content.len(),
            2,
            "{tool_name} must return JSON text + inline image block: {resp}"
        );
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["mimeType"], "image/jpeg");
        assert_eq!(content[1]["data"], "SlBFR0JZVEVT");
    }
}

#[tokio::test]
async fn outside_clients_cannot_search_the_forge_through_pull_request_list() {
    let host = Arc::new(Fake::default());
    let svc = Service::for_test(host.clone());
    let breaker = circuit_breaker::McpCircuitBreaker::default();
    let outside = crate::auth::ClientTokenGrant {
        token_id: "tok_pr".to_owned(),
        label: "Full".to_owned(),
        mode: crate::auth::ClientTokenMode::FullAccess,
        scopes: vec![crate::auth::SCOPE_ORCHESTRATION_READ.to_owned()],
    };
    let grant = api::McpGrant::outside_client(outside.clone());
    let call = |args: Value| {
        crate::auth::ACTIVE_OUTSIDE_CLIENT.scope(
            Some(outside.clone()),
            svc.call(&breaker, grant.clone(), "pull_request.list", args),
        )
    };
    let refused = call(json!({"scope": "search", "relation": "involved"})).await;
    assert!(
        matches!(&refused, SurfaceResult::Error { error } if error.reason == "thread_credential_required"),
        "{refused:?}"
    );
    // Linked pull requests stay readable with orchestration:read.
    for args in [json!({}), json!({"scope": "linked"})] {
        let linked = call(args).await;
        assert!(
            !matches!(&linked, SurfaceResult::Error { error } if error.reason == "thread_credential_required"),
            "{linked:?}"
        );
    }
}

/// SB-06: an MCP tool call counts as busy for the host while it runs (the host's stall ticker
/// runs while calls do) and stops counting when it returns.
#[tokio::test]
async fn a_tool_call_holds_the_host_busy_while_it_runs() {
    let (url, host) = serve().await;
    let result = call(
        &url,
        "good",
        "goat_call",
        json!({"path":"provider.list", "args":{}}),
    )
    .await;
    assert_eq!(result["status"], "ok", "{result}");
    assert_eq!(*host.busy_in_provider_list.lock().unwrap(), vec![1]);
    assert_eq!(
        host.busy.load(Ordering::SeqCst),
        0,
        "released after the call"
    );
}

/// An invalid_params error carries what a retry needs (no goat_describe round trip): the allowed
/// values of the argument that does not fit, as JSON literals, and the entry's compact input
/// schema within its byte budget; a misfit never quotes the caller's value back.
#[tokio::test]
async fn invalid_params_carries_allowed_values_and_a_compact_schema() {
    let (url, _host) = serve().await;
    let result = call(
        &url,
        "good",
        "goat_call",
        json!({"path": "thread.send", "args": {"threadId": "t", "text": "hi", "mode": "queue"}}),
    )
    .await;
    let details = &result["error"]["details"];
    assert_eq!(result["error"]["reason"], "invalid_params", "{result}");
    assert_eq!(details["argument"], "mode", "{result}");
    let allowed: Vec<&str> = details["allowedValues"]
        .as_array()
        .unwrap_or_else(|| panic!("allowedValues missing: {result}"))
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for mode in ["steer", "followup", "collect", "interrupt"] {
        assert!(allowed.contains(&mode), "{mode} not offered: {result}");
    }
    let schema = &details["inputSchema"];
    assert_eq!(
        schema["properties"]["mode"]["enum"], details["allowedValues"],
        "{result}"
    );
    assert!(
        schema.to_string().len() <= goat2_host_mcp_catalog::shapes::COMPACT_SCHEMA_BUDGET,
        "{result}"
    );
    assert!(!schema.to_string().contains("description"), "{result}");
    assert!(!details.to_string().contains("queue"), "{result}");
}

/// #5656 C4 security invariant: `provider.auth_respond` must never persist raw `secretRef` /
/// `secretRefs` into the durable idempotency store, and `sanitize_args_for_keying` strips secret
/// fields before hashing/keying.
#[test]
fn provider_auth_respond_sanitizes_secret_refs_before_keying() {
    let raw = json!({
        "instanceId": "codex",
        "flowId": "flow_1",
        "responseKind": "callback_secret_ref",
        "secretRef": "secret-ref:0123456789abcdef0123456789abcdef",
        "secretRefs": { "apiKey": "secret-ref:fedcba9876543210fedcba9876543210" },
        "clientRequestId": "auth_resp_1"
    });
    let sanitized = goat2_host_ports::mcp::provider_lifecycle::sanitize_args_for_keying(
        "provider.auth_respond",
        "thr_test",
        &raw,
    );
    let dumped = sanitized.to_string();
    assert!(!dumped.contains("0123456789abcdef"), "{dumped}");
    assert!(!dumped.contains("fedcba9876543210"), "{dumped}");
    assert_ne!(sanitized["secretRef"], raw["secretRef"]);
    assert_ne!(
        sanitized["secretRefs"]["apiKey"],
        raw["secretRefs"]["apiKey"]
    );
    assert_eq!(sanitized["instanceId"], "codex");
}
