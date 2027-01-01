#[tokio::test]
async fn concurrent_reservations_and_retryable_release() {
    let (url, host) = serve().await;
    let args = json!({"path":"thread.start","args":{"task":"parallel","clientRequestId":"same"}});
    let (a, b) = tokio::join!(
        call(&url, "good", "goat_call", args.clone()),
        call(&url, "good", "goat_call", args)
    );
    assert_eq!(a, b);
    assert_eq!(a["status"], "ok");
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
    let (url, host) = serve().await;
    let args = json!({"path":"thread.start","args":{"task":"retry","clientRequestId":"again"}});
    assert_eq!(
        call(&url, "good", "goat_call", args.clone()).await["error"]["retryable"],
        true
    );
    assert_eq!(call(&url, "good", "goat_call", args).await["status"], "ok");
    assert_eq!(host.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn thread_set_model_validates_before_reserving_key_and_rejects_blank_key() {
    let (url, host) = serve().await;
    // Malformed args (using `target` instead of `modelSelection`) must fail with a shape hint
    // BEFORE reserving `clientRequestId`, so a corrected retry with the same key succeeds.
    let bad = call(
        &url,
        "good",
        "goat_call",
        json!({
            "path": "thread.set_model",
            "args": {
                "threadId": "thr_1",
                "target": { "model": "gpt-6.1-terra" },
                "clientRequestId": "set-model-retry-1"
            }
        }),
    )
    .await;
    assert_eq!(bad["status"], "error", "{bad}");
    assert_eq!(bad["error"]["reason"], "invalid_params", "{bad}");
    assert!(
        bad["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("modelSelection")),
        "expected model shape hint, got {bad}"
    );
    assert!(host.routes.lock().unwrap().is_empty());

    // Blank clientRequestId must be rejected before reaching the host.
    let blank = call(
        &url,
        "good",
        "goat_call",
        json!({
            "path": "thread.set_model",
            "args": {
                "threadId": "thr_1",
                "modelSelection": { "model": "gpt-6.1-terra" },
                "clientRequestId": "   "
            }
        }),
    )
    .await;
    assert_eq!(blank["status"], "error", "{blank}");
    assert_eq!(blank["error"]["reason"], "invalid_params", "{blank}");
    assert!(host.routes.lock().unwrap().is_empty());

    // Corrected retry using the exact same clientRequestId succeeds cleanly (key was not burned).
    let ok = call(
        &url,
        "good",
        "goat_call",
        json!({
            "path": "thread.set_model",
            "args": {
                "threadId": "thr_1",
                "modelSelection": { "model": "gpt-6.1-terra" },
                "clientRequestId": "set-model-retry-1"
            }
        }),
    )
    .await;
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(
        host.routes.lock().unwrap().as_slice(),
        &["thread.set_model"]
    );
}

#[tokio::test]
async fn discovery_pages_and_method_authentication() {
    let (url, _) = serve().await;
    let client = reqwest::Client::new();
    for response in [
        client.get(&url).bearer_auth("bad").send().await.unwrap(),
        client.delete(&url).bearer_auth("bad").send().await.unwrap(),
    ] {
        assert_eq!(response.status(), 401);
    }
    let first = call(
        &url,
        "good",
        "goat_describe",
        json!({"query":"thread","limit":1}),
    )
    .await;
    assert_eq!(first["value"]["truncated"], true);
    let cursor = first["value"]["nextCursor"].as_str().unwrap();
    let second = call(
        &url,
        "good",
        "goat_describe",
        json!({"query":"thread","limit":1,"cursor":cursor}),
    )
    .await;
    assert_ne!(
        first["value"]["entries"][0]["path"],
        second["value"]["entries"][0]["path"]
    );
    let stale = call(
        &url,
        "good",
        "goat_describe",
        json!({"query":"other","cursor":cursor}),
    )
    .await;
    assert_eq!(stale["error"]["reason"], "invalid_params");
    let paths = call(
        &url,
        "good",
        "goat_describe",
        json!({"paths":["thread.start","thread.missing"]}),
    )
    .await;
    assert_eq!(paths["value"]["entries"][0]["path"], "thread.start");
    assert_eq!(paths["value"]["missing"][0]["path"], "thread.missing");
    assert!(
        !paths["value"]["missing"][0]["nearest"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

/// Lane E item from P5-P's review (v1 ToolAdmission.ts): a keyed call's outcome, a refusal too,
/// is replayed after a host restart instead of running again; other arguments under the key are
/// a conflict; a retryable error releases the key durably as well.
#[tokio::test]
async fn keyed_outcomes_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (url, first) = serve_with(Some(dir.path().to_path_buf())).await;
    // This fake's "retry" fails (retryable, nothing ran) only on its first call.
    let released = json!({"path":"thread.start","args":{"task":"retry","clientRequestId":"k2"}});
    let r = call(&url, "good", "goat_call", released.clone()).await;
    assert_eq!(r["error"]["reason"], "provider_unavailable");
    let refused = json!({"path":"thread.start","args":{"task":"refused","clientRequestId":"k1"}});
    let r = call(&url, "good", "goat_call", refused.clone()).await;
    assert_eq!(r["error"]["reason"], "not_empty");
    assert_eq!(first.calls.load(Ordering::SeqCst), 2);

    // A restarted host: a new router (new start) on the same data dir.
    let (url, second) = serve_with(Some(dir.path().to_path_buf())).await;
    let r = call(&url, "good", "goat_call", refused).await;
    assert_eq!(r["error"]["reason"], "not_empty", "{r}");
    assert_eq!(
        second.calls.load(Ordering::SeqCst),
        0,
        "replayed, not run again"
    );
    let other = json!({"path":"thread.start","args":{"task":"else","clientRequestId":"k1"}});
    let r = call(&url, "good", "goat_call", other).await;
    assert_eq!(r["error"]["reason"], "idempotency_mismatch", "{r}");
    // The released key runs again (this fake succeeds from its second call on).
    second.calls.store(1, Ordering::SeqCst);
    let r = call(&url, "good", "goat_call", released).await;
    assert_eq!(r["status"], "ok", "{r}");
}

/// R2 P1: on Windows, a store whose folder permissions changed after a keyed call completed
/// refuses the retry (storage_failed, nothing runs) instead of running it as new.
#[cfg(windows)]
#[tokio::test]
async fn a_store_whose_permissions_changed_refuses_the_retry() {
    let dir = tempfile::tempdir().unwrap();
    // The first host's store is the host's own (router asks it per call), so it can be closed
    // (pins released) before the restart, as a stopped host's is.
    let first = Arc::new(Fake {
        dir: Some(dir.path().to_path_buf()),
        keys: std::sync::Mutex::new(Some(keys::open_handle(Some(dir.path().to_path_buf())))),
        ..Fake::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(axum::serve(listener, router(first.clone())).into_future());
    let refused = json!({"path":"thread.start","args":{"task":"refused","clientRequestId":"k1"}});
    let r = call(&url, "good", "goat_call", refused.clone()).await;
    assert_eq!(r["error"]["reason"], "not_empty", "{r}");
    assert_eq!(first.calls.load(Ordering::SeqCst), 1);
    first.keys.lock().unwrap().take();
    let out = std::process::Command::new("icacls")
        .arg(dir.path().join("mcp-keys"))
        .args(["/grant", "*S-1-1-0:(OI)(CI)R"])
        .output()
        .unwrap();
    assert!(out.status.success(), "icacls failed");
    let (url, second) = serve_with(Some(dir.path().to_path_buf())).await;
    let r = call(&url, "good", "goat_call", refused).await;
    assert_eq!(r["error"]["reason"], "storage_failed", "{r}");
    assert_eq!(
        second.calls.load(Ordering::SeqCst),
        0,
        "the retry ran as new"
    );
}

/// Review P1: a host with a data dir whose store cannot be opened refuses keyed calls (nothing
/// runs) instead of running them unrecorded.
#[tokio::test]
async fn an_unavailable_keyed_store_refuses_keyed_calls() {
    let dir = tempfile::tempdir().unwrap();
    // A file where the data dir should be: the store cannot be created under it.
    let not_a_dir = dir.path().join("file");
    std::fs::write(&not_a_dir, b"x").unwrap();
    let (url, host) = serve_with(Some(not_a_dir)).await;
    let keyed = json!({"path":"thread.start","args":{"task":"one","clientRequestId":"k"}});
    let r = call(&url, "good", "goat_call", keyed).await;
    assert_eq!(r["error"]["reason"], "storage_failed", "{r}");
    assert_eq!(r["error"]["retryable"], true);
    assert_eq!(host.calls.load(Ordering::SeqCst), 0, "nothing ran");
}

/// A path whose handler settles its own key: the router reserves it but writes no settlement
/// (the row stays as the domain left it); retries read the store (the admitted answer, then the
/// domain's final settlement), and a refusal before the domain took the key is settled by the
/// router.
#[tokio::test]
async fn a_path_that_settles_its_own_key_is_not_settled_by_the_router() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(Fake {
        settles_own: true,
        ..Fake::default()
    });
    *host.keys.lock().unwrap() = Some(keys::open_handle(Some(dir.path().to_path_buf())));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(axum::serve(listener, router(host.clone())).into_future());
    let keyed = |task: &str, id: &str| json!({"path":"thread.start","args":{"task":task,"clientRequestId":id}});
    let store = host.keys().unwrap().durable().unwrap().clone();
    // Refused and released by the domain: the key runs again.
    let failed = call(&url, "good", "goat_call", keyed("op", "r")).await;
    assert_eq!(
        failed["error"]["reason"], "provider_unavailable",
        "{failed}"
    );
    let retried = call(&url, "good", "goat_call", keyed("op", "r")).await;
    assert_eq!(retried["status"], "ok", "ran again: {retried}");
    // Admitted: the router settled nothing, and a retry replays the accepted answer from the store.
    let k = keys::key_for("good", "thread.start", "r");
    let row = store.with_db(|db| store.state_in(db, &k)).unwrap().unwrap();
    assert_eq!(
        row.state, "admitted",
        "the domain's admission, not a router settlement"
    );
    let again = call(&url, "good", "goat_call", keyed("op", "r")).await;
    assert_eq!(again, retried, "replayed from the store");
    assert_eq!(host.calls.load(Ordering::SeqCst), 2);
    // The domain completes later: retries now read the final answer, never the accepted one.
    store
        .with_db(|db| {
            store.complete_in(
                db,
                &k,
                &SurfaceResult::ok(json!({"final": true})),
                keys::now_ms(),
            )
        })
        .unwrap();
    let done = call(&url, "good", "goat_call", keyed("op", "r")).await;
    assert_eq!(done["value"]["final"], true, "{done}");
    // Or settles it unknown: retries read outcome_unknown.
    let u = call(&url, "good", "goat_call", keyed("op", "u")).await;
    assert_eq!(u["status"], "ok");
    store
        .with_db(|db| store.unknown_in(db, &keys::key_for("good", "thread.start", "u")))
        .unwrap();
    let unknown = call(&url, "good", "goat_call", keyed("op", "u")).await;
    assert_eq!(unknown["error"]["reason"], "outcome_unknown", "{unknown}");
    // Refused before the domain took the key: the router settles the row it reserved (a
    // non-retryable refusal is kept), so nothing is left running (review P2).
    let refused = call(&url, "good", "goat_call", keyed("early", "early")).await;
    assert_eq!(refused["error"]["reason"], "not_empty", "{refused}");
    let row = store
        .with_db(|db| store.state_in(db, &keys::key_for("good", "thread.start", "early")))
        .unwrap()
        .expect("kept");
    assert_eq!(row.state, "completed");
    let replayed = call(&url, "good", "goat_call", keyed("early", "early")).await;
    assert_eq!(replayed, refused, "the refusal replays");
}

/// P5-M review: when the router cannot confirm the key's state after a self-settling handler
/// (the store fails), every waiter gets outcome_unknown, never the handler's accepted answer,
/// and the key is not run again.
#[tokio::test]
async fn an_unconfirmed_self_settled_key_answers_unknown_to_every_waiter() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(Fake {
        settles_own: true,
        ..Fake::default()
    });
    *host.keys.lock().unwrap() = Some(keys::open_handle(Some(dir.path().to_path_buf())));
    // The fake fails its first call: spend it on another key first.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(axum::serve(listener, router(host.clone())).into_future());
    let keyed = |task: &str, id: &str| json!({"path":"thread.start","args":{"task":task,"clientRequestId":id}});
    let _ = call(&url, "good", "goat_call", keyed("warm", "warm")).await;
    let store = host.keys().unwrap().durable().unwrap().clone();
    // The handler's admission (1st with_db) commits; the router's confirmation (2nd) fails.
    store
        .fail_with_db
        .store(2, std::sync::atomic::Ordering::SeqCst);
    let (a, b) = tokio::join!(
        call(&url, "good", "goat_call", keyed("parallel", "p")),
        call(&url, "good", "goat_call", keyed("parallel", "p")),
    );
    assert_eq!(a["error"]["reason"], "outcome_unknown", "{a}");
    assert_eq!(b["error"]["reason"], "outcome_unknown", "{b}");
    let calls = host.calls.load(Ordering::SeqCst);
    // A retry never runs it again (the admitted row replays its answer in this start).
    let retry = call(&url, "good", "goat_call", keyed("parallel", "p")).await;
    assert_eq!(
        host.calls.load(Ordering::SeqCst),
        calls,
        "not run again: {retry}"
    );
}

/// Keys-domains review P2: the router asks the host for its store on every keyed call, so a
/// store that opens after the router was built is used (the host reopens an unavailable one).
#[tokio::test]
async fn the_router_uses_the_hosts_store_once_it_opens() {
    let (url, host) = serve().await;
    *host.keys.lock().unwrap() = Some(keys::KeysHandle(keys::Keys::Unavailable));
    let keyed =
        |id: &str| json!({"path":"thread.start","args":{"task":"one","clientRequestId":id}});
    let r = call(&url, "good", "goat_call", keyed("k")).await;
    assert_eq!(r["error"]["reason"], "storage_failed", "{r}");
    assert_eq!(host.calls.load(Ordering::SeqCst), 0, "nothing ran");
    let dir = tempfile::tempdir().unwrap();
    *host.keys.lock().unwrap() = Some(keys::open_handle(Some(dir.path().to_path_buf())));
    let r = call(&url, "good", "goat_call", keyed("k")).await;
    assert_eq!(r["status"], "ok", "{r}");
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
    assert!(
        dir.path().join("mcp-keys").join("mcp-keys.sqlite").exists(),
        "kept durably"
    );
}

/// Review r2 P1 (v1 settlementOf): an internal failure that may have had effects keeps its key
/// as unknown, never as a replayable or expiring outcome.
#[tokio::test]
async fn an_uncertain_failure_keeps_its_key_as_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let (url, _first) = serve_with(Some(dir.path().to_path_buf())).await;
    let uncertain =
        json!({"path":"thread.start","args":{"task":"uncertain","clientRequestId":"u"}});
    let r = call(&url, "good", "goat_call", uncertain.clone()).await;
    assert_eq!(
        r["error"]["reason"], "append_failed",
        "the caller hears the outcome"
    );
    let (url, second) = serve_with(Some(dir.path().to_path_buf())).await;
    let r = call(&url, "good", "goat_call", uncertain).await;
    assert_eq!(r["error"]["reason"], "outcome_unknown", "{r}");
    assert_eq!(second.calls.load(Ordering::SeqCst), 0);
}

/// Owner (gaps row E2-MCPKEYS): settlement follows v1 nothingRan, not `retryable`.
#[test]
fn settlement_follows_v1_failure_classes() {
    let err = |code, reason: &str, retryable| SurfaceResult::err(code, reason, "x", retryable);
    let cases = [
        // v1 rows
        (
            err(ErrorCode::Unavailable, "provider_unavailable", true),
            Settle::Release,
        ),
        (
            err(ErrorCode::Unavailable, "host_unavailable", true),
            Settle::Unknown,
        ),
        (
            err(ErrorCode::FailedPrecondition, "provider_cli_missing", false),
            Settle::Release,
        ),
        (
            err(ErrorCode::NotFound, "thread_not_found", false),
            Settle::Complete,
        ),
        (
            err(ErrorCode::UnknownOutcome, "outcome_unknown", false),
            Settle::Unknown,
        ),
        // GOAT 2 rows
        // html.render gave up before anything was kept: a keyed retry runs again.
        (
            err(ErrorCode::Timeout, "render_timeout", true),
            Settle::Release,
        ),
        (
            err(ErrorCode::ResourceExhausted, "child_budget", true),
            Settle::Release,
        ),
        (
            err(ErrorCode::Unavailable, "log_unreadable", true),
            Settle::Release,
        ),
        // thread.organize set_project stopped halfway: the same key runs again and moves the rest.
        (
            err(ErrorCode::Conflict, "partly_moved", true),
            Settle::Release,
        ),
        // secret.delete removed the value and not the name: a repeat gets this answer again and deletes nothing.
        (
            err(ErrorCode::Conflict, "partly_deleted", false),
            Settle::Complete,
        ),
        (
            err(ErrorCode::FailedPrecondition, "vault_locked", false),
            Settle::Release,
        ),
        // control.run lost an approval before its first step: the same key runs once a person approved again.
        (
            err(ErrorCode::Conflict, "approval_ended", true),
            Settle::Release,
        ),
        // Unknown reasons: the code alone proves nothing ran for no failure, whatever retryable says.
        (
            err(ErrorCode::Internal, "append_failed", false),
            Settle::Unknown,
        ),
        (
            err(ErrorCode::Unavailable, "something_new", true),
            Settle::Unknown,
        ),
        (
            err(ErrorCode::FailedPrecondition, "not_empty", false),
            Settle::Complete,
        ),
        (SurfaceResult::ok(json!({})), Settle::Complete),
    ];
    for (result, want) in cases {
        assert!(settlement(&result) == want, "{result:?}");
    }
}

/// Final review P2: without a durable store (no data dir, or a failed write), an uncertain outcome
/// still answers outcome_unknown to later retries in this start; the first caller hears it.
#[tokio::test]
async fn an_uncertain_failure_replays_as_unknown_in_memory_too() {
    let (url, host) = serve().await;
    let uncertain =
        json!({"path":"thread.start","args":{"task":"uncertain","clientRequestId":"m"}});
    let r = call(&url, "good", "goat_call", uncertain.clone()).await;
    assert_eq!(r["error"]["reason"], "append_failed");
    let r = call(&url, "good", "goat_call", uncertain).await;
    assert_eq!(r["error"]["reason"], "outcome_unknown", "{r}");
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn unknown_sensitive_keyed_call_keeps_only_the_argument_digest() {
    let breaker = circuit_breaker::McpCircuitBreaker::default();
    let fail = || Some(SurfaceResult::err(ErrorCode::Internal, "append_failed", "Interrupted", false));
    let settings = |id, secret, flag| {
        json!({"clientRequestId": id, "patch": {"sourceControlCustomInstructions": secret, "promptSuggestions": flag}})
    };
    let fetch = |id, body| {
        json!({"clientRequestId": id, "secret": "SHOP_KEY", "url": "https://api.example.com/pay",
            "method": "POST", "headers": {"Authorization": "Bearer {{secret}}"}, "body": body})
    };

    let host = Arc::new(Fake::default());
    let service = Service::for_test(host.clone());
    for (path, key, secret, a, b) in [
        ("environment.settings_update", "k-s", "opaque-ink-settings", settings("k-s", "opaque-ink-settings", true), settings("k-s", "opaque-ink-settings", false)),
        ("secret.fetch", "k-f", "opaque-ink-fetch", fetch("k-f", "opaque-ink-fetch"), fetch("k-f", "opaque-ink-fetch-other")),
    ] {
        *host.create_result.lock().unwrap() = fail();
        for (args, reason) in [(a.clone(), "append_failed"), (a, "outcome_unknown"), (b, "idempotency_mismatch")] {
            let r = service.call(&breaker, host.grant("good").unwrap(), path, args).await;
            assert!(matches!(&r, SurfaceResult::Error { error } if error.reason == reason), "{path}: {r:?}");
        }
        let map = service.reservations.lock().await;
        let stored = &map.get(&keys::key_for("good", path, key)).expect("kept").0;
        assert!(stored.is_string() && !stored.to_string().contains(secret), "{path}: {stored}");
    }

    let dir = tempfile::tempdir().unwrap();
    let durable = Arc::new(Fake { dir: Some(dir.path().to_path_buf()), ..Fake::default() });
    let service = Service::for_test(durable.clone());
    let secret = "opaque-ink-durable-secret";
    let (a, b) = (settings("k-d", secret, true), settings("k-d", secret, false));
    *durable.create_result.lock().unwrap() = fail();
    for (args, reason) in [(a.clone(), "append_failed"), (a, "outcome_unknown"), (b, "idempotency_mismatch")] {
        let r = service.call(&breaker, durable.grant("good").unwrap(), "environment.settings_update", args).await;
        assert!(matches!(&r, SurfaceResult::Error { error } if error.reason == reason), "{r:?}");
    }
    assert!(service.reservations.lock().await.is_empty());
    drop((service, durable));
    let db = std::fs::read(dir.path().join("mcp-keys").join("mcp-keys.sqlite")).unwrap();
    assert!(!db.windows(secret.len()).any(|w| w == secret.as_bytes()), "raw secret in mcp-keys.sqlite");
}

fn fetch_call(id: &str) -> Value {
    json!({"path": "secret.fetch", "args": {
        "secret": "SHOP_KEY", "url": "https://api.example.com/pay", "method": "POST",
        "headers": {"Authorization": "Bearer {{secret}}"}, "clientRequestId": id,
    }})
}

/// What the fake site answers to the next secret.fetch.
fn site_reply(host: &Fake) {
    *host.create_result.lock().unwrap() = Some(SurfaceResult::ok(json!({
        "status": 201, "headers": {"x-new": "private-header"},
        "finalUrl": "https://api.example.com/pay", "body": "private-reply", "truncated": false,
    })));
}

/// One approval covers one send: the same id never reaches the site again, also after a restart, and
/// nothing the site said is written to disk.
#[tokio::test]
async fn a_repeated_secret_fetch_never_sends_again() {
    let dir = tempfile::tempdir().unwrap();
    let data = Some(dir.path().to_path_buf());
    let (url, first) = serve_with(data.clone()).await;
    site_reply(&first);
    let (a, b) = tokio::join!(
        call(&url, "good", "goat_call", fetch_call("k1")),
        call(&url, "good", "goat_call", fetch_call("k1"))
    );
    for reply in [&a, &b] {
        assert_eq!(reply["value"]["status"], 201, "{reply}");
    }
    assert!(a.to_string().contains("private-reply") || b.to_string().contains("private-reply"));
    let sends = |host: &Fake| {
        let routes = host.routes.lock().unwrap();
        routes.iter().filter(|route| **route == "secret.fetch").count()
    };
    assert_eq!(sends(&first), 1);

    // Two days later the usual receipts are gone, and the approval can still stand.
    let later = keys::now_ms() + 2 * keys::KEY_LIFETIME_MS;
    drop(keys::KeyStore::open(dir.path(), later).unwrap());
    let (url, second) = serve_with(data).await;
    for server in [&url, &url] {
        let again = call(server, "good", "goat_call", fetch_call("k1")).await;
        assert_eq!(again["value"]["status"], 201, "{again}");
        assert_eq!(again["value"]["alreadySent"], true, "{again}");
        assert!(!again.to_string().contains("private"), "{again}");
    }
    assert_eq!(sends(&second), 0);
    site_reply(&second);
    let new_id = call(&url, "good", "goat_call", fetch_call("k2")).await;
    assert_eq!(new_id["value"]["body"], "private-reply", "{new_id}");
    assert_eq!(sends(&second), 1);
}

/// A failure on the way may have reached the site, so its id stays used. A refusal before any
/// connection leaves the id free.
#[tokio::test]
async fn a_failed_secret_fetch_frees_its_id_only_when_nothing_was_sent() {
    let (url, host) = serve().await;
    for (code, reason, frees) in [
        (ErrorCode::Unavailable, "request_failed", false),
        (ErrorCode::Timeout, "timeout", false),
        (ErrorCode::FailedPrecondition, "redirect_refused", false),
        (ErrorCode::Cancelled, "no_active_run", false),
        (ErrorCode::PermissionDenied, "host_not_allowed", true),
        (ErrorCode::Unavailable, "dns_failed", true),
    ] {
        host.routes.lock().unwrap().clear();
        *host.create_result.lock().unwrap() = Some(SurfaceResult::err(code, reason, "x", false));
        let failed = call(&url, "good", "goat_call", fetch_call(reason)).await;
        assert_eq!(failed["error"]["reason"], reason, "{failed}");
        let again = call(&url, "good", "goat_call", fetch_call(reason)).await;
        assert_eq!(again["status"] == "ok", frees, "{reason}: {again}");
        let sends = host.routes.lock().unwrap().len();
        assert_eq!(sends, if frees { 2 } else { 1 }, "{reason}");
    }
}

#[tokio::test]
async fn a_saved_secret_is_never_written_to_the_key_store() {
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_with(Some(dir.path().to_path_buf())).await;
    for path in ["secret.set", "secret.create", "secret.rotate"] {
        let save = |value: Value| json!({"path": path, "args": {"name": "K", "value": value, "clientRequestId": path}});
        for _ in 0..2 {
            let saved = call(&url, "good", "goat_call", save(json!("keyed-canary-value"))).await;
            assert_eq!(saved["status"], "ok", "{saved}");
        }
        let other = call(&url, "good", "goat_call", save(json!("other-canary-value"))).await;
        assert_eq!(other["error"]["reason"], "idempotency_mismatch", "{other}");
        let number = call(&url, "good", "goat_call", save(json!(48151623))).await;
        assert_eq!(number["error"]["reason"], "invalid_params", "{number}");
        assert!(!number.to_string().contains("48151623"), "{number}");
        let runs = host.routes.lock().unwrap().iter().filter(|route| **route == path).count();
        assert_eq!(runs, 1, "{path}");
    }
    let files: Vec<_> = std::fs::read_dir(dir.path().join("mcp-keys")).unwrap().collect();
    assert!(!files.is_empty());
    for file in files {
        let bytes = std::fs::read(file.unwrap().path()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("canary-value"));
    }
}

/// The first answer carries the invite. A repeat gets the rest of it, from memory and from the store.
#[tokio::test]
async fn a_repeated_invite_call_makes_no_second_invite_and_never_shows_the_first_again() {
    let dir = tempfile::tempdir().unwrap();
    for data in [None, Some(dir.path().to_path_buf())] {
        let (url, host) = serve_with(data).await;
        let made = json!({"inviteCreated": true, "inviteId": "id", "invite": {"qr": "goat2://pair?s=ONCE"}});
        *host.create_result.lock().unwrap() = Some(SurfaceResult::ok(made));
        let invite = || json!({"path": "pen.create_phone_invite", "args": {"clientRequestId": "k"}});
        let first = call(&url, "good", "goat_call", invite()).await;
        assert_eq!(first["value"]["invite"]["qr"], "goat2://pair?s=ONCE", "{first}");
        let again = call(&url, "good", "goat_call", invite()).await;
        assert_eq!(again["value"]["inviteId"], "id", "{again}");
        assert_eq!(again["value"]["inviteAlreadyShown"], true, "{again}");
        assert!(!again.to_string().contains("ONCE"), "{again}");
        assert_eq!(host.routes.lock().unwrap().len(), 1);
    }
}
