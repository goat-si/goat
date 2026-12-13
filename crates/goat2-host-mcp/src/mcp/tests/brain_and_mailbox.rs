/// GOAT2_POOL=1 blocker 1: the router asks the host's brain fence before every registry tool whose
/// effect is not `read` (each with its own example arguments), so a refused bot changes nothing
/// and no write tool, present or added later, can skip it. Reads never ask; the containers'
/// inner calls ask on their own; an open fence lets the writes through.
#[tokio::test]
async fn every_non_read_tool_of_a_bot_asks_the_brain_fence_before_it_runs() {
    let host = Arc::new(Fake::default());
    host.brain_fenced.store(true, Ordering::SeqCst);
    let svc = Service::for_test(host.clone());
    let breaker = circuit_breaker::McpCircuitBreaker::default();
    // "parent" resolves to a bot caller with an active run.
    let grant = host.grant("parent").unwrap();
    let mut fenced = Vec::new();
    let mut leaked = Vec::new();
    for e in registry() {
        let path = e["path"].as_str().unwrap();
        let args = e["examples"][0]["args"].clone();
        host.routes.lock().unwrap().clear();
        host.brain_asks.lock().unwrap().clear();
        let result = svc.call(&breaker, grant.clone(), path, args).await;
        if !brain_fenced_path(path, e) {
            assert!(
                host.brain_asks.lock().unwrap().iter().all(|p| p != path),
                "{path} is {} and must not ask the brain fence",
                e["effect"]
            );
            continue;
        }
        match &result {
            SurfaceResult::Error { error } if error.reason == "brain_fenced" => {
                fenced.push(path.to_owned());
            }
            other => leaked.push(format!("{path}: {other:?}")),
        }
        assert!(
            host.routes.lock().unwrap().is_empty(),
            "{path} reached the host past a refused brain fence"
        );
    }
    assert!(leaked.is_empty(), "not fenced: {leaked:#?}");
    let expected: Vec<String> = registry()
        .iter()
        .filter(|e| e["effect"].as_str() != Some("read"))
        .map(|e| e["path"].as_str().unwrap().to_owned())
        .filter(|p| p != "code.run" && p != "surface.call")
        .collect();
    assert_eq!(fenced, expected);
    // Writes that never take Host::fence are fenced here too.
    for path in [
        "user.send",
        "thread.launch",
        "task.create",
        "thread.send",
        "memory.remember",
        "memory.forget",
        "schedule.create",
        "bot.update",
        "project.create",
        "workspace.write",
        "terminal.write",
        "screen.run",
        "decision.answer",
        "origin.report",
    ] {
        assert!(fenced.iter().any(|p| p == path), "{path}");
    }

    // A container's inner write is fenced on its own.
    let nested = svc
        .call(
            &breaker,
            grant.clone(),
            "surface.call",
            json!({"path": "user.send", "args": {"kind": "ack", "text": "hi"}}),
        )
        .await;
    assert!(
        matches!(&nested, SurfaceResult::Error { error } if error.reason == "brain_fenced"),
        "{nested:?}"
    );

    // An open fence (the Pool off, or this machine holds the brain) lets the same writes run.
    host.brain_fenced.store(false, Ordering::SeqCst);
    host.routes.lock().unwrap().clear();
    host.brain_asks.lock().unwrap().clear();
    let terminal = registry()
        .iter()
        .find(|e| e["path"] == "terminal.write")
        .unwrap();
    let passed = svc
        .call(
            &breaker,
            grant,
            "terminal.write",
            terminal["examples"][0]["args"].clone(),
        )
        .await;
    assert!(
        !matches!(&passed, SurfaceResult::Error { error } if error.reason == "brain_fenced"),
        "{passed:?}"
    );
    // Asked at the router's entry and again right before the handler.
    assert_eq!(
        *host.brain_asks.lock().unwrap(),
        ["terminal.write", "terminal.write"]
    );
    assert_eq!(*host.routes.lock().unwrap(), ["terminal.write"]);
}

