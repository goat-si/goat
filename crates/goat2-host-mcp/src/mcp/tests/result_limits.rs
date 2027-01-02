#[test]
fn tool_result_keeps_small_payload_untouched_and_avoids_duplicating_medium_payload() {
    let small = SurfaceResult::ok(json!({"hello": "world", "count": 3}));
    let small_out = tool_result(small).unwrap();
    let small_structured = small_out.structured_content.as_ref().unwrap();
    let small_content = serde_json::to_value(&small_out.content).unwrap();
    let small_text = small_content[0]["text"].as_str().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(small_text).unwrap(),
        *small_structured
    );
    assert_eq!(small_out.is_error, Some(false));

    // Medium payload (12 KiB): under default 32 KiB cap, over duplicate threshold.
    // Full JSON stays in content[0].text (so every MCP client reads the real data), while
    // structuredContent is omitted to eliminate double-payload serialization.
    let medium_body = "m".repeat(12 * 1024);
    let medium = SurfaceResult::ok(json!({"body": medium_body}));
    let medium_out = tool_result(medium).unwrap();
    assert!(
        medium_out.structured_content.is_none(),
        "medium payload should not duplicate into structuredContent"
    );
    let medium_content = serde_json::to_value(&medium_out.content).unwrap();
    let medium_text = medium_content[0]["text"].as_str().unwrap();
    let parsed_medium: Value = serde_json::from_str(medium_text).unwrap();
    assert_eq!(parsed_medium["status"], "ok");
    assert_eq!(
        parsed_medium["value"]["body"].as_str().unwrap().len(),
        12 * 1024
    );
    // Total serialized CallToolResult is roughly 1x payload, not 2x.
    let total_wire = serde_json::to_string(&medium_out).unwrap().len();
    assert!(
        total_wire < 14 * 1024,
        "wire size should not double payload: {total_wire}"
    );
}

