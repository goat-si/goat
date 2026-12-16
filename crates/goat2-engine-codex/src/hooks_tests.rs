use super::*;
use crate::home_layout::HomeLayout;
use crate::transport::TransportConfig;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[test]
fn config_home_uses_windows_profile_before_home() {
    let lookup = |name: &str| match name {
        "HOME" => Some(PathBuf::from("/c/Users/user")),
        "USERPROFILE" => Some(PathBuf::from(r"C:\Users\user")),
        _ => None,
    };
    assert_eq!(
        config_home_from_env(true, lookup),
        PathBuf::from(r"C:\Users\user").join(".codex")
    );
    assert_eq!(
        config_home_from_env(false, lookup),
        PathBuf::from("/c/Users/user").join(".codex")
    );
    let explicit = |name: &str| {
        if name == "CODEX_HOME" {
            Some(PathBuf::from("custom"))
        } else {
            lookup(name)
        }
    };
    assert_eq!(
        config_home_from_env(true, explicit),
        PathBuf::from("custom")
    );
    assert_eq!(
        config_home_from_env(false, explicit),
        PathBuf::from("custom")
    );
}

#[allow(clippy::too_many_arguments)] // reason: unit-test JSON-RPC fixture builder for HookMetadata payloads
fn sample_hook(
    key: &str,
    event: &str,
    command: &str,
    source_path: &str,
    source: &str,
    hash: &str,
    trust_status: &str,
    enabled: bool,
    is_managed: bool,
) -> Value {
    json!({
        "key": key,
        "eventName": event,
        "handlerType": "command",
        "command": command,
        "async": false,
        "matcher": "Bash",
        "timeoutSec": 30,
        "statusMessage": "Run project check",
        "additionalContextLimit": null,
        "sourcePath": source_path,
        "source": source,
        "pluginId": null,
        "environmentId": null,
        "displayOrder": 0,
        "enabled": enabled,
        "isManaged": is_managed,
        "currentHash": hash,
        "trustStatus": trust_status,
    })
}

async fn with_in_memory_server<F, Fut>(
    handler: impl Fn(String, Value) -> Value + Send + Sync + 'static,
    body: F,
) where
    F: FnOnce(Connection) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let (client_in, server_in) = tokio::io::duplex(64 * 1024);
    let (server_out, client_out) = tokio::io::duplex(64 * 1024);
    let (conn, mut inbound) =
        Connection::start_with(client_in, client_out, None, TransportConfig::default());
    let drain = tokio::spawn(async move { while inbound.recv().await.is_some() {} });
    let server = tokio::spawn(async move {
        let mut reader = BufReader::new(server_in).lines();
        let mut writer = server_out;
        while let Ok(Some(line)) = reader.next_line().await {
            let req: Value = serde_json::from_str(&line).expect("valid json");
            let Some(id) = req.get("id").cloned() else {
                continue;
            };
            let method = req
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let params = req.get("params").cloned().unwrap_or(Value::Null);
            let mut reply = handler(method, params);
            if let Some(obj) = reply.as_object_mut() {
                obj.insert("id".into(), id);
            }
            let encoded = serde_json::to_string(&reply).expect("encode reply");
            writer
                .write_all(format!("{encoded}\n").as_bytes())
                .await
                .expect("write reply");
            writer.flush().await.expect("flush reply");
        }
    });
    body(conn.clone()).await;
    conn.close_input();
    let _ = server.await;
    drain.abort();
}

