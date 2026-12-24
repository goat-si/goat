use super::*;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    McpSecretInput, McpServerInput, ProviderConfigPatch, ProviderEnvironmentPatch,
    ProviderProbeResult,
};
use serde_json::json;

use crate::engine::EngineFactory;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use goat2_host_core::core::HostOptions;

async fn open_test_host() -> (Host, FakeEngine, tempfile::TempDir) {
    open_test_host_with(false).await
}

async fn open_test_host_with(plan_mode_enabled: bool) -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        plan_mode_enabled,
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
            .with_ws_remote(Arc::new(crate::WsRemoteDispatch))
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex = FakeEngine::new(FakeScript::default());
    let probe: ProviderProbeResult = serde_json::from_value(json!({
        "installed": true,
        "version": "1.0.0",
        "status": "ready",
        "auth": { "status": "authenticated", "type": "chatgpt" },
        "models": [{ "slug": "gpt-test", "name": "gpt-test", "isCustom": false, "isDefault": true, "capabilities": null }],
        "checkedAt": "2026-12-04T00:00:00Z"
    }))
    .unwrap();
    codex.set_probe(Ok(probe));
    let factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::from([(
        "codex".to_owned(),
        Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
    )]);
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.start(&[]).await.unwrap();
    (host, codex, dir)
}

