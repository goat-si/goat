#[tokio::test]
async fn goat_describe_parity_stop_words_tfidf_multi_tier_nearest_availability_coverage_and_host() {
    let (url, _) = serve().await;

    // 1. Stop-word stripping + TF-IDF ranking: "send a message to a thread" ranks thread.send #1.
    let ranked = call(
        &url,
        "parent",
        "goat_describe",
        json!({"query": "send a message to a thread"}),
    )
    .await;
    assert_eq!(ranked["status"], "ok", "{ranked}");
    assert_eq!(ranked["value"]["mode"], "all");
    let entries = ranked["value"]["entries"].as_array().unwrap();
    assert_eq!(entries[0]["path"], "thread.send", "{entries:?}");
    assert_eq!(entries[0]["match"], "all");
    assert_eq!(
        ranked["value"]["coverage"]["ignoredWords"],
        json!(["a", "to"])
    );
    assert_eq!(ranked["value"]["coverage"]["resources"], json!("all"));
    assert_eq!(
        ranked["value"]["coverage"]["fields"],
        json!(["path", "name", "summary", "description", "guide"])
    );
    assert_eq!(ranked["value"]["coverage"]["notServed"], 0);

    // 2. Multi-tier retention: exact + all + partial all retained in tier priority order.
    let multi = call(
        &url,
        "parent",
        "goat_describe",
        json!({"query": "thread.send", "limit": 50}),
    )
    .await;
    assert_eq!(multi["value"]["mode"], "exact");
    let multi_entries = multi["value"]["entries"].as_array().unwrap();
    assert_eq!(multi_entries[0]["path"], "thread.send");
    assert_eq!(multi_entries[0]["match"], "exact");
    assert!(multi_entries.iter().any(|e| e["match"] == "all"));
    assert!(multi_entries.iter().any(|e| e["match"] == "partial"));
    for item in multi_entries {
        assert!(item["matchedWords"].is_array());
        assert!(item["unmatchedWords"].is_array());
        assert!(item["available"].is_object());
    }

    // 3. Levenshtein nearest-match suggestions for typos (paths, unknown path, zero-match query).
    let typo_path = call(
        &url,
        "parent",
        "goat_describe",
        json!({"path": "thred.send"}),
    )
    .await;
    assert_eq!(typo_path["value"]["depth"], "search", "{typo_path}");
    assert!(
        typo_path["value"]["entries"]
            .as_array()
            .is_some_and(|e| e.iter().any(|e| e["path"] == "thread.send")),
        "{typo_path}"
    );

    let typo_paths = call(
        &url,
        "parent",
        "goat_describe",
        json!({"paths": ["thread.launc"]}),
    )
    .await;
    assert_eq!(
        typo_paths["value"]["missing"][0]["nearest"][0],
        json!("thread.launch")
    );

    let none_query = call(
        &url,
        "parent",
        "goat_describe",
        json!({"query": "thred.snd"}),
    )
    .await;
    assert_eq!(none_query["value"]["mode"], "none");
    assert_eq!(none_query["value"]["total"], 0);
    assert_eq!(none_query["value"]["nearest"][0], json!("thread.send"));
    assert!(
        none_query["value"]["next"]
            .as_str()
            .unwrap()
            .contains("No path shares a word with this query")
    );

    // 4. Caller availability + coverage.unavailableToCaller + coverage.notServed.
    let parent_report = call(
        &url,
        "parent",
        "goat_describe",
        json!({"query": "report result", "path": "thread", "limit": 50}),
    )
    .await;
    assert_eq!(
        parent_report["value"]["coverage"]["resources"],
        json!(["thread"])
    );
    assert_eq!(parent_report["value"]["coverage"]["unavailableToCaller"], 1);
    let report_item = parent_report["value"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["path"] == "thread.report_result")
        .unwrap();
    assert_eq!(report_item["available"]["now"], false);
    assert_eq!(
        report_item["available"]["reason"],
        "Only worker threads can report results."
    );

    let worker_report = call(
        &url,
        "worker",
        "goat_describe",
        json!({"path": "thread.report_result"}),
    )
    .await;
    assert_eq!(
        worker_report["value"]["entry"]["available"],
        json!({"now": true})
    );

    let untrusted_unrelated = call(
        &url,
        "untrusted",
        "goat_describe",
        json!({"query": "memory forget"}),
    )
    .await;
    assert_eq!(untrusted_unrelated["value"]["coverage"]["notServed"], 0);

    let untrusted_screen = call(
        &url,
        "untrusted",
        "goat_describe",
        json!({"query": "screen cell"}),
    )
    .await;
    assert_eq!(untrusted_screen["value"]["coverage"]["notServed"], 1);

    let save_secret = json!({"query": "save secret vault"});
    let save_secret = call(&url, "parent", "goat_describe", save_secret).await;
    assert_eq!(save_secret["value"]["entries"][0]["path"], "secret.set", "{save_secret}");

    // 5. Describe aliases, honest remote host refusal, and input validation.
    let alias_resource = call(
        &url,
        "parent",
        "goat_describe",
        json!({"resource": "thread"}),
    )
    .await;
    assert_eq!(alias_resource["value"]["depth"], "resource");
    assert_eq!(alias_resource["value"]["resource"], "thread");

    let alias_rv = call(
        &url,
        "parent",
        "goat_describe",
        json!({"resource": "thread", "verb": "send"}),
    )
    .await;
    assert_eq!(alias_rv["value"]["depth"], "path");
    assert_eq!(alias_rv["value"]["entry"]["path"], "thread.send");

    let remote_host = call(
        &url,
        "parent",
        "goat_describe",
        json!({"query": "thread", "host": "mac-studio"}),
    )
    .await;
    // goat_describe takes no host until remote describe is routed (MCP-D21).
    assert_eq!(remote_host["status"], "error");
    assert_eq!(
        remote_host["error"]["reason"], "invalid_params",
        "{remote_host}"
    );

    for invalid_req in [
        json!({"host": ""}),
        json!({"host": "   "}),
        json!({"host": null}),
        json!({"query": "thread", "limit": 0}),
        json!({"query": "x".repeat(501)}),
        json!({"verb": "send"}),
        json!({"path": "thread.send", "name": "thread.list"}),
        json!({"paths": []}),
        json!({"paths": ["a","b","c","d","e","f","g","h","i","j","k"]}),
        json!({"paths": ["thread.list"], "query": "thread"}),
        json!({"paths": ["thread.list"], "path": "thread"}),
        json!({"paths": [""]}),
    ] {
        let res = call(&url, "parent", "goat_describe", invalid_req).await;
        assert_eq!(res["error"]["reason"], "invalid_params", "{res}");
    }
}

