#[tokio::test]
async fn outbound_caps_lift_grok_fx_acp_preserve_write_receipts_handoffs_and_read_cursors_over_http()
 {
    let (url, host) = serve().await;

    // 1. Grok, fx, and acpRegistry get 32 KiB (NOT 8 KiB) while Antigravity keeps 8 KiB.
    // R1-L2 (#4348) keeps every single describe entry under 7,500 B, so a batched `paths` describe
    // of three project.* entries (~17 KiB) sits between the 8 KiB and 32 KiB caps.
    let between_caps = json!({"paths": ["project.create", "project.update", "project.read"], "detail": "full", "includeOutputSchema": true});
    for token in ["grok", "fx", "acpRegistry"] {
        let res = call(&url, token, "goat_describe", between_caps.clone()).await;
        assert_eq!(res["status"], "ok", "{token}: {res}");
        assert!(
            res.get("truncated").is_none(),
            "{token} should not truncate ~17 KiB payload under 32 KiB cap"
        );
        let bytes = res.to_string().len();
        assert!(
            bytes > super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES && bytes < 32 * 1024,
            "{token}: payload must sit between the 8 KiB and 32 KiB caps, got {bytes}"
        );
    }
    // Antigravity's 8 KiB cap applies: whole entries that fit, the rest deferred (M1-M2).
    let agy_desc = call(&url, "antigravity", "goat_describe", between_caps).await;
    assert!(agy_desc.get("truncated").is_none(), "{agy_desc}");
    assert!(agy_desc.to_string().len() <= super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
    assert!(
        !agy_desc["value"]["deferred"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "{agy_desc}"
    );
    let cap_hint = format!(
        "{} B tool-result cap",
        super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES
    );
    assert!(
        agy_desc["value"]["next"]
            .as_str()
            .is_some_and(|next| next.contains(&cap_hint)),
        "{agy_desc}"
    );

    // 2. Write receipts (both direct and via goat_call) are NEVER truncated even > 32 KiB on Antigravity.
    host.large_write_receipt.store(true, Ordering::SeqCst);
    let via_call = call(
        &url,
        "antigravity-parent",
        "goat_call",
        json!({"path": "thread.launch", "args": {"title": "Build", "clientRequestId": "w-cap-1"}}),
    )
    .await;
    assert_eq!(via_call["status"], "ok", "{via_call}");
    assert!(via_call.get("truncated").is_none());
    assert_eq!(via_call["value"]["receiptId"], "launch-rcpt-1");
    assert_eq!(
        via_call["value"]["details"].as_str().unwrap().len(),
        36 * 1024
    );

    let direct_write = call(
        &url,
        "antigravity-parent",
        "goat_thread_launch",
        json!({"title": "Build direct", "clientRequestId": "w-cap-2"}),
    )
    .await;
    assert_eq!(direct_write["status"], "ok", "{direct_write}");
    assert!(direct_write.get("truncated").is_none());
    assert_eq!(
        direct_write["value"]["details"].as_str().unwrap().len(),
        36 * 1024
    );

    // 3. needs_human handoffs are NEVER truncated even > 8 KiB on Antigravity.
    let handoff = call(
        &url,
        "antigravity",
        "goat_call",
        json!({
            "path": "handoff.create",
            "args": {
                "label": "Big secret handoff",
                "reason": "Need credential",
                "clientRequestId": "nh-cap-1",
                "wait": false
            }
        }),
    )
    .await;
    assert_eq!(handoff["status"], "needs_human", "{handoff}");
    assert!(handoff.get("truncated").is_none());
    assert!(handoff["handoff"]["title"].as_str().unwrap().len() > 12 * 1024);

    // 4. Oversized reads via goat_call ARE truncated (using target's read effect, NOT surface.call's
    //    destructive effect) AND preserve paging cursors.
    host.large_read_response.store(true, Ordering::SeqCst);
    let paged_read = call(
        &url,
        "antigravity",
        "goat_call",
        json!({"path": "thread.list", "args": {}}),
    )
    .await;
    assert_eq!(paged_read["status"], "ok");
    assert_eq!(paged_read["truncated"], true);
    assert_eq!(
        paged_read["maxBytes"].as_u64().unwrap(),
        super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES as u64
    );
    assert_eq!(paged_read["nextCursor"], "thr-next-cursor-42");
    assert_eq!(paged_read["nextTextOffset"], 8192);
    assert_eq!(paged_read["cursor"], "thr-cur-41");
    assert_eq!(paged_read["paging"]["nextCursor"], "thr-next-cursor-42");
    assert_eq!(paged_read["paging"]["total"], 120);
    assert_eq!(paged_read["paging"]["returned"], 20);
    assert_eq!(paged_read["paging"]["hasMore"], true);
}

#[tokio::test]
async fn docs_and_environment_read_validate_and_dispatch_over_http() {
    let (url, _host) = serve().await;

    // Describe finds docs.search, docs.read, and environment.read.
    let described = call(
        &url,
        "good",
        "goat_describe",
        json!({ "paths": ["docs.search", "docs.read", "environment.read"] }),
    )
    .await;
    assert_eq!(described["status"], "ok", "{described}");
    assert_eq!(described["value"]["entries"].as_array().unwrap().len(), 3);

    // Valid calls pass schema validation and route through dispatch_extra.
    for (path, args) in [
        (
            "docs.search",
            json!({ "query": "worktrees", "limit": 5, "scope": "bundled", "cursor": "offset:0" }),
        ),
        ("docs.read", json!({})),
        (
            "docs.read",
            json!({ "path": "bundled/worktrees.md", "startLine": 1, "maxLines": 50 }),
        ),
        (
            "docs.read",
            json!({ "page": "bundled/worktrees.md", "section": "goat.json Fields", "cursor": "line:1" }),
        ),
        ("environment.read", json!({ "includeToolchains": false })),
    ] {
        let res = call(
            &url,
            "good",
            "goat_call",
            json!({ "path": path, "args": args }),
        )
        .await;
        assert_eq!(res["status"], "ok", "{path}: {res}");
    }

    // Unknown fields are rejected before reaching the host.
    for (path, args) in [
        (
            "docs.search",
            json!({ "query": "worktrees", "bogus": true }),
        ),
        (
            "docs.read",
            json!({ "path": "bundled/worktrees.md", "extra": 1 }),
        ),
        ("environment.read", json!({ "dumpEnv": true })),
    ] {
        let res = call(
            &url,
            "good",
            "goat_call",
            json!({ "path": path, "args": args }),
        )
        .await;
        assert_eq!(res["status"], "error", "{path}: {res}");
        assert_eq!(res["error"]["reason"], "invalid_params", "{path}: {res}");
    }
}

#[tokio::test]
async fn appearance_and_machine_color_paths_validate_keys_and_replay_idempotently() {
    let (url, host) = serve().await;

    // Blank clientRequestId is refused before resolving the caller.
    for (path, args) in [
        (
            "appearance.theme_set",
            json!({"themeId": "studio", "clientRequestId": "   "}),
        ),
        (
            "machine.color_set",
            json!({"color": "#0169cc", "clientRequestId": ""}),
        ),
    ] {
        let res = call(
            &url,
            "parent",
            "goat_call",
            json!({"path": path, "args": args}),
        )
        .await;
        assert_eq!(res["error"]["reason"], "invalid_params", "{path}: {res}");
    }
    assert_eq!(host.caller_calls.load(Ordering::SeqCst), 0);

    // appearance.theme_read routes cleanly.
    let read_res = call(
        &url,
        "parent",
        "goat_call",
        json!({"path": "appearance.theme_read", "args": {}}),
    )
    .await;
    assert_eq!(read_res["status"], "ok", "{read_res}");

    // appearance.theme_set and machine.color_set execute once per key and replay.
    let theme_req = json!({
        "path": "appearance.theme_set",
        "args": {"themeId": "studio", "clientRequestId": "theme-key-1"}
    });
    let first = call(&url, "parent", "goat_call", theme_req.clone()).await;
    let second = call(&url, "parent", "goat_call", theme_req).await;
    assert_eq!(first["status"], "ok", "{first}");
    assert_eq!(second, first);

    let color_req = json!({
        "path": "machine.color_set",
        "args": {"color": "#0169cc", "clientRequestId": "color-key-1"}
    });
    let c1 = call(&url, "parent", "goat_call", color_req.clone()).await;
    let c2 = call(&url, "parent", "goat_call", color_req).await;
    assert_eq!(c1["status"], "ok", "{c1}");
    assert_eq!(c2, c1);

    assert_eq!(
        host.routes.lock().unwrap().as_slice(),
        &[
            "appearance.theme_read",
            "appearance.theme_set",
            "machine.color_set"
        ]
    );
    // Both appearance.theme_set and machine.color_set pass through authorize_control_write
    // (on each call, including idempotent replay before key reservation).
    assert!(host.control_write_auth_calls.load(Ordering::SeqCst) >= 2);

    // When control-plane approval is required, appearance writes return needs_human without burning keys.
    host.control_write_needs_human.store(true, Ordering::SeqCst);
    let gated_theme = call(
        &url,
        "parent",
        "goat_call",
        json!({
            "path": "appearance.theme_set",
            "args": {"themeId": "gated", "clientRequestId": "theme-key-gated"}
        }),
    )
    .await;
    assert_eq!(gated_theme["status"], "needs_human", "{gated_theme}");
    let gated_color = call(
        &url,
        "parent",
        "goat_call",
        json!({
            "path": "machine.color_set",
            "args": {"color": "#0169cc", "clientRequestId": "color-key-gated"}
        }),
    )
    .await;
    assert_eq!(gated_color["status"], "needs_human", "{gated_color}");

    // `theme.set` and `goat_theme_set` resolve as aliases of `appearance.theme_set` across
    // describe, dispatch, authorization, and idempotency replay.
    host.control_write_needs_human
        .store(false, Ordering::SeqCst);
    for alias in ["theme.set", "goat_theme_set"] {
        let described = call(&url, "parent", "goat_describe", json!({ "path": alias })).await;
        assert_eq!(described["status"], "ok", "{alias}: {described}");
        assert_eq!(described["value"]["entry"]["path"], "appearance.theme_set");
    }

    let alias_req = json!({
        "path": "theme.set",
        "args": {"themeId": "studio", "clientRequestId": "theme-key-1"}
    });
    let alias_replay = call(&url, "parent", "goat_call", alias_req).await;
    assert_eq!(
        alias_replay, first,
        "theme.set must share idempotency key domain with appearance.theme_set"
    );

    let direct_alias = call(
        &url,
        "parent",
        "goat_theme_set",
        json!({"themeId": "alias-fresh", "clientRequestId": "theme-alias-fresh"}),
    )
    .await;
    assert_eq!(direct_alias["status"], "ok", "{direct_alias}");
    assert_eq!(
        host.routes.lock().unwrap().last().copied(),
        Some("appearance.theme_set")
    );

    host.control_write_needs_human.store(true, Ordering::SeqCst);
    let gated_alias = call(
        &url,
        "parent",
        "goat_call",
        json!({
            "path": "theme.set",
            "args": {"themeId": "gated-alias", "clientRequestId": "theme-alias-gated"}
        }),
    )
    .await;
    assert_eq!(gated_alias["status"], "needs_human", "{gated_alias}");
}

#[tokio::test]
async fn provider_diagnosis_argument_validation() {
    let (url, _) = serve().await;
    for (path, args) in [
        ("provider.diagnose", json!({"host":""})),
        ("provider.diagnose", json!({"host":null})),
        ("provider.diagnose", json!({"instanceId":null})),
        ("provider.diagnose", json!({"driver":3})),
        ("provider.diagnose", json!({"unknown":true})),
        ("provider.addable_list", json!({"host":""})),
        ("provider.addable_list", json!({"host":null})),
        ("provider.addable_list", json!({"unknown":true})),
    ] {
        let result = call(&url, "good", "goat_call", json!({"path":path,"args":args})).await;
        assert_eq!(result["error"]["reason"], "invalid_params", "{result}");
    }
    for (path, args) in [
        ("provider.diagnose", json!({"host":"remote"})),
        ("provider.addable_list", json!({"host":"remote"})),
    ] {
        let result = call(&url, "good", "goat_call", json!({"path":path,"args":args})).await;
        assert_eq!(result["status"], "ok", "{result}");
    }
}

#[test]
fn memory_search_scope_v1_and_v2_decode() {
    use goat2_contracts::MemoryScope;
    let entry = entry("memory.search").unwrap();
    let schema = jsonschema::validator_for(&entry["inputSchema"]).unwrap();
    for scope in [
        json!("thread"),
        json!({"kind":"user"}),
        json!({"kind":"project", "projectKey":{"kind":"repository", "groupingKey":"repo"}}),
        json!({"kind":"thread", "thread":{"environmentId":"local", "threadId":"own"}}),
    ] {
        assert!(schema.is_valid(&json!({"query":"x", "scope":scope})));
    }
    for scope in [json!("user"), json!({"kind":"user"})] {
        let args: api::MemorySearchArgs =
            serde_json::from_value(json!({"query":"x", "scope":scope})).unwrap();
        assert_eq!(args.scope, Some(MemoryScope::User));
    }
    for key in [
        json!("repo"),
        json!({"kind":"repository", "groupingKey":"repo"}),
        json!({"kind":"explicit", "sharedProjectId":"repo"}),
    ] {
        let args: api::MemorySearchArgs = serde_json::from_value(
            json!({"query":"x", "scope":{"kind":"project", "projectKey":key}}),
        )
        .unwrap();
        assert_eq!(args.scope, Some(MemoryScope::Project));
        assert_eq!(args.project_key.as_deref(), Some("repo"));
    }
    for thread in [
        json!("own"),
        json!({"environmentId":"local", "threadId":"own"}),
    ] {
        let args: api::MemorySearchArgs = serde_json::from_value(
            json!({"query":"x", "scope":{"kind":"thread", "thread":thread, "projectKey":"repo"}}),
        )
        .unwrap();
        assert_eq!(args.scope, Some(MemoryScope::Thread));
        assert_eq!(args.thread_id.as_deref(), Some("own"));
        assert_eq!(args.project_key.as_deref(), Some("repo"));
    }
    let args: api::MemorySearchArgs =
        serde_json::from_value(json!({"query":"x", "scope":"thread", "threadId":"own"})).unwrap();
    assert_eq!(args.thread_id.as_deref(), Some("own"));
    assert!(
        serde_json::from_value::<api::MemorySearchArgs>(
            json!({"query":"x", "scope":{"kind":"thread", "thread":"other"}, "threadId":"own"})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<api::MemorySearchArgs>(json!({"query":"x", "mode":"substring"}))
            .is_err()
    );
}

/// S1b: `botWorkKind` on thread.start, thread.launch, task.create and ssh.thread_launch takes
/// coding or general only; null or another value is `invalid_params` before the host sees it.
#[tokio::test]
async fn bot_work_kind_is_closed_and_absent_only_at_dispatch() {
    let (url, host) = serve().await;
    let cases = [
        ("thread.start", json!({"task": "t"})),
        ("thread.launch", json!({"title": "t"})),
        ("task.create", json!({"task": "t"})),
        (
            "ssh.thread_launch",
            json!({"host": "h", "cwd": "/tmp", "title": "t"}),
        ),
    ];
    for (path, base) in &cases {
        for bad in [Value::Null, json!("chore"), json!("Coding"), json!(1)] {
            let mut args = base.clone();
            args["botWorkKind"] = bad.clone();
            let before = host.routes.lock().unwrap().len();
            let result = call(
                &url,
                "good",
                "goat_call",
                json!({"path": path, "args": args}),
            )
            .await;
            assert_eq!(
                result["error"]["reason"], "invalid_params",
                "{path} {bad}: {result}"
            );
            assert_eq!(
                host.routes.lock().unwrap().len(),
                before,
                "{path} {bad} reached the host"
            );
        }
    }
    for (path, base) in &cases {
        for kind in ["coding", "general"] {
            let mut args = base.clone();
            args["botWorkKind"] = json!(kind);
            let result = call(
                &url,
                "good",
                "goat_call",
                json!({"path": path, "args": args}),
            )
            .await;
            assert_ne!(
                result["error"]["reason"], "invalid_params",
                "{path} {kind}: {result}"
            );
        }
    }
}

#[tokio::test]
async fn tier1_thread_interrupt_accepts_optional_run_id_locally() {
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_with(Some(dir.path().to_path_buf())).await;
    let invoke = |args: Value| {
        call(
            &url,
            "good",
            "goat_call",
            json!({"path": "thread.interrupt", "args": args}),
        )
    };
    // Omitting runId succeeds locally and replays idempotently with the same clientRequestId.
    let no_run = json!({"threadId": "child", "clientRequestId": "int-no-run-1"});
    let first = invoke(no_run.clone()).await;
    assert_eq!(first["status"], "ok", "{first}");
    assert_eq!(invoke(no_run).await, first);
    assert_eq!(host.routes.lock().unwrap().len(), 1);

    // Passing a blank runId is still rejected.
    let blank_run = json!({"threadId": "child", "runId": "   ", "clientRequestId": "int-blank-1"});
    assert_eq!(invoke(blank_run).await["error"]["reason"], "invalid_params");
}

#[tokio::test]
async fn tier1_history_reads_bounded_by_semaphore_of_two() {
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_with(Some(dir.path().to_path_buf())).await;
    host.history_read_delay_ms.store(40, Ordering::SeqCst);

    let (r0, r1, r2, r3, r4, r5) = tokio::join!(
        call(
            &url,
            "good",
            "goat_call",
            json!({"path": "thread.read", "args": {"threadId": "t1"}}),
        ),
        call(
            &url,
            "good",
            "goat_call",
            json!({"path": "thread.list", "args": {}}),
        ),
        call(
            &url,
            "good",
            "goat_call",
            json!({"path": "thread.search", "args": {"query": "hello"}}),
        ),
        call(
            &url,
            "good",
            "goat_call",
            json!({"path": "thread.read", "args": {"threadId": "t2"}}),
        ),
        call(
            &url,
            "good",
            "goat_call",
            json!({"path": "thread.list", "args": {}}),
        ),
        call(
            &url,
            "good",
            "goat_call",
            json!({"path": "thread.search", "args": {"query": "world"}}),
        ),
    );
    let results = [r0, r1, r2, r3, r4, r5];
    for (idx, res) in results.iter().enumerate() {
        assert_eq!(res["status"], "ok", "call #{idx} failed: {res}");
    }
    let max_in_flight = host.history_max_in_flight.load(Ordering::SeqCst);
    assert!(
        (1..=HISTORY_READ_CONCURRENCY_LIMIT).contains(&max_in_flight),
        "expected concurrent history reads bounded to <= {}, observed peak {}",
        HISTORY_READ_CONCURRENCY_LIMIT,
        max_in_flight
    );
    assert_eq!(host.history_in_flight.load(Ordering::SeqCst), 0);
}