#[tokio::test]
async fn raw_peer_settings_redacts_mcp_servers_long_short_and_approval_secrets() {
    let (host, _codex, dir) = open_test_host().await;
    const LONG_SECRET: &str = "targetOnlyLongSecret887766";
    const SHORT_SECRET: &str = "q9z2";
    const APPROVAL_SECRET: &str = "liveApprovalCanary554433";

    WsHost::command(
        &host,
        ClientFrame::SetProviderInstance {
            req_id: "s1".into(),
            client_request_id: "s1".into(),
            machine: None,
            instance_id: ProviderInstanceId::new("codex-sec"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: Some("Sec".into()),
            config: Default::default(),
            environment: vec![ProviderEnvironmentPatch {
                name: "LONG_KEY".into(),
                value: Some(LONG_SECRET.into()),
                sensitive: Some(true),
            }],
        },
    )
    .await
    .unwrap();
    // Inject a legacy short secret directly into provider-secrets.json and reload.
    host.shutdown().await;
    drop(host);
    let secrets_path = dir.path().join("provider-secrets.json");
    let mut on_disk: Value =
        serde_json::from_str(&std::fs::read_to_string(&secrets_path).unwrap()).unwrap();
    on_disk["codex-sec"]["LEGACY_SHORT"] = json!(SHORT_SECRET);
    std::fs::write(&secrets_path, serde_json::to_string(&on_disk).unwrap()).unwrap();

    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex2 = FakeEngine::new(FakeScript::default());
    let factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::from([(
        "codex".to_owned(),
        Arc::new(codex2) as Arc<dyn EngineFactory>,
    )]);
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.start(&[]).await.unwrap();

    let _approval_guard = host.register_approval_value(APPROVAL_SECRET).unwrap();

    WsHost::command(
        &host,
        ClientFrame::UpsertMcpServer {
            machine: None,
            req_id: "m1".into(),
            client_request_id: "m1".into(),
            name: "stdio-srv".into(),
            server: McpServerInput::Stdio {
                enabled: true,
                command: format!("/opt/{LONG_SECRET}/bin"),
                args: vec![
                    SHORT_SECRET.into(),
                    format!("--token={APPROVAL_SECRET}"),
                    format!("--key={LONG_SECRET}"),
                ],
                env: BTreeMap::from([(
                    "API_TOKEN".into(),
                    McpSecretInput::Value {
                        value: "env-val-123456".into(),
                    },
                )]),
            },
        },
    )
    .await
    .unwrap();
    WsHost::command(
        &host,
        ClientFrame::UpsertMcpServer {
            machine: None,
            req_id: "m2".into(),
            client_request_id: "m2".into(),
            name: "http-srv".into(),
            server: McpServerInput::Http {
                enabled: true,
                url: format!("https://mcp.example.com/{LONG_SECRET}/{APPROVAL_SECRET}"),
                headers: BTreeMap::new(),
            },
        },
    )
    .await
    .unwrap();
    WsHost::command(
        &host,
        ClientFrame::UpsertMcpServer {
            machine: None,
            req_id: "m3".into(),
            client_request_id: "m3".into(),
            name: SHORT_SECRET.into(),
            server: McpServerInput::Stdio {
                enabled: true,
                command: SHORT_SECRET.into(),
                args: vec![],
                env: BTreeMap::new(),
            },
        },
    )
    .await
    .unwrap();

    let raw = execute_peer_settings_frame(
        &host,
        Box::new(ClientFrame::SubscribeSettings {
            sub_id: "raw-peer".into(),
            machine: None,
        }),
        "node-a",
    )
    .await
    .unwrap();
    let text = raw.to_string();
    assert!(
        !text.contains(LONG_SECRET),
        "raw peer settings leaked long secret: {text}"
    );
    assert!(
        !text.contains(APPROVAL_SECRET),
        "raw peer settings leaked approval secret: {text}"
    );
    assert!(
        !text.contains(SHORT_SECRET),
        "raw peer settings leaked short secret: {text}"
    );
    let decoded: HostSettings = serde_json::from_value(raw["settings"].clone()).unwrap();
    assert!(!decoded.mcp_servers.contains_key(SHORT_SECRET));
}

#[tokio::test]
async fn peer_patch_provider_atomic_interleaving_preserves_concurrent_rename_enable_and_never_recreates_deleted()
 {
    let (host, _codex, _dir) = open_test_host().await;

    WsHost::command(
        &host,
        ClientFrame::SetProviderInstance {
            req_id: "seed-1".into(),
            client_request_id: "seed-1".into(),
            machine: None,
            instance_id: ProviderInstanceId::new("codex-race"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: false,
            display_name: Some("Original".into()),
            config: Default::default(),
            environment: Vec::new(),
        },
    )
    .await
    .unwrap();

    // 1. Concurrent rename + enable while command_lock is held.
    let lock = host.command_lock_for_test().lock("test-interleave").await;
    let host_bg = host.clone();
    let patch_task = tokio::spawn(async move {
        execute_peer_patch_provider_instance(
            &host_bg,
            "race-patch-1".into(),
            ProviderInstanceId::new("codex-race"),
            None,
            Some(ProviderCodeMode::Off),
        )
        .await
    });
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    host.provider_registry()
        .set_instance(
            &host,
            crate::providers::ProviderInstance {
                instance_id: "codex-race".into(),
                driver: "codex".into(),
                acp_agent_id: None,
                enabled: true,
                display_name: Some("Renamed By Person".into()),
                ..Default::default()
            },
            &ProviderConfigPatch::default(),
            &[],
        )
        .unwrap();
    drop(lock);
    let patch_res = patch_task.await.unwrap().expect("patch must succeed");
    assert_eq!(
        patch_res["enabled"], true,
        "must preserve concurrent enable"
    );
    assert_eq!(patch_res["codeMode"], "off");
    let after = host.provider_registry().instance("codex-race").unwrap();
    assert_eq!(
        after.display_name.as_deref(),
        Some("Renamed By Person"),
        "concurrent rename must not be overwritten by stale snapshot"
    );
    assert!(after.enabled, "concurrent enable must not be undone");
    assert_eq!(
        crate::providers::settings::code_mode_of(&after.config),
        ProviderCodeMode::Off
    );

    // 2. Idempotent replay does NOT overwrite a person's subsequent edit, and mismatched
    // args with the same client_request_id fail with idempotency_conflict.
    let first_disable = execute_peer_patch_provider_instance(
        &host,
        "patch-idem-1".into(),
        ProviderInstanceId::new("codex-race"),
        Some(false),
        None,
    )
    .await
    .unwrap();
    assert_eq!(first_disable["enabled"], false);
    host.provider_registry()
        .set_instance(
            &host,
            crate::providers::ProviderInstance {
                instance_id: "codex-race".into(),
                driver: "codex".into(),
                acp_agent_id: None,
                enabled: true,
                display_name: Some("Renamed By Person".into()),
                ..Default::default()
            },
            &ProviderConfigPatch::default(),
            &[],
        )
        .unwrap();
    let replay = execute_peer_patch_provider_instance(
        &host,
        "patch-idem-1".into(),
        ProviderInstanceId::new("codex-race"),
        Some(false),
        None,
    )
    .await
    .unwrap();
    assert_eq!(replay["enabled"], false);
    assert!(
        host.provider_registry()
            .instance("codex-race")
            .unwrap()
            .enabled,
        "replayed client_request_id must not re-apply old disable over person's later enable"
    );
    let conflict = execute_peer_patch_provider_instance(
        &host,
        "patch-idem-1".into(),
        ProviderInstanceId::new("codex-race"),
        Some(true),
        None,
    )
    .await
    .expect_err("reusing clientRequestId with different args must fail");
    assert_eq!(conflict.reason, "idempotency_conflict", "{conflict:?}");

    // 3. Concurrent delete while command_lock is held -> MUST return provider_not_found and
    // NEVER recreate the deleted instance.
    let lock = host
        .command_lock_for_test()
        .lock("test-interleave-del")
        .await;
    let host_bg = host.clone();
    let del_patch_task = tokio::spawn(async move {
        execute_peer_patch_provider_instance(
            &host_bg,
            "race-patch-del".into(),
            ProviderInstanceId::new("codex-race"),
            Some(true),
            None,
        )
        .await
    });
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    host.provider_registry()
        .delete_instance(&host, "codex-race")
        .unwrap();
    drop(lock);
    let del_err = del_patch_task
        .await
        .unwrap()
        .expect_err("patch against concurrently deleted provider must fail");
    assert_eq!(del_err.reason, "provider_not_found", "{del_err:?}");
    assert!(
        host.provider_registry().instance("codex-race").is_none(),
        "deleted provider must NEVER be recreated by concurrent patch"
    );
}

#[tokio::test]
async fn peer_patch_provider_durable_idempotency_survives_restart_lru_eviction_and_crash_pending() {
    let (host, _codex, dir) = open_test_host().await;

    WsHost::command(
        &host,
        ClientFrame::SetProviderInstance {
            req_id: "seed-dur".into(),
            client_request_id: "seed-dur".into(),
            machine: None,
            instance_id: ProviderInstanceId::new("codex-dur"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: Some("Durable".into()),
            config: Default::default(),
            environment: Vec::new(),
        },
    )
    .await
    .unwrap();

    // 1. Apply patch disabling codex-dur and setting codeMode=off.
    let first = execute_peer_patch_provider_instance(
        &host,
        "dur-key-1".into(),
        ProviderInstanceId::new("codex-dur"),
        Some(false),
        Some(ProviderCodeMode::Off),
    )
    .await
    .unwrap();
    assert_eq!(first["enabled"], false);
    assert_eq!(first["codeMode"], "off");

    // Person re-enables codex-dur and changes codeMode back to auto.
    let mut auto_cfg = ProviderConfigPatch::default();
    auto_cfg.0.insert("codeMode".into(), Some("auto".into()));
    host.provider_registry()
        .set_instance(
            &host,
            crate::providers::ProviderInstance {
                instance_id: "codex-dur".into(),
                driver: "codex".into(),
                acp_agent_id: None,
                enabled: true,
                display_name: Some("Durable".into()),
                ..Default::default()
            },
            &auto_cfg,
            &[],
        )
        .unwrap();

    // 2. Evict in-memory dedupe (simulating LRU eviction) WITHOUT restarting.
    {
        host.clear_dedupe_for_test();
    }
    let after_evict = execute_peer_patch_provider_instance(
        &host,
        "dur-key-1".into(),
        ProviderInstanceId::new("codex-dur"),
        Some(false),
        Some(ProviderCodeMode::Off),
    )
    .await
    .unwrap();
    assert_eq!(
        after_evict["enabled"], false,
        "LRU-evicted replay must return original enabled=false"
    );
    assert_eq!(
        after_evict["codeMode"], "off",
        "LRU-evicted replay must return original codeMode=off"
    );
    let current = host.provider_registry().instance("codex-dur").unwrap();
    assert!(
        current.enabled,
        "LRU-evicted replay must NOT undo person's later enable"
    );
    assert_eq!(
        crate::providers::settings::code_mode_of(&current.config),
        ProviderCodeMode::Auto,
        "LRU-evicted replay must NOT undo person's later codeMode=auto"
    );
    {
        host.clear_dedupe_for_test();
    }
    let conflict_evict = execute_peer_patch_provider_instance(
        &host,
        "dur-key-1".into(),
        ProviderInstanceId::new("codex-dur"),
        Some(true),
        Some(ProviderCodeMode::Off),
    )
    .await
    .expect_err("different args on evicted durable key must fail with idempotency_conflict");
    assert_eq!(
        conflict_evict.reason, "idempotency_conflict",
        "{conflict_evict:?}"
    );

    // 3. Restart the target host completely (fresh process state, same data_dir).
    host.shutdown().await;
    drop(host);
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex2 = FakeEngine::new(FakeScript::default());
    let factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::from([(
        "codex".to_owned(),
        Arc::new(codex2) as Arc<dyn EngineFactory>,
    )]);
    let host2 = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host2.start(&[]).await.unwrap();

    let after_restart = execute_peer_patch_provider_instance(
        &host2,
        "dur-key-1".into(),
        ProviderInstanceId::new("codex-dur"),
        Some(false),
        Some(ProviderCodeMode::Off),
    )
    .await
    .unwrap();
    assert_eq!(
        after_restart["enabled"], false,
        "post-restart replay must return original enabled=false"
    );
    assert_eq!(
        after_restart["codeMode"], "off",
        "post-restart replay must return original codeMode=off"
    );
    let after_restart_inst = host2.provider_registry().instance("codex-dur").unwrap();
    assert!(
        after_restart_inst.enabled,
        "post-restart replay must NOT undo person's later enable"
    );
    assert_eq!(
        crate::providers::settings::code_mode_of(&after_restart_inst.config),
        ProviderCodeMode::Auto,
        "post-restart replay must NOT undo person's later codeMode=auto"
    );

    let conflict_restart = execute_peer_patch_provider_instance(
        &host2,
        "dur-key-1".into(),
        ProviderInstanceId::new("codex-dur"),
        Some(false),
        None,
    )
    .await
    .expect_err("different args after restart must fail with idempotency_conflict");
    assert_eq!(
        conflict_restart.reason, "idempotency_conflict",
        "{conflict_restart:?}"
    );

    // 4. Crash after reservation/mutation before receipt finalization: a pending durable
    // receipt row on disk MUST fail closed with unknown_outcome and NEVER re-apply the patch.
    let pending_args = json!({
        "type": "patch_provider_instance",
        "instanceId": "codex-dur",
        "enabled": Some(false),
        "codeMode": Option::<ProviderCodeMode>::None,
    });
    let keys2 = host2.keys();
    let reserved = crate::core::command_receipts::reserve_raw(
        &keys2,
        "crash-pending-key",
        &pending_args,
        &json!({ "pending": true }),
    )
    .await
    .unwrap();
    assert!(reserved.is_none());
    let pending_err = execute_peer_patch_provider_instance(
        &host2,
        "crash-pending-key".into(),
        ProviderInstanceId::new("codex-dur"),
        Some(false),
        None,
    )
    .await
    .expect_err("retry against pending unfinalized receipt must return unknown_outcome");
    assert_eq!(pending_err.reason, "unknown_outcome", "{pending_err:?}");
    assert!(
        host2
            .provider_registry()
            .instance("codex-dur")
            .unwrap()
            .enabled,
        "pending receipt retry must NOT mutate provider state"
    );
    host2.shutdown().await;
}

#[test]
fn a_remote_sign_in_defaults_codex_to_device_code_but_allows_explicit_chatgpt_oauth() {
    assert_eq!(
        remote_sign_in_method("codex", None),
        Some("chatgpt-device-code")
    );
    assert_eq!(remote_sign_in_method("codex", Some("chatgpt")), None);
    assert_eq!(
        remote_sign_in_method("codex", Some("chatgpt-device-code")),
        None
    );
    assert_eq!(remote_sign_in_method("codex", Some("api-key")), None);
    assert_eq!(remote_sign_in_method("claudeAgent", None), None);
    assert_eq!(remote_sign_in_method("antigravity", None), None);
}

#[test]
fn provider_step_keys_are_scoped_per_sending_machine_and_keyed_by_this_hosts_salt() {
    let dir = tempfile::tempdir().unwrap();
    let salt = peer_key_salt(dir.path()).unwrap();
    assert_eq!(salt.len(), 32);
    assert_eq!(
        peer_key_salt(dir.path()).unwrap(),
        salt,
        "kept across calls and restarts"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join(PEER_KEY_SALT_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "private to this user");
    }
    let a = peer_scoped_provider_request_id(&salt, "node-a", "k");
    assert_eq!(a, peer_scoped_provider_request_id(&salt, "node-a", "k"));
    assert_ne!(a, peer_scoped_provider_request_id(&salt, "node-b", "k"));
    // Without the salt a local client cannot derive the key.
    assert_ne!(
        a,
        peer_scoped_provider_request_id(&[0u8; 32], "node-a", "k")
    );
    assert_ne!(a, "k");
    assert!(a.len() <= 256);
}

#[tokio::test]
async fn peer_mcp_patch_keeps_hidden_keys_sends_no_text_and_replays_by_request_key() {
    let (host, _codex, _dir) = open_test_host().await;
    const LONG_SECRET: &str = "targetOnlyLongSecret887766";
    WsHost::command(
        &host,
        ClientFrame::SetProviderInstance {
            req_id: "s1".into(),
            client_request_id: "s1".into(),
            machine: None,
            instance_id: ProviderInstanceId::new("codex-sec"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: Some("Sec".into()),
            config: Default::default(),
            environment: vec![ProviderEnvironmentPatch {
                name: "LONG_KEY".into(),
                value: Some(LONG_SECRET.into()),
                sensitive: Some(true),
            }],
        },
    )
    .await
    .unwrap();
    let secret = |value: &str| McpSecretInput::Value {
        value: value.into(),
    };
    let upsert = |key: &str, env: BTreeMap<String, McpSecretInput>| ClientFrame::UpsertMcpServer {
        machine: None,
        req_id: key.into(),
        client_request_id: key.into(),
        name: "db".into(),
        server: McpServerInput::Stdio {
            enabled: true,
            command: format!("/opt/{LONG_SECRET}/bin"),
            args: vec!["--ro".into(), format!("--key={LONG_SECRET}")],
            env,
        },
    };
    WsHost::command(
        &host,
        upsert(
            "m1",
            BTreeMap::from([
                // A key named like a secret: the person on the other machine never sees it.
                (LONG_SECRET.to_owned(), secret("hidden-value-1")),
                ("API_TOKEN".to_owned(), secret("visible-value-2")),
            ]),
        ),
    )
    .await
    .unwrap();
    let patch = |key: &str| ClientFrame::PatchMcpServer {
        req_id: key.into(),
        client_request_id: key.into(),
        name: "db".into(),
        enabled: Some(false),
        remove_keys: vec!["API_TOKEN".into()],
        machine: None,
    };

    let reply = execute_peer_settings_frame(&host, Box::new(patch("p1")), "node-a")
        .await
        .unwrap();
    assert!(!reply.to_string().contains(LONG_SECRET), "{reply}");
    let McpServerConfig::Stdio {
        enabled,
        command,
        args,
        env,
    } = host.settings_store().get().mcp_servers["db"].clone()
    else {
        panic!("stdio")
    };
    assert!(!enabled);
    assert_eq!(
        command,
        format!("/opt/{LONG_SECRET}/bin"),
        "command stays as stored"
    );
    assert_eq!(
        args,
        vec!["--ro".to_owned(), format!("--key={LONG_SECRET}")]
    );
    assert!(env.contains_key(LONG_SECRET), "hidden key kept: {env:?}");
    assert!(!env.contains_key("API_TOKEN"), "the dropped key is removed");

    // The answer was lost; meanwhile the server is turned on and API_TOKEN set again here. The same
    // request again replays what it did instead of undoing that.
    WsHost::command(
        &host,
        upsert(
            "m2",
            BTreeMap::from([
                (LONG_SECRET.to_owned(), McpSecretInput::Keep),
                ("API_TOKEN".to_owned(), secret("visible-value-3")),
            ]),
        ),
    )
    .await
    .unwrap();
    execute_peer_settings_frame(&host, Box::new(patch("p1")), "node-a")
        .await
        .unwrap();
    let McpServerConfig::Stdio { enabled, env, .. } =
        host.settings_store().get().mcp_servers["db"].clone()
    else {
        panic!("stdio")
    };
    assert!(enabled, "a replay does not turn it off again");
    assert!(
        env.contains_key("API_TOKEN"),
        "a replay does not drop the new secret"
    );

    // A server this machine does not have is not made from another one.
    let missing = execute_peer_settings_frame(
        &host,
        Box::new(ClientFrame::PatchMcpServer {
            req_id: "p2".into(),
            client_request_id: "p2".into(),
            name: "fresh".into(),
            enabled: Some(true),
            remove_keys: vec![],
            machine: None,
        }),
        "node-a",
    )
    .await
    .unwrap_err();
    assert_eq!(missing.reason, "mcp_server_not_found", "{missing:?}");
    assert!(
        !host
            .settings_store()
            .get()
            .mcp_servers
            .contains_key("fresh")
    );
}

#[tokio::test]
async fn peer_mcp_upsert_keeps_what_the_sender_saw_redacted_and_echoes_no_secret() {
    let (host, _codex, _dir) = open_test_host().await;
    const LONG_SECRET: &str = "targetOnlyLongSecret887766";
    const TYPED_SECRET: &str = "typedAtHomeSecret44556677";
    WsHost::command(
        &host,
        ClientFrame::SetProviderInstance {
            req_id: "s1".into(),
            client_request_id: "s1".into(),
            machine: None,
            instance_id: ProviderInstanceId::new("codex-sec"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: Some("Sec".into()),
            config: Default::default(),
            environment: vec![ProviderEnvironmentPatch {
                name: "LONG_KEY".into(),
                value: Some(LONG_SECRET.into()),
                sensitive: Some(true),
            }],
        },
    )
    .await
    .unwrap();
    WsHost::command(
        &host,
        ClientFrame::UpsertMcpServer {
            machine: None,
            req_id: "m1".into(),
            client_request_id: "m1".into(),
            name: "db".into(),
            server: McpServerInput::Stdio {
                enabled: true,
                command: format!("/opt/{LONG_SECRET}/bin"),
                args: vec!["--ro".into(), format!("--key={LONG_SECRET}")],
                env: BTreeMap::from([(
                    LONG_SECRET.to_owned(),
                    McpSecretInput::Value {
                        value: "hidden-value-1".into(),
                    },
                )]),
            },
        },
    )
    .await
    .unwrap();

    // What another machine sees of it, as its settings feed shows it.
    let seen = execute_peer_settings_frame(
        &host,
        Box::new(ClientFrame::SubscribeSettings {
            sub_id: "s".into(),
            machine: None,
        }),
        "node-a",
    )
    .await
    .unwrap();
    let seen_cfg: McpServerConfig =
        serde_json::from_value(seen["settings"]["mcpServers"]["db"].clone()).unwrap();
    let McpServerConfig::Stdio {
        command: seen_command,
        args: seen_args,
        env: seen_env,
        ..
    } = seen_cfg
    else {
        panic!("stdio")
    };
    assert!(!seen_command.contains(LONG_SECRET));
    assert!(seen_env.is_empty(), "the secret-named key is never shown");

    // The person adds a key there and saves the rest as they saw it.
    let upsert = |key: &str, args: Vec<String>| ClientFrame::UpsertMcpServer {
        machine: None,
        req_id: key.into(),
        client_request_id: key.into(),
        name: "db".into(),
        server: McpServerInput::Stdio {
            enabled: true,
            command: seen_command.clone(),
            args,
            env: BTreeMap::from([(
                "API_TOKEN".to_owned(),
                McpSecretInput::Value {
                    value: TYPED_SECRET.into(),
                },
            )]),
        },
    };
    let reply =
        execute_peer_settings_frame(&host, Box::new(upsert("u1", seen_args.clone())), "node-a")
            .await
            .unwrap();
    let reply_text = reply.to_string();
    assert!(!reply_text.contains(TYPED_SECRET), "{reply_text}");
    assert!(!reply_text.contains(LONG_SECRET), "{reply_text}");
    assert_eq!(
        reply["mcpServer"]["env"]["API_TOKEN"]["hasValue"], true,
        "{reply}"
    );
    let McpServerConfig::Stdio {
        command, args, env, ..
    } = host.settings_store().get().mcp_servers["db"].clone()
    else {
        panic!("stdio")
    };
    assert_eq!(
        command,
        format!("/opt/{LONG_SECRET}/bin"),
        "redacted command restored"
    );
    assert_eq!(
        args,
        vec!["--ro".to_owned(), format!("--key={LONG_SECRET}")]
    );
    assert!(env.contains_key(LONG_SECRET), "hidden key kept: {env:?}");
    assert!(
        env["API_TOKEN"].has_value,
        "the typed secret is stored here"
    );

    // An edit that keeps a redaction mark would store the mark itself: refused, nothing changes.
    let mut edited = seen_args.clone();
    edited[1].push_str("-extra");
    let refused = execute_peer_settings_frame(&host, Box::new(upsert("u2", edited)), "node-a")
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "invalid_request", "{refused:?}");
    let McpServerConfig::Stdio { args, .. } = host.settings_store().get().mcp_servers["db"].clone()
    else {
        panic!("stdio")
    };
    assert_eq!(args[1], format!("--key={LONG_SECRET}"));
}

#[tokio::test]
async fn peer_storage_cleanup_snapshot_filters_target_secrets_and_fails_closed_on_ids() {
    let (host, _codex, _dir) = open_test_host().await;
    const LONG_SECRET: &str = "targetOnlyCleanupSecret445566";
    const APPROVAL_SECRET: &str = "liveCleanupApproval998877";
    WsHost::command(
        &host,
        ClientFrame::SetProviderInstance {
            req_id: "s1".into(),
            client_request_id: "s1".into(),
            machine: None,
            instance_id: ProviderInstanceId::new("codex-sec"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: Some("Sec".into()),
            config: Default::default(),
            environment: vec![ProviderEnvironmentPatch {
                name: "LONG_KEY".into(),
                value: Some(LONG_SECRET.into()),
                sensitive: Some(true),
            }],
        },
    )
    .await
    .unwrap();
    let _approval = host.register_approval_value(APPROVAL_SECRET).unwrap();
    let run = |id: &str,
               number: u64,
               error: Option<String>|
     -> goat2_contracts::storage_cleanup::StorageCleanupRun {
        let mut v = json!({
            "runId": id, "number": number, "state": "finished", "trigger": "manual",
            "startedAt": "2026-12-07T00:00:00.000Z", "finishedAt": "2026-12-07T00:00:01.000Z",
            "checked": 1, "total": 1, "counts": {"removed": 1, "kept": 0, "failed": 0}
        });
        if let Some(error) = error {
            v["error"] = json!(error);
        }
        serde_json::from_value(v).unwrap()
    };
    let report = |id: &str| -> goat2_contracts::storage_cleanup::StorageCleanupReport {
        serde_json::from_value(json!({
            "runId": id, "trigger": "manual", "startedAt": "2026-12-07T00:00:00.000Z",
            "finishedAt": "2026-12-07T00:00:01.000Z",
            "entries": [{
                "kind": "worktree", "outcome": "failed",
                "reason": format!("git said {LONG_SECRET} and {APPROVAL_SECRET}"),
                "path": format!("/w/{LONG_SECRET}"), "projectPath": "/repo",
                "threadId": null, "threadTitle": format!("deploy {APPROVAL_SECRET}"),
                "bytes": null, "files": null
            }],
            "counts": {"removed": 0, "kept": 0, "failed": 1}, "omittedCount": 0, "bytesFreed": 0
        }))
        .unwrap()
    };
    host.forge_state().storage_cleanup().publish_run(run(
        "run-1",
        1,
        Some(format!("failed: {LONG_SECRET}")),
    ));
    host.forge_state()
        .storage_cleanup()
        .publish(report("run-1"));

    let snapshot = execute_peer_settings_frame(
        &host,
        Box::new(ClientFrame::SubscribeStorageCleanup {
            sub_id: "s".into(),
            machine: None,
        }),
        "node-a",
    )
    .await
    .unwrap();
    let text = snapshot.to_string();
    assert!(!text.contains(LONG_SECRET), "{text}");
    assert!(!text.contains(APPROVAL_SECRET), "{text}");
    assert_eq!(snapshot["report"]["runId"], "run-1", "{snapshot}");
    let runs = snapshot["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1, "{snapshot}");
    assert_eq!(runs[0]["runId"], "run-1");
    assert!(
        runs[0]["error"].as_str().unwrap().contains("[REDACTED]"),
        "{snapshot}"
    );

    // A run whose id or state the filter would change refuses the whole read (fail closed): the
    // asking host never reads a changed state as an ended run, nor a feed with a run missing.
    for odd in [
        serde_json::to_value(run(&format!("run-{LONG_SECRET}"), 2, None)).unwrap(),
        {
            let mut v = serde_json::to_value(run("run-3", 3, None)).unwrap();
            v["state"] = json!(format!("running-{LONG_SECRET}"));
            v
        },
    ] {
        host.forge_state()
            .storage_cleanup()
            .publish_run(serde_json::from_value(odd).unwrap());
        let refused = execute_peer_settings_frame(
            &host,
            Box::new(ClientFrame::SubscribeStorageCleanup {
                sub_id: "s".into(),
                machine: None,
            }),
            "node-a",
        )
        .await
        .unwrap_err();
        assert_eq!(refused.reason, "internal", "{refused:?}");
        assert!(!refused.message.contains(LONG_SECRET));
        host.forge_state()
            .storage_cleanup()
            .publish_run(run("run-9", 9, None));
    }
    host.shutdown().await;
}

/// Another machine's window never changes whether this machine's agents run behind the Vault fence, and nothing else
/// of such a frame is applied. Its other settings changes run as before.
#[tokio::test]
async fn a_linked_machine_cannot_change_the_vault_fence() {
    let (host, _codex, _dir) = open_test_host().await;
    let update = |key: &str, fields: Value| {
        let mut frame = json!({"type": "update_settings", "reqId": key, "clientRequestId": key});
        for (name, value) in fields.as_object().unwrap() {
            frame[name] = value.clone();
        }
        Box::new(serde_json::from_value::<ClientFrame>(frame).unwrap())
    };
    for on in [true, false] {
        let fields = json!({"vaultFenceEnabled": on, "promptSuggestions": false});
        let refused = execute_peer_settings_frame(&host, update("f1", fields), "node-a")
            .await
            .unwrap_err();
        assert_eq!(refused.reason, "not_allowed", "{refused:?}");
    }
    assert!(host.settings_store().get().prompt_suggestions);
    execute_peer_settings_frame(
        &host,
        update("p1", json!({"promptSuggestions": false})),
        "node-a",
    )
    .await
    .unwrap();
    assert!(!host.settings_store().get().prompt_suggestions);
    host.shutdown().await;
}

/// A peer's settings command (a provider change: peer RPC entry, settings match, serialized command
/// path, its execute part) runs on a 1.25 MiB thread stack. A debug build keeps every temporary of
/// an async fn in its stack frame, and this chain once took over 1.9 MB of a 2 MB test thread
/// (#4714); each stage now runs in its own boxed frame, on the same task. An overflow aborts the
/// test binary.
#[test]
fn a_peer_settings_command_fits_a_small_thread_stack() {
    // Measured in a debug build (macOS arm64): 1621 KiB before the split, 826 KiB after.
    const STACK: usize = 1280 * 1024;
    let run = std::thread::Builder::new().stack_size(STACK).spawn(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (host, _codex, _dir) = open_test_host().await;
            let access = goat2_host_peer::access::PeerAccess::new("self-host");
            access.set_members(["self-host", "node-a"].map(str::to_owned).into());
            let peer = goat2_host_peer::peer::Peer {
                node_id: "node-a".into(),
                name: "node-a".into(),
            };
            let frame = ClientFrame::SetProviderInstance {
                req_id: "p1".into(),
                client_request_id: "p1".into(),
                machine: None,
                instance_id: ProviderInstanceId::new("codex-peer"),
                driver: "codex".into(),
                acp_agent_id: None,
                enabled: true,
                display_name: Some("Peer".into()),
                config: Default::default(),
                environment: Vec::new(),
            };
            let request = goat2_host_peer::rpc::PeerRpcRequest {
                req_id: "r1".into(),
                body: goat2_host_peer::rpc::PeerRpcBody::UiSettings {
                    frame: Box::new(frame),
                },
                brain_fence: None,
            };
            let handled = goat2_host_core::mcp::remote_dispatch::handle_peer_rpc_with_access(
                &host,
                &peer,
                request,
                Some(&access),
            );
            let size = std::mem::size_of_val(&handled);
            eprintln!("peer RPC future: {size} bytes");
            assert!(size <= 16 * 1024, "peer RPC future is {size} bytes");
            let reply = handled.await;
            assert!(reply.error.is_none(), "{reply:?}");
            // The settings handler answers its own Result inside a successful RPC response.
            let answer = reply.value.expect("a settings answer");
            serde_json::from_value::<Result<Value, goat2_contracts::CommandError>>(answer)
                .expect("a settings result")
                .expect("the provider change ran");
            let settings = execute_peer_settings_frame(
                &host,
                Box::new(ClientFrame::SubscribeSettings {
                    sub_id: "s1".into(),
                    machine: None,
                }),
                "node-a",
            );
            let size = std::mem::size_of_val(&settings);
            eprintln!("peer settings future: {size} bytes");
            // The command runs on the heap, so a new settings field does not grow this future.
            assert!(size <= 4 * 1024, "peer settings future is {size} bytes");
            settings.await.unwrap();
            host.shutdown().await;
        });
    });
    run.unwrap().join().expect("the peer settings command ran");
}

/// A probe error is copied into `planMode.reason`, and #5147 added the plan tier (which falls back
/// to the auth label) and the catalog time: none of them may carry this host's secrets to a peer.
#[tokio::test]
async fn peer_providers_redact_plan_mode_reason_plan_tier_and_catalog_time() {
    const SECRET: &str = "targetOnlyProbeCanary665544";
    // Plan mode on: a failed probe's message becomes the Plan mode reason.
    let (host, codex, _dir) = open_test_host_with(true).await;
    let probe: ProviderProbeResult = serde_json::from_value(json!({
        "installed": true,
        "version": "1.0.0",
        "status": "error",
        "message": format!("probe failed with {SECRET}"),
        "auth": {
            "status": "authenticated",
            "type": "chatgpt",
            "label": format!("acct-{SECRET}"),
            "planTier": format!("tier-{SECRET}")
        },
        "models": [],
        "catalogFetchedAt": format!("2026-12-04T00:00:00Z {SECRET}"),
        "checkedAt": "2026-12-04T00:00:00Z"
    }))
    .unwrap();
    codex.set_probe(Ok(probe));
    WsHost::command(
        &host,
        ClientFrame::SetProviderInstance {
            req_id: "s1".into(),
            client_request_id: "s1".into(),
            machine: None,
            instance_id: ProviderInstanceId::new("codex-sec"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: Some("Sec".into()),
            config: Default::default(),
            environment: vec![ProviderEnvironmentPatch {
                name: "LONG_KEY".into(),
                value: Some(SECRET.into()),
                sensitive: Some(true),
            }],
        },
    )
    .await
    .unwrap();
    let refresh: ClientFrame = serde_json::from_value(
        json!({"type": "refresh_providers", "reqId": "r1", "clientRequestId": "rp-sec"}),
    )
    .unwrap();
    WsHost::command(&host, refresh).await.unwrap();
    let start = std::time::Instant::now();
    loop {
        let errored = host.provider_registry().current().is_some_and(|list| {
            list.iter().any(|e| {
                e.instance_id.as_str() == "codex-sec"
                    && e.probe.status == goat2_contracts::ServerProviderState::Error
            })
        });
        if errored {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "codex-sec never reported its probe error: {:?}",
            host.provider_registry().current().map(|list| list
                .iter()
                .map(|e| (
                    e.instance_id.to_string(),
                    e.probe.status,
                    e.probe.message.clone()
                ))
                .collect::<Vec<_>>())
        );
        // discipline-allow: test-fixed-sleep bounded poll (10 s cap) for the refreshed row; nothing is read after a fixed wait
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let raw = execute_peer_settings_frame(
        &host,
        Box::new(ClientFrame::SubscribeProviders {
            sub_id: "raw-providers".into(),
            machine: None,
        }),
        "node-a",
    )
    .await
    .unwrap();
    let text = raw.to_string();
    assert!(!text.contains(SECRET), "peer providers leaked: {text}");
    let row = raw["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["instanceId"] == "codex-sec")
        .unwrap_or_else(|| panic!("no codex-sec row: {text}"));
    assert_eq!(row["planMode"]["reason"], "probe failed with [REDACTED]");
    assert_eq!(row["probe"]["auth"]["planTier"], "tier-[REDACTED]");
    host.shutdown().await;
}

/// Re-homed from `goat2-host-core/src/core/commands/dedupe_tests.rs` (P16-1 C1.3):
/// the peer settings boundary refuses `BotChannel` with `bot_channels_disabled` when disabled.
#[tokio::test]
async fn peer_bot_channel_rejects_when_disabled() {
    use goat2_contracts::BotChannelOp;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into())
        .with_ws_remote(Arc::new(crate::WsRemoteDispatch));
    opts.bot_channels_enabled = false;
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let remote_err = execute_peer_settings_frame(
        &host,
        Box::new(ClientFrame::BotChannel {
            req_id: "r-peer-1".into(),
            client_request_id: "cid-peer-1".into(),
            request: BotChannelOp::ListConnections { platform: None },
            machine: None,
        }),
        "peer-node",
    )
    .await
    .unwrap_err();
    assert_eq!(remote_err.reason, "bot_channels_disabled");
    host.shutdown().await;
}

/// The name of the entry a refused sign-in conflicts with goes to the asking machine without this host's secrets.
#[tokio::test]
async fn a_refused_sign_in_names_the_other_entry_without_a_secret_of_this_host() {
    const SECRET: &str = "ownerOnlySecret-554433221100";
    let (host, _codex, _dir) = open_test_host().await;
    let frame = json!({
        "type": "set_provider_instance", "reqId": "s", "clientRequestId": "s", "instanceId": "codex_env",
        "driver": "codex", "enabled": true, "environment": [{"name": "OWNER_KEY", "value": SECRET}],
    });
    WsHost::command(&host, serde_json::from_value(frame).unwrap())
        .await
        .unwrap();
    let mut state = serde_json::from_value(json!({
        "instanceId": "codex_new", "phase": "failed", "flowId": "f", "authorizationUrl": null, "expiresAt": null,
        "message": format!("This account is already signed in as Main {SECRET}."),
        "failure": {"reason": "duplicate_account", "instanceId": "codex_main", "alias": format!("Main {SECRET}")},
    }))
    .unwrap();
    PeerSecretFilter::new(&host).sanitize_auth_state(&mut state);
    let sent = serde_json::to_value(&state).unwrap();
    assert!(!sent.to_string().contains(SECRET), "{sent}");
    assert_eq!(sent["failure"]["instanceId"], "codex_main");
    assert!(
        sent["failure"]["alias"]
            .as_str()
            .unwrap()
            .starts_with("Main ")
    );
    host.shutdown().await;
}