/// Review R1 P1: the brain may move after the router's first check (a person's approval, a slow
/// authorization): the router asks again right before the handler, the write does not run, and
/// its key is released so a retry runs once the brain is back.
#[tokio::test]
async fn a_brain_lost_after_the_first_check_stops_the_write_and_releases_its_key() {
    let host = Arc::new(Fake::default());
    let svc = Service::for_test(host.clone());
    let breaker = circuit_breaker::McpCircuitBreaker::default();
    let grant = host.grant("parent").unwrap();
    let terminal = registry()
        .iter()
        .find(|e| e["path"] == "terminal.write")
        .unwrap();
    let args = terminal["examples"][0]["args"].clone();
    assert!(args["clientRequestId"].is_string(), "a keyed write: {args}");
    *host.brain_passes_left.lock().unwrap() = Some(1);
    let lost = svc
        .call(&breaker, grant.clone(), "terminal.write", args.clone())
        .await;
    assert!(
        matches!(&lost, SurfaceResult::Error { error } if error.reason == "brain_fenced"),
        "{lost:?}"
    );
    assert!(
        host.routes.lock().unwrap().is_empty(),
        "nothing was written"
    );
    assert_eq!(host.brain_asks.lock().unwrap().len(), 2);
    // The brain is back: the same key runs (the refusal released it).
    *host.brain_passes_left.lock().unwrap() = None;
    let retried = svc.call(&breaker, grant, "terminal.write", args).await;
    assert!(matches!(retried, SurfaceResult::Ok { .. }), "{retried:?}");
    assert_eq!(*host.routes.lock().unwrap(), ["terminal.write"]);
}

/// Review R2 P1: the handler of a gated call runs inside the brain deadline its gate confirmed, so
/// a mutation after a wait in it (terminal, workspace, worktree, screen) is checked against that
/// absolute deadline; an ungated call (a person's thread, the Pool off) has none.
#[tokio::test]
async fn a_gated_handler_runs_inside_its_brain_deadline() {
    use goat2_host_ports::brain_deadline::{BrainDeadline, wall_now_ms};
    let host = Arc::new(Fake::default());
    let svc = Service::for_test(host.clone());
    let breaker = circuit_breaker::McpCircuitBreaker::default();
    let terminal = registry()
        .iter()
        .find(|e| e["path"] == "terminal.write")
        .unwrap();
    let args = |key: &str| {
        let mut a = terminal["examples"][0]["args"].clone();
        a["clientRequestId"] = json!(key);
        a
    };
    let deadline = BrainDeadline {
        until: std::time::Instant::now() + std::time::Duration::from_secs(60),
        until_wall_ms: wall_now_ms() + 60_000,
    };
    *host.brain_deadline_given.lock().unwrap() = Some(deadline);
    let bot = host.grant("parent").unwrap();
    let ok = svc.call(&breaker, bot, "terminal.write", args("k1")).await;
    assert!(matches!(ok, SurfaceResult::Ok { .. }), "{ok:?}");
    let worker = host.grant("good").unwrap();
    let ok = svc
        .call(&breaker, worker, "terminal.write", args("k2"))
        .await;
    assert!(matches!(ok, SurfaceResult::Ok { .. }), "{ok:?}");
    assert_eq!(
        *host.terminal_saw_deadline.lock().unwrap(),
        [Some(deadline), None]
    );
}