#[tokio::test]
async fn goat_call_aliases_validation_meta_hop_blocking_and_no_dead_core_signatures() {
    // Zero dead paths in core_signatures.
    for path in super::CORE_SIGNATURE_PATHS {
        assert!(
            super::registry().iter().any(|e| e["path"] == *path),
            "dead path in CORE_SIGNATURE_PATHS: {path}"
        );
    }

    let (url, host) = serve().await;

    // Valid alias spellings: {name, arguments}, {tool, input}, {resource, verb, args}, matching combos, null payload.
    for payload in [
        json!({"name": "thread.read", "arguments": {"threadId": "child"}}),
        json!({"tool": "goat_thread_read", "input": {"threadId": "child"}}),
        json!({"resource": "thread", "verb": "read", "args": {"threadId": "child"}}),
        json!({
            "path": "thread.read",
            "name": "thread.read",
            "resource": "thread",
            "verb": "read",
            "args": {"threadId": "child"},
            "arguments": {"threadId": "child"},
            "input": {"threadId": "child"}
        }),
        json!({"name": "thread.list", "arguments": null}),
    ] {
        let res = call(&url, "good", "goat_call", payload.clone()).await;
        assert_eq!(res["status"], "ok", "{payload}: {res}");
    }
    assert_eq!(
        host.routes.lock().unwrap().as_slice(),
        &[
            "thread.read",
            "thread.read",
            "thread.read",
            "thread.read",
            "thread.list"
        ]
    );

    // Invalid/conflicting/unknown/meta-hop payloads are refused fail-closed before dispatch.
    let before = host.routes.lock().unwrap().len();
    for bad in [
        json!({}),
        json!({"path": "thread.read", "name": "thread.list"}),
        json!({"path": "thread.read", "resource": "thread", "verb": "list"}),
        json!({"resource": "thread"}),
        json!({"verb": "read"}),
        json!({"path": "thread.list", "args": {"limit": 1}, "arguments": {"limit": 2}}),
        json!({"path": "thread.list", "args": {"limit": 1}, "input": {"limit": 2}}),
        json!({"path": "thread.list", "args": "not-an-object"}),
        json!({"path": "thread.list", "unknownKey": true}),
        // Meta-hop blocked across all alias spellings
        json!({"name": "surface.call", "arguments": {"path": "thread.list"}}),
        json!({"tool": "goat_call", "input": {"path": "thread.list"}}),
        json!({"tool": "goat_surface_call", "input": {"path": "thread.list"}}),
        json!({"resource": "surface", "verb": "call", "args": {"path": "thread.list"}}),
        json!({"name": "goat_describe", "arguments": {}}),
        json!({"resource": "surface", "verb": "describe", "args": {}}),
    ] {
        let res = call(&url, "good", "goat_call", bad.clone()).await;
        assert_eq!(
            res["error"]["reason"], "invalid_params",
            "expected invalid_params for {bad}: {res}"
        );
    }
    assert_eq!(host.routes.lock().unwrap().len(), before);
}

