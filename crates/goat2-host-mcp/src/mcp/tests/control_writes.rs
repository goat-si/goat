#[tokio::test]
async fn handoff_create_and_withdraw_describe_and_dispatch() {
    let (url, host) = serve().await;
    // goat_describe resolves path, canonical v1 name, and the goat_handoff_create alias
    // referenced by secrets/requests.rs.
    for target in ["handoff.create", "request_secret", "goat_handoff_create"] {
        let described = call(&url, "good", "goat_describe", json!({"path": target})).await;
        assert_eq!(described["status"], "ok", "{target}: {described}");
        assert_eq!(described["value"]["entry"]["path"], "handoff.create");
        assert_eq!(described["value"]["entry"]["name"], "request_secret");
    }
    let query = call(
        &url,
        "good",
        "goat_describe",
        json!({"query": "goat_handoff_create"}),
    )
    .await;
    assert_eq!(query["value"]["mode"], "exact", "{query}");
    assert_eq!(query["value"]["entries"][0]["path"], "handoff.create");

    for target in ["handoff.withdraw", "goat_handoff_withdraw"] {
        let described = call(&url, "good", "goat_describe", json!({"path": target})).await;
        assert_eq!(described["status"], "ok", "{target}: {described}");
        assert_eq!(described["value"]["entry"]["path"], "handoff.withdraw");
        assert_eq!(described["value"]["entry"]["name"], "goat_handoff_withdraw");
    }

    // Invalid params are refused with expectedSignature before dispatch.
    let bad = call(
        &url,
        "good",
        "goat_call",
        json!({"path": "goat_handoff_create", "args": {"label": "Only label"}}),
    )
    .await;
    assert_eq!(bad["error"]["reason"], "invalid_params");
    assert!(
        bad["error"]["details"]["expectedSignature"]
            .as_str()
            .unwrap()
            .contains(":reason")
    );
    assert_eq!(host.calls.load(Ordering::SeqCst), 0);

    // Calling via alias dispatches to handoff_create and returns needs_human.
    let created = call(
        &url,
        "good",
        "goat_call",
        json!({
            "path": "goat_handoff_create",
            "args": {
                "label": "GitHub webhook secret",
                "reason": "Signs webhook payloads.",
                "clientRequestId": "wh-1",
                "wait": false
            }
        }),
    )
    .await;
    assert_eq!(created["status"], "needs_human", "{created}");
    assert_eq!(created["handoff"]["handoffId"], "sec_wh-1");
    assert_eq!(created["handoff"]["kind"], "secret");
    assert_eq!(created["handoff"]["targetPath"], "handoff.create");

    // Domain idempotency: a repeat with the same clientRequestId reaches the host again
    // (rather than being frozen in the key cache) so it can collect a resolved answer.
    let repeat = call(
        &url,
        "good",
        "goat_call",
        json!({
            "path": "handoff.create",
            "args": {
                "label": "GitHub webhook secret",
                "reason": "Signs webhook payloads.",
                "clientRequestId": "wh-1",
                "wait": false
            }
        }),
    )
    .await;
    assert_eq!(repeat["status"], "needs_human", "{repeat}");
    assert_eq!(host.calls.load(Ordering::SeqCst), 2);

    // Withdraw dispatches cleanly.
    let withdrawn = call(
        &url,
        "good",
        "goat_call",
        json!({"path": "handoff.withdraw", "args": {"handoffId": "sec_wh-1"}}),
    )
    .await;
    assert_eq!(withdrawn["status"], "ok", "{withdrawn}");
    assert_eq!(withdrawn["value"]["handoff"]["handoffId"], "sec_wh-1");
    assert_eq!(withdrawn["value"]["handoff"]["state"], "cancelled");
    assert_eq!(host.calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn workspace_bad_args_never_reach_host() {
    let (url, host) = serve().await;
    for args in [
        json!({"path":"a", "maxBytes":0}),
        json!({"path":"a", "maxBytes":32769}),
        json!({"path":"/etc/passwd"}),
        json!({"path":"../a"}),
        json!({"path":".git/config"}),
        json!({"path":"a", "unknown":true}),
    ] {
        let before = host.routes.lock().unwrap().len();
        let result = call(
            &url,
            "good",
            "goat_call",
            json!({"path":"workspace.read", "args":args}),
        )
        .await;
        assert_eq!(result["error"]["reason"], "invalid_params", "{result}");
        assert_eq!(host.routes.lock().unwrap().len(), before);
    }
}

#[tokio::test]
async fn organize_authorizes_before_completed_replay_and_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_with(Some(dir.path().to_path_buf())).await;
    let args = json!({"action":"pin","threadId":"child","clientRequestId":"key"});
    let invoke = |args: Value| {
        call(
            &url,
            "good",
            "goat_call",
            json!({"path":"thread.organize","args":args}),
        )
    };
    for bad in [
        json!({"action":"pin"}),
        json!({"action":"pin","clientRequestId":""}),
    ] {
        assert_eq!(invoke(bad).await["error"]["reason"], "invalid_params");
    }
    assert!(host.routes.lock().unwrap().is_empty());
    let first = invoke(args.clone()).await;
    assert_eq!(first["status"], "ok");
    assert_eq!(invoke(args.clone()).await, first);
    assert_eq!(
        invoke(json!({"action":"unpin","threadId":"child","clientRequestId":"key"})).await["error"]
            ["reason"],
        "idempotency_mismatch"
    );
    host.deny_organize.store(true, Ordering::SeqCst);
    let denied = invoke(args.clone()).await;
    let fresh = invoke(json!({"action":"pin","threadId":"child","clientRequestId":"fresh"})).await;
    assert_eq!(denied, fresh);
    assert_eq!(
        invoke(json!({"action":"unpin","threadId":"child","clientRequestId":"key"})).await,
        fresh
    );
    assert_eq!(denied["error"]["reason"], "not_your_child");
    assert_eq!(host.routes.lock().unwrap().as_slice(), &["thread.organize"]);
    host.deny_organize.store(false, Ordering::SeqCst);
    assert_eq!(invoke(args).await, first);
    let nested = call(&url, "good", "goat_call", json!({"path":"surface.call","args":{"path":"thread.organize","args":{"action":"pin","clientRequestId":"nested"}}})).await;
    assert_eq!(nested["error"]["reason"], "invalid_params");
    assert_eq!(host.routes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn organize_denial_does_not_wait_for_inflight_key() {
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_with(Some(dir.path().to_path_buf())).await;
    host.block_organize.store(true, Ordering::SeqCst);
    let args = json!({"action":"pin","threadId":"child","clientRequestId":"key"});
    let task_url = url.clone();
    let task_args = args.clone();
    let task = tokio::spawn(async move {
        call(
            &task_url,
            "good",
            "goat_call",
            json!({"path":"thread.organize","args":task_args}),
        )
        .await
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        host.organize_started.notified(),
    )
    .await
    .unwrap();
    host.deny_organize.store(true, Ordering::SeqCst);
    let denied = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        call(
            &url,
            "good",
            "goat_call",
            json!({"path":"thread.organize","args":args}),
        ),
    )
    .await
    .unwrap();
    let fresh = call(&url, "good", "goat_call", json!({"path":"thread.organize","args":{"action":"pin","threadId":"child","clientRequestId":"fresh"}})).await;
    assert_eq!(denied, fresh);
    assert_eq!(denied["error"]["reason"], "not_your_child");
    assert_eq!(host.routes.lock().unwrap().len(), 1);
    host.gate.notify_one();
    assert_eq!(task.await.unwrap()["status"], "ok");
}

#[tokio::test]
async fn provider_list_validates_and_routes_all_spellings() {
    let (url, host) = serve().await;
    let e = entry("provider.list").unwrap();
    assert_eq!(e["hostRoutable"], true);
    let schema = jsonschema::validator_for(&e["inputSchema"]).unwrap();
    for args in [
        json!({"search":""}),
        json!({"search":"a".repeat(201)}),
        json!({"search":null}),
        json!({"search":7}),
        json!({"host":""}),
        json!({"host":"a".repeat(257)}),
        json!({"host":null}),
        json!({"other":true}),
    ] {
        assert!(!schema.is_valid(&args), "{args}");
        let result = call(
            &url,
            "good",
            "goat_call",
            json!({"path":"provider.list", "args":args}),
        )
        .await;
        assert_eq!(result["error"]["reason"], "invalid_params", "{result}");
    }
    for args in [json!({"search":"  "}), json!({"search":"😀".repeat(101)})] {
        let result = call(
            &url,
            "good",
            "goat_call",
            json!({"path":"provider.list", "args":args}),
        )
        .await;
        assert_eq!(result["error"]["reason"], "invalid_params", "{result}");
    }
    assert!(host.routes.lock().unwrap().is_empty());
    for path in [
        "provider.list",
        "goat_provider_list",
        "orchestrator_capabilities",
    ] {
        let result = call(
            &url,
            "good",
            "goat_call",
            json!({"path":path, "args":{"search":"  opus  "}}),
        )
        .await;
        assert_eq!(result["status"], "ok", "{path}: {result}");
    }
    let result = call(
        &url,
        "good",
        "goat_call",
        json!({"path":"provider.list", "args":{"search":"a".repeat(200)}}),
    )
    .await;
    assert_eq!(result["status"], "ok", "{result}");
    let searches = host.provider_searches.lock().unwrap();
    assert_eq!(searches.len(), 4);
    assert!(searches[..3].iter().all(|s| s.as_deref() == Some("opus")));
    assert_eq!(searches[3].as_deref(), Some("a".repeat(200).as_str()));
}

#[tokio::test]
async fn terminal_validates_authorizes_before_key_and_replays() {
    let (url, host) = serve().await;
    let oversized = "x".repeat(16_385);
    for (path, args) in [
        ("terminal.list", json!({"host": "remote"})),
        ("terminal.list", json!({"unknown": true})),
        ("terminal.read", json!({"handle": ""})),
        ("terminal.read", json!({"handle": "h", "maxBytes": 0})),
        ("terminal.read", json!({"handle": "h", "maxBytes": 32_769})),
        ("terminal.read", json!({"handle": "h", "maxBytes": null})),
        ("terminal.read", json!({"handle": "h", "cursor": null})),
        ("terminal.read", json!({"handle": "h", "cursor": ""})),
        ("terminal.open", json!({"clientRequestId": ""})),
        ("terminal.open", json!({"clientRequestId": "   "})),
        (
            "terminal.write",
            json!({"handle": "h", "data": "", "clientRequestId": "k1"}),
        ),
        (
            "terminal.write",
            json!({"handle": "h", "data": oversized, "clientRequestId": "k1"}),
        ),
        (
            "terminal.clear",
            json!({"handle": "", "clientRequestId": "k1"}),
        ),
        (
            "terminal.restart",
            json!({"handle": "h", "clientRequestId": ""}),
        ),
        (
            "terminal.close",
            json!({"handle": "h", "clientRequestId": "k1", "extra": 1}),
        ),
    ] {
        let result = call(
            &url,
            "good",
            "goat_call",
            json!({"path": path, "args": args}),
        )
        .await;
        assert_eq!(
            result["error"]["reason"], "invalid_params",
            "{path} {args}: {result}"
        );
    }
    assert!(host.routes.lock().unwrap().is_empty());

    // Pre-key authorization failure must NOT burn the key: once authorized, the same key runs.
    host.deny_workspace_write.store(true, Ordering::SeqCst);
    let denied = call(
        &url,
        "good",
        "goat_call",
        json!({"path": "terminal.write", "args": {"handle": "h", "data": "ls\n", "clientRequestId": "w1"}}),
    )
    .await;
    assert_eq!(denied["error"]["reason"], "capability_denied", "{denied}");
    assert!(host.routes.lock().unwrap().is_empty());

    host.deny_workspace_write.store(false, Ordering::SeqCst);
    let ok = call(
        &url,
        "good",
        "goat_call",
        json!({"path": "terminal.write", "args": {"handle": "h", "data": "ls\n", "clientRequestId": "w1"}}),
    )
    .await;
    assert_eq!(ok["status"], "ok", "{ok}");
    let replay = call(
        &url,
        "good",
        "goat_call",
        json!({"path": "terminal.write", "args": {"handle": "h", "data": "ls\n", "clientRequestId": "w1"}}),
    )
    .await;
    assert_eq!(replay["status"], "ok", "{replay}");
    assert_eq!(host.routes.lock().unwrap().as_slice(), &["terminal.write"]);

    let conflict = call(
        &url,
        "good",
        "goat_call",
        json!({"path": "terminal.write", "args": {"handle": "h", "data": "pwd\n", "clientRequestId": "w1"}}),
    )
    .await;
    assert_eq!(
        conflict["error"]["reason"], "idempotency_mismatch",
        "{conflict}"
    );
    assert_eq!(host.routes.lock().unwrap().as_slice(), &["terminal.write"]);
}

#[tokio::test]
async fn workspace_search_bad_args_never_reach_host() {
    let (url, host) = serve().await;
    for args in [
        json!({"query":""}),
        json!({"query":" "}),
        json!({"query":"a".repeat(257)}),
        json!({"query":"a", "limit":0}),
        json!({"query":"a", "limit":101}),
        json!({"query":"a", "kind":"other"}),
        json!({"query":"a", "unknown":true}),
    ] {
        let before = host.routes.lock().unwrap().len();
        let result = call(
            &url,
            "good",
            "goat_call",
            json!({"path":"workspace.search", "args":args}),
        )
        .await;
        assert_eq!(result["error"]["reason"], "invalid_params", "{result}");
        assert_eq!(host.routes.lock().unwrap().len(), before);
    }
}

#[tokio::test]
async fn project_create_checks_authority_before_keys_and_replays() {
    let (url, host) = serve().await;
    for args in [
        json!({"title":"one"}),
        json!({"title":"one","clientRequestId":""}),
        json!({"title":"one","clientRequestId":"x","host":null}),
    ] {
        let result = call(
            &url,
            "parent",
            "goat_call",
            json!({"path":"project.create", "args":args}),
        )
        .await;
        assert_eq!(result["error"]["reason"], "invalid_params");
    }
    assert_eq!(host.caller_calls.load(Ordering::SeqCst), 0);
    let input = json!({"title":"one","clientRequestId":"x"});
    let denied = call(
        &url,
        "worker",
        "goat_call",
        json!({"path":"project.create","args":input}),
    )
    .await;
    assert_eq!(denied["error"]["reason"], "bots_only");
    assert!(host.routes.lock().unwrap().is_empty());
    let first = call(
        &url,
        "parent",
        "goat_call",
        json!({"path":"project.create","args":input}),
    )
    .await;
    assert_eq!(first["status"], "ok");
    assert_eq!(
        first,
        call(
            &url,
            "parent",
            "goat_call",
            json!({"path":"project.create","args":input})
        )
        .await
    );
    host.parent_is_worker.store(true, Ordering::SeqCst);
    let changed_role = call(
        &url,
        "parent",
        "goat_call",
        json!({"path":"project.create","args":input}),
    )
    .await;
    assert_eq!(changed_role["error"]["reason"], "bots_only");
    host.parent_is_worker.store(false, Ordering::SeqCst);
    assert_eq!(
        first,
        call(
            &url,
            "parent",
            "goat_call",
            json!({"path":"project.create","args":input})
        )
        .await
    );
    let denied_again = call(
        &url,
        "worker",
        "goat_call",
        json!({"path":"project.create","args":input}),
    )
    .await;
    assert_eq!(denied, denied_again);
    let conflict = call(
        &url,
        "parent",
        "goat_call",
        json!({"path":"project.create","args":{"title":"different","clientRequestId":"x"}}),
    )
    .await;
    assert_eq!(conflict["error"]["reason"], "idempotency_mismatch");
    assert_eq!(host.routes.lock().unwrap().as_slice(), &["project.create"]);
}

#[tokio::test]
async fn project_update_checks_authority_before_keys_and_replays() {
    let (url, host) = serve().await;
    for args in [
        json!({"projectId":"p","title":"one"}),
        json!({"projectId":"p","title":"one","clientRequestId":""}),
        json!({"projectId":"p","title":"one","clientRequestId":"x","host":null}),
    ] {
        let result = call(
            &url,
            "parent",
            "goat_call",
            json!({"path":"project.update", "args":args}),
        )
        .await;
        assert_eq!(result["error"]["reason"], "invalid_params");
    }
    assert_eq!(host.caller_calls.load(Ordering::SeqCst), 0);
    let input = json!({"projectId":"p","title":"one","clientRequestId":"x"});
    let denied = call(
        &url,
        "worker",
        "goat_call",
        json!({"path":"project.update","args":input}),
    )
    .await;
    assert_eq!(denied["error"]["reason"], "not_allowed");
    assert!(host.routes.lock().unwrap().is_empty());
    let first = call(
        &url,
        "parent",
        "goat_call",
        json!({"path":"project.update","args":input}),
    )
    .await;
    assert_eq!(first["status"], "ok");
    assert_eq!(
        first,
        call(
            &url,
            "parent",
            "goat_call",
            json!({"path":"project.update","args":input})
        )
        .await
    );
    host.parent_is_worker.store(true, Ordering::SeqCst);
    let changed_role = call(
        &url,
        "parent",
        "goat_call",
        json!({"path":"project.update","args":input}),
    )
    .await;
    assert_eq!(changed_role["error"]["reason"], "not_allowed");
    host.parent_is_worker.store(false, Ordering::SeqCst);
    assert_eq!(
        first,
        call(
            &url,
            "parent",
            "goat_call",
            json!({"path":"project.update","args":input})
        )
        .await
    );
    let denied_again = call(
        &url,
        "worker",
        "goat_call",
        json!({"path":"project.update","args":input}),
    )
    .await;
    assert_eq!(denied, denied_again);
    let conflict = call(
        &url,
        "parent",
        "goat_call",
        json!({"path":"project.update","args":{"projectId":"p","title":"different","clientRequestId":"x"}}),
    )
    .await;
    assert_eq!(conflict["error"]["reason"], "idempotency_mismatch");
    assert_eq!(host.routes.lock().unwrap().as_slice(), &["project.update"]);
}

#[tokio::test]
async fn workspace_write_validates_and_authorizes_before_replay() {
    let (url, host) = serve().await;
    for args in [
        json!({"path":"x","contents":"a","expectedVersion":null}),
        json!({"path":"x","contents":"a","expectedVersion":null,"clientRequestId":""}),
        json!({"path":"../x","contents":"a","expectedVersion":null,"clientRequestId":"k"}),
        json!({"path":"x","contents":"a".repeat(32769),"expectedVersion":null,"clientRequestId":"k"}),
        json!({"path":"x","contents":"a","expectedVersion":null,"clientRequestId":"k","host":null}),
        json!({"path":"x","contents":"a","clientRequestId":"k"}),
    ] {
        let result = call(
            &url,
            "parent",
            "goat_call",
            json!({"path":"workspace.write","args":args}),
        )
        .await;
        assert_eq!(result["error"]["reason"], "invalid_params", "{result}");
    }
    assert_eq!(host.caller_calls.load(Ordering::SeqCst), 0);
    let args = json!({"path":"x","contents":"a","expectedVersion":null,"clientRequestId":"k"});
    let first = call(
        &url,
        "parent",
        "goat_call",
        json!({"path":"workspace.write","args":args}),
    )
    .await;
    assert_eq!(first["status"], "ok");
    assert_eq!(
        first,
        call(
            &url,
            "parent",
            "goat_call",
            json!({"path":"workspace.write","args":args})
        )
        .await
    );
    host.deny_workspace_write.store(true, Ordering::SeqCst);
    assert_eq!(
        call(
            &url,
            "parent",
            "goat_call",
            json!({"path":"workspace.write","args":args})
        )
        .await["error"]["reason"],
        "edit_mode_required"
    );
    host.deny_workspace_write.store(false, Ordering::SeqCst);
    assert_eq!(call(&url, "parent", "goat_call", json!({"path":"workspace.write","args":{"path":"x","contents":"b","expectedVersion":null,"clientRequestId":"k"}})).await["error"]["reason"], "idempotency_mismatch");
    let worker = call(&url, "worker", "goat_call", json!({"path":"workspace.write","args":{"path":"x","contents":"a","expectedVersion":null,"clientRequestId":"worker"}})).await;
    assert_eq!(worker["status"], "ok");
}