#[tokio::test]
async fn external_mailbox_policy_and_http_guards_405_403_401() {
    let host = Arc::new(Fake::default());
    let svc = Service::for_test(host.clone());
    let breaker = circuit_breaker::McpCircuitBreaker::default();

    // 1. Outside client calling `mailbox.send` is ALWAYS refused with `thread_credential_required`.
    let outside_full = crate::auth::ClientTokenGrant {
        token_id: "tok_full".to_owned(),
        label: "Full".to_owned(),
        mode: crate::auth::ClientTokenMode::FullAccess,
        scopes: vec![
            crate::auth::SCOPE_ORCHESTRATION_READ.to_owned(),
            crate::auth::SCOPE_ORCHESTRATION_OPERATE.to_owned(),
        ],
    };
    let ext_grant = api::McpGrant::outside_client(outside_full.clone());
    let send_refused = crate::auth::ACTIVE_OUTSIDE_CLIENT
        .scope(
            Some(outside_full.clone()),
            svc.call(
                &breaker,
                ext_grant.clone(),
                "mailbox.send",
                json!({
                    "peerId": "ext:tok_full:0123456789abcdef",
                    "text": "should be rejected"
                }),
            ),
        )
        .await;
    assert!(
        matches!(&send_refused, SurfaceResult::Error { error } if error.reason == "thread_credential_required"),
        "outside client mailbox.send must fail closed with thread_credential_required: {send_refused:?}"
    );

    // 2. Read-only outside client is refused for `mailbox.register` / `mailbox.close`, allowed for `mailbox.read` / `mailbox.wait`.
    let outside_ro = crate::auth::ClientTokenGrant {
        token_id: "tok_ro".to_owned(),
        label: "ReadOnly".to_owned(),
        mode: crate::auth::ClientTokenMode::ReadOnly,
        scopes: vec![crate::auth::SCOPE_ORCHESTRATION_READ.to_owned()],
    };
    let ro_grant = api::McpGrant::outside_client(outside_ro.clone());
    for write_op in ["mailbox.register", "mailbox.close"] {
        let args = if write_op == "mailbox.register" {
            json!({})
        } else {
            json!({"peerId": "ext:tok_ro:0123456789abcdef", "mailboxToken": "secret"})
        };
        let res = crate::auth::ACTIVE_OUTSIDE_CLIENT
            .scope(
                Some(outside_ro.clone()),
                svc.call(&breaker, ro_grant.clone(), write_op, args),
            )
            .await;
        assert!(
            matches!(&res, SurfaceResult::Error { error } if error.reason == "capability_denied"),
            "read-only outside client {write_op} must fail closed: {res:?}"
        );
    }
    let ro_read = crate::auth::ACTIVE_OUTSIDE_CLIENT
        .scope(
            Some(outside_ro.clone()),
            svc.call(
                &breaker,
                ro_grant.clone(),
                "mailbox.read",
                json!({"peerId": "ext:tok_ro:0123456789abcdef", "mailboxToken": "secret"}),
            ),
        )
        .await;
    assert!(matches!(ro_read, SurfaceResult::Ok { .. }), "{ro_read:?}");

    // 3. Real HTTP /mcp transport guards: missing Bearer -> 401, bad Origin -> 403, GET /mcp -> 405!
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
    let base = format!("http://{addr}/mcp");

    let r_unauth = client
        .post(&base)
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(r_unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    let r_bad_origin = client
        .post(&base)
        .header("authorization", "Bearer good")
        .header("origin", "https://evil.example")
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(r_bad_origin.status(), reqwest::StatusCode::FORBIDDEN);

    let r_get_405 = client
        .get(&base)
        .header("authorization", "Bearer good")
        .header("accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(r_get_405.status(), reqwest::StatusCode::METHOD_NOT_ALLOWED);

    srv.abort();
}

#[test]
fn bot_wait_condition_schema_matches_all_seven_argument_variants() {
    let entry = goat2_host_mcp_catalog::registry()
        .iter()
        .find(|e| e["path"] == "bot.wait_until")
        .unwrap();
    let schema = jsonschema::validator_for(&entry["inputSchema"]).unwrap();
    for condition in [
        json!({"kind":"url_contains","url":"https://example.com/","text":"ready"}),
        json!({"kind":"url_missing","url":"https://example.com/","text":"ready"}),
        json!({"kind":"file_exists","path":"/tmp/ready"}),
        json!({"kind":"file_missing","path":"/tmp/ready"}),
        json!({"kind":"file_changed","path":"/tmp/ready"}),
        json!({"kind":"process_gone","pid":42}),
        json!({"kind":"thread_idle","threadId":"thread-1"}),
    ] {
        let value = json!({"condition":condition});
        assert!(schema.is_valid(&value), "{value}");
        assert!(serde_json::from_value::<api::BotWaitUntilArgs>(value).is_ok());
    }
    assert!(
        !schema.is_valid(&json!({"condition":{"kind":"file_exists","path":"/tmp/x","extra":true}}))
    );
    assert!(!schema.is_valid(&json!({"condition":{"kind":"process_gone","pid":4294967296u64}})));
    assert!(
        !schema
            .is_valid(&json!({"condition":{"kind":"file_exists","path":"/tmp/x"},"ttlSeconds":59}))
    );
}

#[tokio::test]
async fn bot_wait_keys_are_reconciled_by_the_wait_store_not_router_receipts() {
    let (url, host) = serve().await;
    let args =
        json!({"condition":{"kind":"file_exists","path":"/tmp/ready"},"clientRequestId":"same"});
    for _ in 0..2 {
        let result = call(
            &url,
            "good",
            "goat_call",
            json!({"path":"bot.wait_until", "args":args.clone()}),
        )
        .await;
        assert_eq!(result["status"], "ok", "{result}");
    }
    assert_eq!(
        host.routes
            .lock()
            .unwrap()
            .iter()
            .filter(|&&path| path == "bot.wait_until")
            .count(),
        2
    );
}
