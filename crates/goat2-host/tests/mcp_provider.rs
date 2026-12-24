// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use goat2_contracts::{
    FollowUpMode, ProviderProbeResult, RunId, ThreadCard, ThreadCreated, ThreadId, ThreadKind,
};
use goat2_host::{
    api::{Caller, McpHost, ProviderListArgs, SurfaceResult, WsHost},
    core::{Host, HostOptions},
    engine::{
        EngineFactory,
        fake::{FakeEngine, FakeScript},
    },
    providers::Providers,
    stall::StallRecorder,
    store::{LaneAStore, ThreadStore},
};
use serde_json::{Value, json};

fn value(result: SurfaceResult) -> Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected success: {other:?}"),
    }
}

#[tokio::test]
async fn provider_list_projects_real_host_state_without_sign_in_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    std::fs::write(
        path.join("provider-instances.json"),
        json!([
            {"instanceId": "codex", "driver": "codex", "enabled": true},
            {"instanceId": "second", "driver": "codex", "enabled": true}
        ])
        .to_string(),
    )
    .unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let mut snapshot: Value = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/provider_probe_result/claude_ready.json"
    ))
    .unwrap();
    snapshot["models"][0]["name"] = json!("Label provider-secret-value");
    snapshot["models"][1]["name"] = json!("key=sk-proj-ABCDEFGHIJKLMNOP1234");
    snapshot["models"][0]["capabilities"]["optionDescriptors"][0]["options"][0]["label"] =
        json!("provider-secret-value");
    snapshot["models"][0]["capabilities"]["optionDescriptors"][1]["id"] =
        json!("provider-secret-value");
    let mut bad_option = snapshot["models"][0]["capabilities"]["optionDescriptors"][0].clone();
    bad_option["id"] = json!("bad-option");
    bad_option["options"][0]["id"] = json!("provider-secret-value");
    snapshot["models"][0]["capabilities"]["optionDescriptors"]
        .as_array_mut()
        .unwrap()
        .push(bad_option);
    let mut bad_model = snapshot["models"][1].clone();
    bad_model["slug"] = json!("provider-secret-value");
    snapshot["models"].as_array_mut().unwrap().push(bad_model);
    let probe: ProviderProbeResult = serde_json::from_value(snapshot).unwrap();
    fake.set_probe(Ok(probe));
    let factories = || {
        BTreeMap::from([(
            "codex".to_owned(),
            Arc::new(fake.clone()) as Arc<dyn EngineFactory>,
        )])
    };
    let (store, _) = LaneAStore::open(path).unwrap();
    let store = Arc::new(store);
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.model_selection.model = "claude-opus-5-5".into();
    card.engine.model_selection.options = Some(
        serde_json::from_value(
            json!([{ "id": "effort", "value": "max" }, { "id": "unknown", "value": "secret" }]),
        )
        .unwrap(),
    );
    card.engine.runtime_mode = goat2_contracts::RuntimeMode::FullAccess;
    let id = ThreadId::new("caller");
    store
        .create(
            &id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "caller".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let open_host = || {
        Host::open_with_factories(
            HostOptions::new(
                path.to_path_buf(),
                1,
                "token".into(),
                path.display().to_string(),
            ),
            store.clone(),
            factories(),
            StallRecorder::open(path).unwrap(),
        )
        .unwrap()
    };
    let host = open_host();
    let providers = Providers::open(path, factories());
    providers
        .store_sign_in_environment(
            &host,
            "codex",
            BTreeMap::from([("TEST_PROVIDER_KEY".into(), "provider-secret-value".into())]),
        )
        .unwrap();
    drop(host);
    let host = open_host();
    host.start(&[]).await.unwrap();
    let mut list = host.watch_providers();
    tokio::time::timeout(Duration::from_secs(10), list.wait_for(Option::is_some))
        .await
        .unwrap()
        .unwrap();
    let caller = Caller {
        process_generation: 1,
        thread_id: id,
        run_id: RunId::new("run"),
        kind: ThreadKind::User,
    };
    let all = value(
        host.mcp()
            .provider_list(
                &caller,
                ProviderListArgs {
                    search: None,
                    host: None,
                    all_hosts: None,
                    compact: None,
                },
            )
            .await,
    );
    assert!(
        !all.to_string().contains("provider-secret-value"),
        "provider secret leaked"
    );
    assert_eq!(all["providers"][0]["omittedModels"], 1);
    assert_eq!(
        all["providers"][0]["models"][0]["options"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(!all.to_string().contains("sk-proj-ABCDEFGHIJKLMNOP1234"));
    assert_eq!(all["providers"][0]["models"][1]["id"], "claude-sonnet-5");
    assert_eq!(all["providers"].as_array().unwrap().len(), 2);
    assert!(
        all["providers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| !p["models"].as_array().unwrap().is_empty())
    );
    assert_eq!(all["parentThreadId"], "caller");
    assert_eq!(all["inheritedProviderInstanceId"], "codex");
    assert_eq!(all["inheritedModel"], "claude-opus-5-5");
    assert_eq!(
        all["inheritedOptions"],
        json!([{ "id": "effort", "value": "max" }])
    );
    assert_eq!(all["runtimeMode"], "full-access");
    assert_eq!(all["interactionMode"], "default");
    assert_eq!(all["features"]["asyncPolling"], true);
    assert_eq!(all["features"]["cancellation"], false);
    assert!(!all.to_string().contains("provider-secret-value"));
    let filtered = value(
        host.mcp()
            .provider_list(
                &caller,
                ProviderListArgs {
                    search: Some("sonnet".into()),
                    host: None,
                    all_hosts: None,
                    compact: None,
                },
            )
            .await,
    );
    let models = filtered["providers"][0]["models"].as_array().unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0]["id"], "claude-sonnet-5");

    // Search matches redacted/safe text only: searching for a stored secret must not act as an
    // oracle by returning models whose raw label contained it or bumping omittedModels.
    let secret_search = value(
        host.mcp()
            .provider_list(
                &caller,
                ProviderListArgs {
                    search: Some("provider-secret-value".into()),
                    host: None,
                    all_hosts: None,
                    compact: None,
                },
            )
            .await,
    );
    assert!(
        secret_search["providers"][0]["models"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{secret_search}"
    );
    assert!(
        secret_search["providers"][0].get("omittedModels").is_none(),
        "{secret_search}"
    );
}

/// A value stored before saves refused short secrets (seeded through the secrets file) is
/// masked by exact whole-field equality, and a long secret cut by the follow-up reason's
/// truncation leaves no prefix.
#[tokio::test]
async fn provider_list_masks_short_stored_secrets_and_redacts_before_truncating() {
    const PIN: &str = "abc12";
    const KEY: &str = "straddle-sk-proj-ABCDEFGHIJKLMNOP1234";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    std::fs::write(
        path.join("provider-instances.json"),
        json!([{"instanceId": "codex", "driver": "codex", "enabled": true,
            "environment": ["PIN_CODE", "LONG_KEY"]}])
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        path.join("provider-secrets.json"),
        json!({"codex": {"PIN_CODE": PIN, "LONG_KEY": KEY}}).to_string(),
    )
    .unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let mut snapshot: Value = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/provider_probe_result/claude_ready.json"
    ))
    .unwrap();
    // Whole-field equality drops the model; a label that only contains the PIN stays.
    snapshot["models"][1]["name"] = json!(PIN);
    snapshot["models"][0]["name"] = json!(format!("Opus {PIN}x"));
    let mut pin_option = snapshot["models"][0]["capabilities"]["optionDescriptors"][0].clone();
    pin_option["id"] = json!("pin-option");
    pin_option["options"][0]["id"] = json!(PIN);
    snapshot["models"][0]["capabilities"]["optionDescriptors"]
        .as_array_mut()
        .unwrap()
        .push(pin_option);
    fake.set_probe(Ok(serde_json::from_value(snapshot).unwrap()));
    let mut capabilities = EngineFactory::capabilities(&fake);
    capabilities.sessions.follow_up.supported = false;
    capabilities.sessions.follow_up.reason = Some(format!("{}{KEY}", "r".repeat(990)));
    fake.set_capabilities(capabilities);
    let (store, _) = LaneAStore::open(path).unwrap();
    let store = Arc::new(store);
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.model_selection.model = "claude-opus-5-5".into();
    let id = ThreadId::new("caller");
    store
        .create(
            &id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "caller".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let host = Host::open_with_factories(
        HostOptions::new(
            path.to_path_buf(),
            1,
            "token".into(),
            path.display().to_string(),
        ),
        store,
        BTreeMap::from([(
            "codex".to_owned(),
            Arc::new(fake.clone()) as Arc<dyn EngineFactory>,
        )]),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let mut list = host.watch_providers();
    tokio::time::timeout(Duration::from_secs(10), list.wait_for(Option::is_some))
        .await
        .unwrap()
        .unwrap();
    let caller = Caller {
        process_generation: 1,
        thread_id: id,
        run_id: RunId::new("run"),
        kind: ThreadKind::User,
    };
    let all = value(
        host.mcp()
            .provider_list(
                &caller,
                ProviderListArgs {
                    search: None,
                    host: None,
                    all_hosts: None,
                    compact: None,
                },
            )
            .await,
    );
    let provider = &all["providers"][0];
    let models = provider["models"].as_array().unwrap();
    assert_eq!(models.len(), 1, "{models:?}");
    assert_eq!(models[0]["id"], "claude-opus-5-5");
    assert_eq!(models[0]["label"], format!("Opus {PIN}x"));
    assert_eq!(provider["omittedModels"], 1);
    let options = models[0]["options"].as_array().unwrap();
    assert!(
        options.iter().all(|o| o["id"] != "pin-option"),
        "{options:?}"
    );
    assert!(
        !all.to_string().contains(&format!("\"{PIN}\"")),
        "short secret echoed as a whole field: {all}"
    );
    let reason = provider["followUp"]["reason"].as_str().unwrap();
    assert!(reason.starts_with(&"r".repeat(990)), "{reason}");
    assert!(!reason.contains("straddle"), "secret prefix left: {reason}");
    assert!(!all.to_string().contains("straddle"));
}

#[tokio::test]
async fn provider_list_exposes_login_state_capabilities_and_disk_cached_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    std::fs::write(
        path.join("provider-instances.json"),
        json!([
            {"instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true}
        ])
        .to_string(),
    )
    .unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    fake.set_supports_plan_mode(true);
    let ready_probe: ProviderProbeResult = serde_json::from_value(json!({
        "installed": true,
        "version": "2.1.0",
        "status": "ready",
        "auth": {
            "status": "authenticated",
            "source": "subscription_oauth",
            "planTier": "max"
        },
        "models": [{
            "slug": "claude-opus-5-5",
            "name": "Claude Opus 5.5",
            "isCustom": false,
            "isDefault": true,
            "capabilities": {
                "contextWindowTokens": 1000000,
                "inputModalities": { "image": true, "pdf": true },
                "supportsReasoning": true,
                "supportsFastMode": true
            }
        }],
        "checkedAt": "2026-12-11T00:00:00Z"
    }))
    .unwrap();
    fake.set_probe(Ok(ready_probe));
    let (store, _) = LaneAStore::open(path).unwrap();
    let store = Arc::new(store);
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.model_selection.instance_id = "claudeAgent".into();
    card.engine.model_selection.model = "claude-opus-5-5".into();
    let id = ThreadId::new("caller-cache");
    store
        .create(
            &id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "caller-cache".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let caller = Caller {
        process_generation: 1,
        thread_id: id,
        run_id: RunId::new("run-cache"),
        kind: ThreadKind::User,
    };

    // Pass 1: Live ready probe populates disk ProviderCatalogCache and exposes full metadata.
    {
        let mut opts = HostOptions::new(
            path.to_path_buf(),
            1,
            "token".into(),
            path.display().to_string(),
        );
        opts.plan_mode_enabled = true;
        let host = Host::open_with_factories(
            opts,
            store.clone(),
            BTreeMap::from([(
                "claudeAgent".to_owned(),
                Arc::new(fake.clone()) as Arc<dyn EngineFactory>,
            )]),
            StallRecorder::open(path).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let mut list = host.watch_providers();
        tokio::time::timeout(Duration::from_secs(10), list.wait_for(Option::is_some))
            .await
            .unwrap()
            .unwrap();
        let live = value(
            host.mcp()
                .provider_list(
                    &caller,
                    ProviderListArgs {
                        search: None,
                        host: None,
                        all_hosts: None,
                        compact: None,
                    },
                )
                .await,
        );
        let row = &live["providers"][0];
        assert_eq!(row["loginState"], "signed_in");
        assert_eq!(row["catalogFreshness"], "live");
        assert_eq!(row["capabilityManifest"]["supportsPlanMode"], true);
        assert_eq!(
            row["models"][0]["capabilities"]["contextWindowTokens"],
            1_000_000
        );
        assert_eq!(
            row["models"][0]["capabilities"]["inputModalities"]["pdf"],
            true
        );
        assert!(path.join("provider-catalog-cache.json").exists());
    }

    // Pass 2: Restart host with provider logged out & returning models: []; disk cache hydrates models.
    let logged_out_probe: ProviderProbeResult = serde_json::from_value(json!({
        "installed": true,
        "version": "2.1.0",
        "status": "error",
        "auth": {
            "status": "unauthenticated",
            "expired": true
        },
        "models": [],
        "checkedAt": "2026-12-11T01:00:00Z",
        "message": "Sign in to Claude."
    }))
    .unwrap();
    fake.set_probe(Ok(logged_out_probe));
    let host2 = Host::open_with_factories(
        HostOptions::new(
            path.to_path_buf(),
            2,
            "token".into(),
            path.display().to_string(),
        ),
        store,
        BTreeMap::from([(
            "claudeAgent".to_owned(),
            Arc::new(fake.clone()) as Arc<dyn EngineFactory>,
        )]),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    host2.start(&[]).await.unwrap();
    let mut list2 = host2.watch_providers();
    tokio::time::timeout(Duration::from_secs(10), list2.wait_for(Option::is_some))
        .await
        .unwrap()
        .unwrap();
    let cached = value(
        host2
            .mcp()
            .provider_list(
                &caller,
                ProviderListArgs {
                    search: None,
                    host: None,
                    all_hosts: None,
                    compact: None,
                },
            )
            .await,
    );
    let row2 = &cached["providers"][0];
    assert_eq!(row2["loginState"], "logged_out");
    assert_eq!(row2["catalogFreshness"], "cached");
    assert_eq!(row2["models"].as_array().unwrap().len(), 1);
    assert_eq!(row2["models"][0]["id"], "claude-opus-5-5");
}