/// Antigravity (gemini) read goat_call's listed schema, saw every target field optional and called
/// it with only {args}; the ACP approval guard then refused the unresolvable call. tools/list now
/// advertises only the canonical {path, args} with path required, and the server still resolves
/// the legacy aliases for callers that already send them.
#[tokio::test]
async fn goat_call_lists_only_required_path_and_args_and_still_resolves_legacy_aliases() {
    let (url, host) = serve().await;
    let list = rpc(&url, "good", "tools/list", json!({})).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    let goat_call = tools
        .iter()
        .find(|t| t["name"] == "goat_call")
        .expect("goat_call listed");
    let schema = &goat_call["inputSchema"];
    let mut properties: Vec<&str> = schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    properties.sort_unstable();
    assert_eq!(properties, ["args", "path"], "{schema}");
    assert_eq!(schema["required"], json!(["path"]), "{schema}");
    let validator = jsonschema::validator_for(schema).unwrap();
    assert!(validator.is_valid(&json!({"path": "thread.list", "args": {}})));
    for missing_path in [
        json!({"args": {"threadId": "child"}}),
        json!({"args": {}, "toolSummary": "read a thread"}),
        json!({"name": "thread.read", "arguments": {"threadId": "child"}}),
    ] {
        assert!(!validator.is_valid(&missing_path), "{missing_path}");
    }

    // Unlisted aliases stay accepted server side, so callers that already send them keep working.
    for payload in [
        json!({"name": "thread.read", "arguments": {"threadId": "child"}}),
        json!({"tool": "goat_thread_read", "input": {"threadId": "child"}}),
        json!({"resource": "thread", "verb": "read", "args": {"threadId": "child"}}),
    ] {
        let res = call(&url, "good", "goat_call", payload.clone()).await;
        assert_eq!(res["status"], "ok", "{payload}: {res}");
    }
    assert_eq!(
        host.routes.lock().unwrap().as_slice(),
        &["thread.read", "thread.read", "thread.read"]
    );

    // A call with no target is still refused before dispatch.
    let res = call(
        &url,
        "good",
        "goat_call",
        json!({"args": {"threadId": "child"}}),
    )
    .await;
    assert_eq!(res["error"]["reason"], "invalid_params", "{res}");
    assert_eq!(host.routes.lock().unwrap().len(), 3);
}

/// Drops the whitespace that carries no meaning in a TypeScript declaration (next to punctuation),
/// so the spaced and the compact spelling of a contract compare equal. A space between two words
/// stays, as one space.
fn compact_ts(source: &str) -> String {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut compact = String::with_capacity(source.len());
    for token in source.split_whitespace() {
        if compact.ends_with(is_word) && token.starts_with(is_word) {
            compact.push(' ');
        }
        compact.push_str(token);
    }
    compact
}