#[tokio::test]
async fn list_hides_raw_key_and_redacts_private_home_and_secrets() {
    let gens = HooksGenerations::with_salt([7u8; 32]);
    let layout = HomeLayout::AuthOverlay {
        shared: PathBuf::from("/shared/codex"),
        effective: PathBuf::from("/private/provider-homes/codex-work"),
    };
    let redactor = Redactor::for_layout(Some(&layout));
    let raw_key = "file:/private/provider-homes/codex-work/hooks.json:pre_tool_use:0:0";
    let hook = sample_hook(
        raw_key,
        "preToolUse",
        "/private/provider-homes/codex-work/run.sh --token sk-1234567890abcdef1234567890abcdef",
        "/private/provider-homes/codex-work/hooks.json",
        "user",
        "declhash/contenthash",
        "untrusted",
        true,
        false,
    );
    with_in_memory_server(
        move |method, _| {
            assert_eq!(method, "hooks/list");
            json!({
                "result": {
                    "data": [{
                        "cwd": "/workspace/app",
                        "hooks": [hook.clone()],
                        "warnings": ["Warning in /private/provider-homes/codex-work/hooks.json"],
                        "errors": [{
                            "path": "/private/provider-homes/codex-work/bad.json",
                            "message": "failed with sk-1234567890abcdef1234567890abcdef"
                        }]
                    }]
                }
            })
        },
        |conn| async move {
            let res =
                list_hooks_on_conn(&conn, &["/workspace/app".into()], false, &gens, &redactor)
                    .await
                    .expect("list ok");
            assert_eq!(res.status, CodexHooksStatus::Ok);
            let serialized = serde_json::to_string(&res).expect("json");
            assert!(!serialized.contains("/private/provider-homes/codex-work"));
            assert!(!serialized.contains("sk-1234567890abcdef"));
            assert!(!serialized.contains(raw_key));
            assert!(res.entries[0].hooks[0].hook_id.starts_with("codex_hook_"));
            assert_eq!(res.entries[0].hooks[0].current_hash, "declhash/contenthash");
        },
    )
    .await;
}

#[tokio::test]
async fn atomic_trust_all_upserts_hooks_state_preserves_siblings_and_bumps_generation() {
    let gens = HooksGenerations::with_salt([9u8; 32]);
    let redactor = Redactor::default();
    let config_home = PathBuf::from("/tmp/codex-shared-home");
    assert_eq!(gens.current(&config_home), 0);

    let key_a = "file:/workspace/.codex/hooks.json:pre_tool_use:0:0";
    let key_b = "file:/workspace/.codex/hooks.json:stop:0:0";
    let state = Arc::new(Mutex::new(json!({
        "file:/other/hooks.json:stop:0:0": {
            "trusted_hash": "sib_decl",
            "trusted_content_hash": "sib_content",
            "enabled": false
        }
    })));
    let state_srv = Arc::clone(&state);

    with_in_memory_server(
        move |method, params| match method.as_str() {
            "hooks/list" => {
                let st = state_srv.lock().unwrap();
                let status_for = |k: &str, h: &str| {
                    let (decl, content) = h.split_once('/').unwrap();
                    match st.get(k) {
                        Some(entry)
                            if entry.get("trusted_hash").and_then(Value::as_str) == Some(decl)
                                && entry.get("trusted_content_hash").and_then(Value::as_str)
                                    == Some(content) =>
                        {
                            "trusted"
                        }
                        _ => "untrusted",
                    }
                };
                json!({
                    "result": {
                        "data": [{
                            "cwd": "/workspace",
                            "hooks": [
                                sample_hook(key_a, "preToolUse", "echo a", "/workspace/.codex/hooks.json", "project", "declA/contentA", status_for(key_a, "declA/contentA"), true, false),
                                sample_hook(key_b, "stop", "echo b", "/workspace/.codex/hooks.json", "project", "declB/contentB", status_for(key_b, "declB/contentB"), true, false),
                            ],
                            "warnings": [],
                            "errors": []
                        }]
                    }
                })
            }
            "config/batchWrite" => {
                let edits = params["edits"].as_array().expect("edits array");
                assert_eq!(edits.len(), 1, "must be one atomic hooks.state table upsert");
                assert_eq!(edits[0]["keyPath"], "hooks.state");
                assert_eq!(edits[0]["mergeStrategy"], "upsert");
                assert_eq!(params["reloadUserConfig"], true);
                let mut st = state_srv.lock().unwrap();
                let table = st.as_object_mut().unwrap();
                for (k, v) in edits[0]["value"].as_object().unwrap() {
                    let entry = table.entry(k.clone()).or_insert_with(|| json!({}));
                    let obj = entry.as_object_mut().unwrap();
                    if let Some(h) = v.get("trusted_hash").and_then(Value::as_str) {
                        let (decl, content) = h.split_once('/').unwrap();
                        obj.insert("trusted_hash".into(), json!(decl));
                        obj.insert("trusted_content_hash".into(), json!(content));
                    }
                    if let Some(en) = v.get("enabled") {
                        obj.insert("enabled".into(), en.clone());
                    }
                }
                json!({ "result": { "status": "ok", "version": "v2" } })
            }
            other => panic!("unexpected method {other}"),
        },
        |conn| {
            let state = Arc::clone(&state);
            async move {
                let listed =
                    list_hooks_on_conn(&conn, &["/workspace".into()], false, &gens, &redactor)
                        .await
                        .unwrap();
                let updates: Vec<CodexHookStateUpdate> = listed.entries[0]
                    .hooks
                    .iter()
                    .map(|h| CodexHookStateUpdate {
                        hook_id: h.hook_id.clone(),
                        trusted_hash: Some(h.current_hash.clone()),
                        enabled: None,
                    })
                    .collect();
                let updated = update_hooks_on_conn(
                    &conn,
                    &config_home,
                    &["/workspace".into()],
                    &updates,
                    false,
                    &gens,
                    &redactor,
                )
                .await
                .unwrap();
                assert_eq!(updated.status, CodexHooksStatus::Ok);
                assert!(
                    updated.entries[0]
                        .hooks
                        .iter()
                        .all(|h| h.trust_status == CodexHookTrustStatus::Trusted)
                );
                assert_eq!(gens.current(&config_home), 1);
                // Sibling hook state preserved by recursive upsert!
                let st = state.lock().unwrap();
                assert_eq!(st["file:/other/hooks.json:stop:0:0"]["enabled"], false);
                assert_eq!(
                    st["file:/other/hooks.json:stop:0:0"]["trusted_content_hash"],
                    "sib_content"
                );
            }
        },
    )
    .await;
}