#[test]
fn tool_result_truncates_oversized_payload_cleanly_with_utf8_safety_and_preserves_errors() {
    // Multi-byte UTF-8 (4-byte emoji + 3-byte CJK + JSON-escaped quotes) spanning boundary.
    let multibyte = "🚀漢字\"quoted\"\\".repeat(4000);
    let big = SurfaceResult::ok(json!({"text": multibyte}));
    let default_out =
        super::tool_result_with_cap(big.clone(), super::DEFAULT_MCP_RESULT_MAX_BYTES).unwrap();
    let default_content = serde_json::to_value(&default_out.content).unwrap();
    let default_text = default_content[0]["text"].as_str().unwrap();
    let parsed_default: Value = serde_json::from_str(default_text).unwrap();
    assert_eq!(parsed_default["status"], "ok");
    assert_eq!(parsed_default["truncated"], true);
    assert!(
        parsed_default["originalBytes"].as_u64().unwrap()
            > super::DEFAULT_MCP_RESULT_MAX_BYTES as u64
    );
    assert_eq!(
        parsed_default["maxBytes"].as_u64().unwrap(),
        super::DEFAULT_MCP_RESULT_MAX_BYTES as u64
    );
    assert!(parsed_default["preview"].is_string());
    assert!(parsed_default["hint"].is_string());
    assert!(
        default_text.len() <= super::DEFAULT_MCP_RESULT_MAX_BYTES,
        "truncated envelope must fit within cap"
    );
    assert_eq!(default_out.is_error, Some(false));

    // Tighter Antigravity cap (8 KiB) triggers earlier than default 32 KiB.
    let medium_for_default = SurfaceResult::ok(json!({"data": "a".repeat(12 * 1024)}));
    let acp_out =
        super::tool_result_with_cap(medium_for_default, super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES)
            .unwrap();
    let acp_content = serde_json::to_value(&acp_out.content).unwrap();
    let acp_text = acp_content[0]["text"].as_str().unwrap();
    let acp_parsed: Value = serde_json::from_str(acp_text).unwrap();
    assert_eq!(acp_parsed["truncated"], true);
    assert_eq!(
        acp_parsed["maxBytes"].as_u64().unwrap(),
        super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES as u64
    );
    assert!(acp_text.len() <= super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES);

    // Oversized error preserves isError, status, code, reason, retryable.
    let huge_err = SurfaceResult::err(
        ErrorCode::InvalidRequest,
        "too_big_detail",
        "🔥".repeat(12 * 1024),
        true,
    );
    let err_out =
        super::tool_result_with_cap(huge_err, super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES).unwrap();
    assert_eq!(err_out.is_error, Some(true));
    let err_content = serde_json::to_value(&err_out.content).unwrap();
    let err_text = err_content[0]["text"].as_str().unwrap();
    let err_val: Value = serde_json::from_str(err_text).unwrap();
    assert_eq!(err_val["status"], "error");
    assert_eq!(err_val["truncated"], true);
    assert_eq!(err_val["error"]["reason"], "too_big_detail");
    assert_eq!(err_val["error"]["retryable"], true);
    assert!(err_text.len() <= super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
}

#[tokio::test]
async fn antigravity_grant_applies_tighter_mcp_result_cap_over_http() {
    let (url, _host) = serve().await;
    // Default project.create detail:full omits outputSchema, so even Antigravity fits under 8 KiB!
    let agy_default = call(
        &url,
        "antigravity",
        "goat_describe",
        json!({"path": "project.create", "detail": "full"}),
    )
    .await;
    assert_eq!(agy_default["status"], "ok");
    assert!(agy_default.get("truncated").is_none());

    // With includeOutputSchema:true every project.* entry also fits Antigravity's 8 KiB cap (R1-L2;
    // it was ~10.6 KiB for project.create and truncated).
    let default_res = call(
        &url,
        "good",
        "goat_describe",
        json!({"path": "project.create", "detail": "full", "includeOutputSchema": true}),
    )
    .await;
    assert_eq!(default_res["status"], "ok");
    assert!(default_res.get("truncated").is_none());

    let agy_res = call(
        &url,
        "antigravity",
        "goat_describe",
        json!({"path": "project.create", "detail": "full", "includeOutputSchema": true}),
    )
    .await;
    assert_eq!(agy_res["status"], "ok");
    assert!(agy_res.get("truncated").is_none(), "{agy_res}");
    assert!(agy_res["value"]["entry"]["outputSchema"].is_object());
    for path in ["project.list", "project.read", "project.update"] {
        let res = call(
            &url,
            "antigravity",
            "goat_describe",
            json!({"path": path, "detail": "full", "includeOutputSchema": true}),
        )
        .await;
        assert_eq!(res["status"], "ok", "{path}");
        assert!(
            res.get("truncated").is_none(),
            "{path} truncated for Antigravity"
        );
    }
}

/// screen.run topic "all" (the 22 KB v1 cell API) never fits Antigravity's 8 KiB tool-result cap:
/// it is refused with the topics that do fit instead of a truncated preview, and engines with the
/// default cap still get it whole.
#[tokio::test]
async fn screen_topic_all_over_the_caller_cap_names_the_topics_that_fit() {
    let (url, _host) = serve().await;
    let args = json!({"path": "screen.run", "detail": "full", "topic": "all"});
    let agy = call(&url, "antigravity", "goat_describe", args.clone()).await;
    assert!(agy.get("truncated").is_none(), "{agy}");
    assert_eq!(agy["status"], "error", "{agy}");
    assert_eq!(agy["error"]["reason"], "invalid_params", "{agy}");
    let message = agy["error"]["message"].as_str().unwrap_or_default();
    for topic in ["core", "tab", "app", "phone", "errors"] {
        assert!(message.contains(topic), "{message}");
    }
    for topic in ["core", "tab", "app", "phone", "errors"] {
        let res = call(
            &url,
            "antigravity",
            "goat_describe",
            json!({"path": "screen.run", "detail": "full", "topic": topic}),
        )
        .await;
        assert_eq!(res["status"], "ok", "{topic}: {res}");
        assert!(res.get("truncated").is_none(), "{topic} truncated");
    }
    let default = call(&url, "good", "goat_describe", args).await;
    assert_eq!(default["status"], "ok", "{default}");
    assert_eq!(
        default["value"]["entry"]["guide"],
        goat2_host_mcp_catalog::SCREEN_TARGET_API
    );
}

/// A `paths` describe over Antigravity's 8 KiB tool-result cap keeps whole entries and defers the
/// rest instead of a truncated preview; engines with the default cap get every entry.
#[tokio::test]
async fn paths_describe_over_the_caller_cap_defers_whole_entries() {
    let (url, _host) = serve().await;
    let args = json!({
        "paths": ["project.update", "project.create", "thread.read"],
        "detail": "full",
        "includeOutputSchema": true
    });
    let agy = call(&url, "antigravity", "goat_describe", args.clone()).await;
    assert!(agy.get("truncated").is_none(), "{agy}");
    assert_eq!(agy["status"], "ok", "{agy}");
    assert_eq!(
        agy["value"]["entries"][0]["path"], "project.update",
        "{agy}"
    );
    assert!(agy["value"]["entries"][0]["outputSchema"].is_object());
    let deferred = agy["value"]["deferred"].as_array().expect("deferred");
    assert!(deferred.contains(&json!("project.create")), "{agy}");
    let default = call(&url, "good", "goat_describe", args).await;
    assert_eq!(default["status"], "ok", "{default}");
    assert_eq!(
        default["value"]["entries"].as_array().map(Vec::len),
        Some(3)
    );
    assert!(default["value"].get("deferred").is_none(), "{default}");
}

#[tokio::test]
async fn control_plane_paths_are_discoverable_via_describe() {
    let (url, _) = serve().await;
    let expected = [
        "environment.settings_read",
        "environment.settings_update",
        "environment.usage",
        "provider.set_enabled",
        "provider.set_default",
        "provider.use",
        "provider.check",
        "machine.status",
        "machine.connect",
        "machine.trust",
        "machine.forget",
        "machine.cordon",
        "machine.uncordon",
        "machine.drain",
        "machine.complete_drain",
        "machine.hide",
        "machine.unhide",
        "machine.placement",
    ];
    for chunk in expected.chunks(10) {
        let res = call(&url, "good", "goat_describe", json!({"paths": chunk})).await;
        assert_eq!(res["status"], "ok", "{res}");
        assert_eq!(res["value"]["missing"], json!([]), "{res}");
        let found: Vec<_> = res["value"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["path"].as_str().unwrap())
            .collect();
        assert_eq!(found, chunk);
    }

    for (resource, expected_paths) in [
        (
            "environment",
            vec![
                "environment.read",
                "environment.settings_read",
                "environment.settings_update",
                "environment.usage",
                "environment.settings_schema",
            ],
        ),
        (
            "machine",
            vec![
                "machine.status",
                "machine.connect",
                "machine.trust",
                "machine.forget",
                "machine.cordon",
                "machine.uncordon",
                "machine.drain",
                "machine.complete_drain",
                "machine.hide",
                "machine.unhide",
                "machine.decommission",
                "machine.decommission_status",
                "machine.placement",
                "machine.color_set",
            ],
        ),
        (
            "appearance",
            vec!["appearance.theme_read", "appearance.theme_set"],
        ),
        (
            "bot",
            vec![
                "bot.propose",
                "bot.proposals",
                "bot.wait_until",
                "bot.list_waits",
                "bot.cancel_wait",
                "bot.notes_read",
                "bot.notes_change",
                "bot.proactive_update",
                "bot.list",
                "bot.read",
                "bot.create",
                "bot.update",
            ],
        ),
        ("mcp_server", vec!["mcp_server.list", "mcp_server.status"]),
        ("skill", vec!["skill.list", "skill.set_enabled"]),
        ("secret", vec!["secret.list", "secret.fetch", "secret.set", "secret.create", "secret.rotate", "secret.update", "secret.restore_previous_password", "secret.prepare_fill", "secret.enroll_totp", "secret.delete", "secret.locate_peer_vault"]),
        ("channel", vec!["channel.list", "channel.status"]),
        ("control", goat2_host_ports::mcp::control_plane::PATHS.to_vec()),
    ] {
        let grouped = call(&url, "good", "goat_describe", json!({"path": resource})).await;
        assert_eq!(grouped["status"], "ok", "{grouped}");
        let paths: Vec<_> = grouped["value"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["path"].as_str().unwrap())
            .collect();
        assert_eq!(paths, expected_paths);
    }
}

#[tokio::test]
async fn control_write_needs_human_does_not_burn_client_request_id() {
    let (url, host) = serve().await;
    host.control_write_needs_human.store(true, Ordering::SeqCst);

    let req = json!({
        "path": "environment.settings_update",
        "args": {
            "patch": {"computerUseEnabled": false},
            "clientRequestId": "ctrl-approval-key-1"
        }
    });
    let pending = call(&url, "parent", "goat_call", req.clone()).await;
    assert_eq!(pending["status"], "needs_human", "{pending}");
    assert_eq!(
        pending["handoff"]["targetPath"],
        "environment.settings_update"
    );
    assert_eq!(host.control_write_auth_calls.load(Ordering::SeqCst), 1);
    assert!(host.routes.lock().unwrap().is_empty());

    // After approval, retrying with the same clientRequestId succeeds and executes once.
    host.control_write_needs_human
        .store(false, Ordering::SeqCst);
    let approved = call(&url, "parent", "goat_call", req.clone()).await;
    assert_eq!(approved["status"], "ok", "{approved}");
    assert_eq!(
        host.routes.lock().unwrap().as_slice(),
        &["environment.settings_update"]
    );

    // A subsequent retry with the same key replays the settled result without re-running.
    let replayed = call(&url, "parent", "goat_call", req).await;
    assert_eq!(replayed, approved);
    assert_eq!(
        host.routes.lock().unwrap().as_slice(),
        &["environment.settings_update"]
    );
}

#[tokio::test]
async fn control_settings_update_allowlist_refusal_runs_before_auth_and_never_echoes_secret() {
    let (url, host) = serve().await;
    // Even when writes require approval, refused values must fail before auth or key use.
    host.control_write_needs_human.store(true, Ordering::SeqCst);
    let secret = "sk-live-never-echo-control-secret-987654";

    let refused = call(
        &url,
        "parent",
        "goat_call",
        json!({
            "path": "environment.settings_update",
            "args": {
                "patch": {
                    "mcpServers": {
                        "private": {
                            "apiKey": secret
                        }
                    }
                },
                "clientRequestId": "allowlist-refusal-key-1"
            }
        }),
    )
    .await;
    assert_eq!(refused["status"], "error", "{refused}");
    assert_eq!(
        refused["error"]["reason"], "invalid_setting_value",
        "{refused}"
    );
    assert!(
        !serde_json::to_string(&refused).unwrap().contains(secret),
        "refusal payload must never echo secret value"
    );
    assert_eq!(host.caller_calls.load(Ordering::SeqCst), 0);
    assert_eq!(host.control_write_auth_calls.load(Ordering::SeqCst), 0);
    assert!(host.routes.lock().unwrap().is_empty());

    // The same clientRequestId remains unused and succeeds for a valid allowlisted update.
    host.control_write_needs_human
        .store(false, Ordering::SeqCst);
    let ok = call(
        &url,
        "parent",
        "goat_call",
        json!({
            "path": "environment.settings_update",
            "args": {
                "patch": {"computerUseEnabled": false},
                "clientRequestId": "allowlist-refusal-key-1"
            }
        }),
    )
    .await;
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(
        host.routes.lock().unwrap().as_slice(),
        &["environment.settings_update"]
    );
}

#[tokio::test]
async fn control_plane_pre_validation_refuses_invalid_inputs_before_caller() {
    let (url, host) = serve().await;
    let long_key = "k".repeat(257);
    for (path, args) in [
        (
            "environment.settings_update",
            json!({"patch": {"computerUseEnabled": false}, "clientRequestId": "  "}),
        ),
        (
            "environment.settings_update",
            json!({"patch": {"computerUseEnabled": false}, "clientRequestId": long_key}),
        ),
        (
            "provider.set_enabled",
            json!({"instanceId": " ", "enabled": true, "clientRequestId": "k1"}),
        ),
        (
            "provider.set_default",
            json!({"instanceId": "codex", "model": "   ", "clientRequestId": "k2"}),
        ),
        (
            "provider.use",
            json!({"driver": "codex", "instanceId": " ", "clientRequestId": "k2u"}),
        ),
        (
            "provider.use",
            json!({"driver": "no driver", "instanceId": "codex", "clientRequestId": "k2d"}),
        ),
        ("provider.list", json!({"allHosts": true, "host": "device-b"})),
        (
            "provider.check",
            json!({"instanceId": " ", "clientRequestId": "k3"}),
        ),
        ("machine.status", json!({"nodeId": " "})),
        (
            "machine.connect",
            json!({"nodeId": "mac-studio", "interest": "bogus", "clientRequestId": "k4"}),
        ),
        (
            "machine.trust",
            json!({"penNodeId": " ", "deviceId": "mac-studio", "clientRequestId": "k5"}),
        ),
        (
            "machine.forget",
            json!({"nodeId": " ", "clientRequestId": "k6"}),
        ),
        (
            "machine.cordon",
            json!({"nodeId": " ", "clientRequestId": "k7"}),
        ),
        (
            "machine.uncordon",
            json!({"nodeId": " ", "clientRequestId": "k8"}),
        ),
        (
            "machine.drain",
            json!({"nodeId": " ", "clientRequestId": "k9"}),
        ),
        (
            "machine.complete_drain",
            json!({"nodeId": " ", "clientRequestId": "k10"}),
        ),
        // #4438: a drain call names its machine by nodeId or host; neither, or a blank host, is refused.
        ("machine.drain", json!({"clientRequestId": "k11"})),
        (
            "machine.cordon",
            json!({"host": "  ", "clientRequestId": "k12"}),
        ),
        (
            "machine.hide",
            json!({"nodeId": " ", "clientRequestId": "k13"}),
        ),
        ("machine.placement", json!({"platform": "   "})),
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
    assert_eq!(host.control_write_auth_calls.load(Ordering::SeqCst), 0);
    assert!(host.routes.lock().unwrap().is_empty());
}