#[tokio::test]
async fn goat_screen_run_metadata_and_screen_target_api_parity() {
    let (url, _) = serve().await;
    let list = rpc(&url, "good", "tools/list", json!({})).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    for tool in tools {
        assert_eq!(
            tool["_meta"]["anthropic/alwaysLoad"], true,
            "missing alwaysLoad on {}",
            tool["name"]
        );
    }

    let described = call(&url, "good", "goat_describe", json!({"path": "screen.run"})).await;
    assert_eq!(described["status"], "ok", "{described}");
    let guide = compact_ts(described["value"]["entry"]["guide"].as_str().unwrap());
    for needle in [
        "screen-target/36",
        "ElementHandle",
        "interface TargetBase",
        "interface Tab extends TargetBase",
        "interface App extends TargetBase",
        "type Done = { ok: true; verdict: \"confirmed\" | \"unverifiable\" | \"suspected_noop\"",
        "pixelWidth",
        "pixelHeight",
        "discover(): Promise<",
        "tab(q:",
        "openTab(q:",
        "app(q:",
        "launch(q:",
        "menu(path:",
        "read(): Promise<object>",
        "debug: boolean",
        "state: object",
        "ScreenError",
    ] {
        assert!(
            guide.contains(&compact_ts(needle)),
            "screen.run guide missing {needle}"
        );
    }
    // Every method declared on TargetBase, Tab, and App in SCREEN_TARGET_API and
    // SCREEN_TARGET_API_CORE must exist in goat2-screen-cell's known target method list (never
    // hallucinated methods).
    for forbidden in ["readPage(", "invokeMenu(", "getAccessibilityTree("] {
        assert!(
            !guide.contains(forbidden),
            "screen.run guide must not advertise nonexistent method {forbidden}"
        );
    }
    let known_target_methods: std::collections::HashSet<&str> = [
        "observe",
        "click",
        "hover",
        "type",
        "press",
        "scroll",
        "setValue",
        "drag",
        "waitFor",
        "verify",
        "rightClick",
        "selectText",
        "selectOption",
        "findText",
        "pressKey",
        "typeText",
        "fillLogin",
        "fillOneTimeCode",
        "fillCard",
        "fillSecret",
        "upload",
        "dialog",
        "evaluate",
        "logs",
        "emulate",
        "network",
        "wsFrames",
        "analyze",
        "status",
        "read",
        "fetch",
        "claim",
        "keep",
        "goto",
        "navigate",
        "reload",
        "back",
        "forward",
        "close",
        "select",
        "screenshot",
        "menu",
        "launch",
        "getWindowState",
        "verifyState",
        "bringToFront",
        "endForeground",
        "batch",
        "paste",
        // #4816 and Browser 4.1 tab methods (prelude __tabExtras and the tab surface).
        "emulate",
        "network",
        "wsFrames",
        "analyze",
        "waitForFunction",
        "waitForDownload",
        "pdf",
        "exportHar",
        "route",
        "unroute",
        "getByRole",
        "locator",
        "getByText",
        "getByLabel",
        "getByPlaceholder",
        "getByTestId",
        "annotatedScreenshot",
    ]
    .into_iter()
    .collect();
    for (contract, api) in [
        ("SCREEN_TARGET_API", super::SCREEN_TARGET_API),
        (
            "SCREEN_TARGET_API_CORE",
            goat2_host_mcp_catalog::SCREEN_TARGET_API_CORE,
        ),
    ] {
        let mut in_target_interface = false;
        let mut checked_methods = 0usize;
        for line in api.lines() {
            let code = line.split("//").next().unwrap_or("");
            let body = if code.starts_with("interface TargetBase")
                || code.starts_with("interface Tab ")
                || code.starts_with("interface App ")
            {
                in_target_interface = true;
                code.split_once('{').map_or("", |(_, after)| after)
            } else if code.starts_with("declare const ") || code.starts_with("interface ") {
                in_target_interface = false;
                continue;
            } else if in_target_interface {
                code
            } else {
                continue;
            };
            let mut depth = 0usize;
            let mut start = 0usize;
            let bytes = body.as_bytes();
            for (idx, &b) in bytes.iter().enumerate() {
                match b {
                    b'{' | b'(' => depth += 1,
                    b'}' | b')' => depth = depth.saturating_sub(1),
                    b';' if depth == 0 => {
                        let stmt = body[start..idx].trim();
                        if let Some((name, _)) = stmt.split_once('(') {
                            let name = name.trim();
                            if !name.is_empty()
                                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                            {
                                assert!(
                                    known_target_methods.contains(name),
                                    "{contract} declares target method `{name}` not in screen-cell prelude"
                                );
                                checked_methods += 1;
                            }
                        }
                        start = idx + 1;
                    }
                    _ => {}
                }
            }
            let tail = body[start..].trim().trim_end_matches('}').trim();
            if let Some((name, _)) = tail.split_once('(') {
                let name = name.trim();
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    assert!(
                        known_target_methods.contains(name),
                        "{contract} declares target method `{name}` not in screen-cell prelude"
                    );
                    checked_methods += 1;
                }
            }
        }
        assert!(
            checked_methods >= 28,
            "expected to audit >= 28 target methods in {contract}, audited {checked_methods}"
        );
    }
}