#[tokio::test]
async fn stale_hash_conflict_and_managed_hook_refused_before_batch_write() {
    let gens = HooksGenerations::with_salt([3u8; 32]);
    let redactor = Redactor::default();
    let config_home = PathBuf::from("/tmp/codex-conflict-home");
    let write_called = Arc::new(AtomicU64::new(0));
    let write_called_srv = Arc::clone(&write_called);

    let key_proj = "file:/repo/.codex/hooks.json:pre_tool_use:0:0";
    let key_managed = "file:/etc/codex/hooks.json:pre_tool_use:0:0";

    with_in_memory_server(
        move |method, _| match method.as_str() {
            "hooks/list" => json!({
                "result": {
                    "data": [{
                        "cwd": "/repo",
                        "hooks": [
                            sample_hook(key_proj, "preToolUse", "echo v2", "/repo/.codex/hooks.json", "project", "decl/v2", "modified", true, false),
                            sample_hook(key_managed, "preToolUse", "echo org", "/etc/codex/hooks.json", "mdm", "decl/org", "managed", true, true),
                        ],
                        "warnings": [],
                        "errors": []
                    }]
                }
            }),
            "config/batchWrite" => {
                write_called_srv.fetch_add(1, Ordering::SeqCst);
                json!({ "result": { "status": "ok", "version": "v2" } })
            }
            other => panic!("unexpected method {other}"),
        },
        |conn| async move {
            // 1. Stale hash -> Conflict, no write, generation unchanged.
            let stale = update_hooks_on_conn(
                &conn,
                &config_home,
                &["/repo".into()],
                &[CodexHookStateUpdate {
                    hook_id: gens.hook_id(key_proj),
                    trusted_hash: Some("decl/v1".into()),
                    enabled: None,
                }],
                false,
                &gens,
                &redactor,
            )
            .await
            .unwrap();
            assert_eq!(stale.status, CodexHooksStatus::Conflict);
            assert_eq!(write_called.load(Ordering::SeqCst), 0);
            assert_eq!(gens.current(&config_home), 0);

            // 2. Managed hook -> NotAllowed error, no write.
            let err = update_hooks_on_conn(
                &conn,
                &config_home,
                &["/repo".into()],
                &[CodexHookStateUpdate {
                    hook_id: gens.hook_id(key_managed),
                    trusted_hash: None,
                    enabled: Some(false),
                }],
                false,
                &gens,
                &redactor,
            )
            .await
            .unwrap_err();
            assert!(matches!(err, EngineError::NotAllowed(_)));
            assert_eq!(write_called.load(Ordering::SeqCst), 0);
        },
    )
    .await;
}

#[tokio::test]
async fn ok_overridden_does_not_bump_generation_and_unsupported_maps_32601() {
    let gens = HooksGenerations::with_salt([5u8; 32]);
    let redactor = Redactor::default();
    let config_home = PathBuf::from("/tmp/codex-override-home");
    let key = "file:/repo/.codex/hooks.json:pre_tool_use:0:0";

    let gens_ref = &gens;
    let redactor_ref = &redactor;
    let config_home_ref = &config_home;

    with_in_memory_server(
        move |method, _| match method.as_str() {
            "hooks/list" => json!({
                "result": {
                    "data": [{
                        "cwd": "/repo",
                        "hooks": [
                            sample_hook(key, "preToolUse", "echo hi", "/repo/.codex/hooks.json", "project", "decl/h1", "untrusted", true, false)
                        ],
                        "warnings": [],
                        "errors": []
                    }]
                }
            }),
            "config/batchWrite" => {
                json!({ "result": { "status": "okOverridden", "version": "v2" } })
            }
            other => panic!("unexpected method {other}"),
        },
        |conn| async move {
            let res = update_hooks_on_conn(
                &conn,
                config_home_ref,
                &["/repo".into()],
                &[CodexHookStateUpdate {
                    hook_id: gens_ref.hook_id(key),
                    trusted_hash: Some("decl/h1".into()),
                    enabled: None,
                }],
                false,
                gens_ref,
                redactor_ref,
            )
            .await
            .unwrap();
            assert_eq!(res.status, CodexHooksStatus::Overridden);
            assert_eq!(gens_ref.current(config_home_ref), 0);
        },
    )
    .await;

    // Method-not-found (-32601) maps to Unsupported cleanly.
    with_in_memory_server(
        |_, _| json!({ "error": { "code": -32601, "message": "Method not found" } }),
        |conn| async move {
            let res = list_hooks_on_conn(&conn, &[], false, gens_ref, redactor_ref)
                .await
                .unwrap();
            assert_eq!(res.status, CodexHooksStatus::Unsupported);
            assert!(res.entries.is_empty());
        },
    )
    .await;
}

#[test]
fn validate_updates_enforces_bounds_and_charset() {
    assert!(validate_updates(&[]).is_err());
    let valid_id = HooksGenerations::with_salt([1u8; 32]).hook_id("k");
    assert!(
        validate_updates(&[CodexHookStateUpdate {
            hook_id: "not-a-hook-id".into(),
            trusted_hash: Some("abc/def".into()),
            enabled: None,
        }])
        .is_err()
    );
    assert!(
        validate_updates(&[CodexHookStateUpdate {
            hook_id: valid_id.clone(),
            trusted_hash: Some("bad\nhash".into()),
            enabled: None,
        }])
        .is_err()
    );
    assert!(
        validate_updates(&[CodexHookStateUpdate {
            hook_id: valid_id.clone(),
            trusted_hash: Some("bad\"quote".into()),
            enabled: None,
        }])
        .is_err()
    );
    assert!(
        validate_updates(&[CodexHookStateUpdate {
            hook_id: valid_id.clone(),
            trusted_hash: None,
            enabled: None,
        }])
        .is_err()
    );
    assert!(
        validate_updates(&[CodexHookStateUpdate {
            hook_id: valid_id.clone(),
            trusted_hash: Some("sha256:abc/sha256:def".into()),
            enabled: Some(true),
        }])
        .is_ok()
    );
    // Reject > 512 updates.
    let too_many: Vec<_> = (0..=MAX_CODEX_HOOK_UPDATES)
        .map(|i| CodexHookStateUpdate {
            hook_id: HooksGenerations::with_salt([1u8; 32]).hook_id(&format!("k{i}")),
            trusted_hash: Some("a/b".into()),
            enabled: None,
        })
        .collect();
    assert!(validate_updates(&too_many).is_err());
}

#[test]
fn start_params_never_sets_bypass_hook_trust_in_any_runtime_mode() {
    use crate::protocol::client::ThreadOptions;
    for (approval, sandbox) in [
        ("on-request", "workspace-write"),
        ("never", "workspace-write"),
        ("never", "danger-full-access"),
    ] {
        let opts = ThreadOptions {
            model: Some("gpt-6.1-terra".into()),
            cwd: "/tmp".into(),
            approval_policy: Some(approval.into()),
            sandbox: Some(sandbox.into()),
            ..Default::default()
        };
        let params = opts.start_params();
        let serialized = serde_json::to_string(&params).unwrap();
        assert!(
            !serialized.contains("bypass_hook_trust"),
            "start_params for ({approval}, {sandbox}) must never set bypass_hook_trust"
        );
    }
}

#[test]
fn overlay_and_default_instances_share_resolved_config_home() {
    let shared = PathBuf::from("/tmp/shared-codex-home");
    let overlay = PathBuf::from("/tmp/overlay-codex-home");
    let default_target = ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
        shared_home: Some(shared.clone()),
        home: None,
        launch: None,
        server_url: None,
        server_password: None,
    };
    let overlay_target = ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new("codex-work"),
        shared_home: Some(shared),
        home: Some(overlay),
        launch: None,
        server_url: None,
        server_password: None,
    };
    let opts = CodexEngineOptions::default();
    assert_eq!(
        resolved_config_home(&opts, Some(&default_target)),
        resolved_config_home(&opts, Some(&overlay_target))
    );
}

#[tokio::test]
async fn windows_plugin_hook_with_changed_contents_is_listed_and_approved_atomically() {
    // Owner report 2026-12-16: on Windows, Codex 0.178 refused every codexclaw hook with
    // "plugin contents changed; hook approval required". Its hooks/list shape: a plugin-relative
    // key (backslash separators on Windows), a C:\\Users source path, "declaration/content" hash
    // whose content half changed, trustStatus "modified".
    let gens = HooksGenerations::with_salt([7u8; 32]);
    let redactor = Redactor::default();
    let config_home = PathBuf::from(r"C:\Users\user\.codex");
    let raw_key = r"codexclaw@codexclaw:hooks\stop-checking-pabcd-continuation.json:stop:0:0";
    let source_path = r"C:\Users\user\.codex\plugins\cache\codexclaw\codexclaw\0.2.47\hooks\stop-checking-pabcd-continuation.json";
    let decl = "sha256:5be9da5eadafb4043c6576a5fa2805a8cb7cc259ad811a67251fde7b77f04f4a";
    let content = "sha256:83ff790a7ae8dd5bb0468b8c8aa41ac5a4c2b07e94a27f51088b7fdeb15d7592";
    let current = format!("{decl}/{content}");
    let written = Arc::new(Mutex::new(None::<Value>));
    let written_srv = Arc::clone(&written);
    let current_srv = current.clone();

    with_in_memory_server(
        move |method, params| match method.as_str() {
            "hooks/list" => {
                let approved = written_srv.lock().unwrap().is_some();
                let mut hook = sample_hook(
                    raw_key,
                    "stop",
                    "node cli.js hook stop",
                    source_path,
                    "plugin",
                    &current_srv,
                    if approved { "trusted" } else { "modified" },
                    true,
                    false,
                );
                hook["pluginId"] = json!("codexclaw@codexclaw");
                json!({ "result": { "data": [{
                    "cwd": r"C:\Users\user\project",
                    "hooks": [hook],
                    "warnings": [],
                    "errors": []
                }]}})
            }
            "config/batchWrite" => {
                *written_srv.lock().unwrap() = Some(params);
                json!({ "result": { "status": "ok", "version": "v2" } })
            }
            other => panic!("unexpected method {other}"),
        },
        |conn| {
            let written = Arc::clone(&written);
            async move {
                let cwds = vec![r"C:\Users\user\project".to_owned()];
                let listed = list_hooks_on_conn(&conn, &cwds, false, &gens, &redactor)
                    .await
                    .expect("list ok");
                let hook = &listed.entries[0].hooks[0];
                assert_eq!(hook.trust_status, CodexHookTrustStatus::Modified);
                assert_eq!(hook.source, CodexHookSource::Plugin);
                assert_eq!(hook.plugin_id.as_deref(), Some("codexclaw@codexclaw"));
                assert_eq!(hook.current_hash, current);
                assert!(!serde_json::to_string(&listed).unwrap().contains(raw_key));

                let updated = update_hooks_on_conn(
                    &conn,
                    &config_home,
                    &cwds,
                    &[CodexHookStateUpdate {
                        hook_id: hook.hook_id.clone(),
                        trusted_hash: Some(hook.current_hash.clone()),
                        enabled: None,
                    }],
                    false,
                    &gens,
                    &redactor,
                )
                .await
                .expect("update ok");
                assert_eq!(updated.status, CodexHooksStatus::Ok);
                assert_eq!(
                    updated.entries[0].hooks[0].trust_status,
                    CodexHookTrustStatus::Trusted
                );
                assert_eq!(gens.current(&config_home), 1);

                let params = written.lock().unwrap().clone().expect("one batch write");
                let edits = params["edits"].as_array().expect("edits");
                assert_eq!(edits.len(), 1);
                assert_eq!(edits[0]["keyPath"], "hooks.state");
                assert_eq!(edits[0]["mergeStrategy"], "upsert");
                let table = edits[0]["value"].as_object().expect("state table");
                assert_eq!(table.len(), 1);
                assert_eq!(table[raw_key]["trusted_hash"], json!(current));
            }
        },
    )
    .await;
}
