use super::{ACP_REGISTRY, ProviderInstance, ProviderRefusal, settings};

mod acp_local_and_antigravity_settings_tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use goat2_contracts::ProviderConfigPatch;

    use super::{ACP_REGISTRY, ProviderInstance, ProviderRefusal, settings};
    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::acp::{ANTIGRAVITY, RegistrySource};
    use crate::engine::fake::{FakeEngine, FakeScript};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn set_instance_wires_local_acp_presets_custom_local_and_antigravity_auth_modes() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let mut factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        factories.insert(
            "codex".into(),
            Arc::new(FakeEngine::new(FakeScript::default())),
        );
        factories.insert(
            ANTIGRAVITY.into(),
            Arc::new(crate::engine::acp::antigravity_factory(
                &path,
                Some(std::path::Path::new("/goat2-no/agy")),
            )),
        );
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_acp_registry(RegistrySource::new(&path).unwrap());
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;

        // 1. Registry source without acpAgentId is still rejected.
        let err = providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "reg-missing".into(),
                    driver: ACP_REGISTRY.into(),
                    acp_agent_id: None,
                    enabled: true,
                    ..Default::default()
                },
                &ProviderConfigPatch::default(),
                &[],
            )
            .unwrap_err();
        assert!(matches!(err, ProviderRefusal::Invalid(_)), "{err:?}");

        // 2. Custom local ACP command without acpAgentId succeeds.
        let local_patch = ProviderConfigPatch(
            [
                (settings::SOURCE.to_owned(), Some("local".to_owned())),
                (
                    settings::COMMAND_PATH.to_owned(),
                    Some("/goat2-no/custom-acp".to_owned()),
                ),
                (
                    settings::COMMAND_ARGS.to_owned(),
                    Some(r#"["acp","--stdio"]"#.to_owned()),
                ),
            ]
            .into(),
        );
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "my-local-acp".into(),
                    driver: ACP_REGISTRY.into(),
                    acp_agent_id: None,
                    enabled: true,
                    ..Default::default()
                },
                &local_patch,
                &[],
            )
            .unwrap();
        assert!(providers.instance("my-local-acp").is_some());

        // 3. Built-in local preset ("omp" / "minimax-code") succeeds without needing source patch.
        for (id, preset) in [("omp-inst", "omp"), ("mcode-inst", "minimax-code")] {
            providers
                .set_instance(
                    &host,
                    ProviderInstance {
                        instance_id: id.into(),
                        driver: ACP_REGISTRY.into(),
                        acp_agent_id: Some(preset.into()),
                        enabled: true,
                        ..Default::default()
                    },
                    &ProviderConfigPatch::default(),
                    &[],
                )
                .unwrap();
        }

        // 4. Antigravity auth settings update without exposing secret apiKey values on the wire.
        let agy_patch = ProviderConfigPatch(
            [
                (
                    settings::AUTH_METHOD.to_owned(),
                    Some("gemini-api-key".to_owned()),
                ),
                (
                    settings::API_KEY.to_owned(),
                    Some("AIza-never-on-wire-999".to_owned()),
                ),
            ]
            .into(),
        );
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: ANTIGRAVITY.into(),
                    driver: ANTIGRAVITY.into(),
                    enabled: true,
                    ..Default::default()
                },
                &agy_patch,
                &[],
            )
            .unwrap();
        let entry = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|e| e.instance_id.as_str() == ANTIGRAVITY)
            .unwrap();
        assert!(entry.config.contains(&settings::AUTH_METHOD.to_owned()));
        assert!(entry.config.contains(&settings::API_KEY.to_owned()));
        let wire_json = serde_json::to_string(&entry).unwrap();
        assert!(
            !wire_json.contains("AIza-never-on-wire-999"),
            "apiKey leaked onto providers wire: {wire_json}"
        );
    }

    #[tokio::test]
    async fn delete_instance_removes_extra_and_refuses_default_or_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions::new(path.clone(), 1, "secret".into(), "/".into());
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let mut factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        factories.insert(
            "codex".into(),
            Arc::new(FakeEngine::new(FakeScript::default())),
        );
        factories.insert(
            "grok".into(),
            Arc::new(crate::engine::acp::grok_factory(
                &path,
                Some(std::path::Path::new("/goat2-no/grok")),
            )),
        );
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;

        // 1. Refuses deleting built-in default instances.
        let err = providers.delete_instance(&host, "codex").unwrap_err();
        assert!(matches!(err, ProviderRefusal::Invalid(_)), "{err:?}");

        // 2. Refuses deleting unknown instances.
        let err = providers.delete_instance(&host, "codex-99").unwrap_err();
        assert!(matches!(err, ProviderRefusal::NotFound(_)), "{err:?}");

        // 3. Adds an extra Codex account with an env secret and private home, then deletes it cleanly.
        let env_patch = vec![goat2_contracts::ProviderEnvironmentPatch {
            name: "OPENAI_ORG_ID".into(),
            value: Some("org-secret-123".into()),
            sensitive: Some(true),
        }];
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "codex-2".into(),
                    driver: "codex".into(),
                    display_name: Some("Work".into()),
                    enabled: true,
                    ..Default::default()
                },
                &ProviderConfigPatch::default(),
                &env_patch,
            )
            .unwrap();
        let home_dir = dir.path().join("provider-homes").join("codex-2");
        std::fs::create_dir_all(&home_dir).unwrap();
        std::fs::write(home_dir.join("auth.json"), "{}").unwrap();

        providers.delete_instance(&host, "codex-2").unwrap();
        assert!(providers.instance("codex-2").is_none());
        assert!(!home_dir.exists(), "private home dir should be removed");
        assert!(
            !host
                .current_providers()
                .unwrap_or_default()
                .iter()
                .any(|e| e.instance_id.as_str() == "codex-2")
        );

        // 4. Deleting an extra Grok instance also cleans up its per-instance stored API key file.
        let grok_auth =
            goat2_engine_acp::agents::grok_auth::GrokAuth::new(dir.path().join("providers/grok"));
        grok_auth.save_key("grok-2", "xai-extra-key").unwrap();
        assert!(grok_auth.has_key("grok-2"));
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "grok-2".into(),
                    driver: "grok".into(),
                    enabled: true,
                    ..Default::default()
                },
                &ProviderConfigPatch::default(),
                &[],
            )
            .unwrap();
        providers.delete_instance(&host, "grok-2").unwrap();
        assert!(!grok_auth.has_key("grok-2"));
        assert!(providers.instance("grok-2").is_none());

        // 5. P1-5: Probe generation stays monotonic across delete + re-add.
        let gen_after_delete = providers
            .state
            .lock()
            .unwrap()
            .gens
            .get("codex-2")
            .copied()
            .unwrap_or(0);
        assert!(
            gen_after_delete > 0,
            "gens must stay monotonic after delete, got {gen_after_delete}"
        );
    }

    #[tokio::test]
    async fn delete_antigravity_clears_in_memory_account_cache_and_runtime_temp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions::new(path.clone(), 1, "secret".into(), "/".into());
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let agy_factory = crate::engine::acp::antigravity_factory(
            &path,
            Some(std::path::Path::new("/goat2-no/agy")),
        );
        let accounts = agy_factory
            .flavor()
            .antigravity_accounts()
            .expect("antigravity accounts");
        let mut factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        factories.insert(ANTIGRAVITY.into(), Arc::new(agy_factory));
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;

        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "antigravity-2".into(),
                    driver: ANTIGRAVITY.into(),
                    enabled: true,
                    ..Default::default()
                },
                &ProviderConfigPatch::default(),
                &[],
            )
            .unwrap();
        let home_dir = path.join("provider-homes").join("antigravity-2");
        let dirs = goat2_engine_acp::agents::antigravity_auth::instance_directories(
            &path,
            "antigravity-2",
        );
        std::fs::create_dir_all(&dirs.runtime_temp).unwrap();
        accounts.session_started_with_logout(
            &home_dir,
            &goat2_engine_acp::wire::SessionSetup::default(),
            false,
            Some("1.6.0"),
            true,
        );
        assert!(accounts.observed(&home_dir).is_some());

        providers.delete_instance(&host, "antigravity-2").unwrap();
        assert_eq!(
            accounts.observed(&home_dir),
            None,
            "in-memory AntigravityAccounts cache must be cleared on delete"
        );
        assert!(
            !dirs.runtime_temp.exists(),
            "runtime_temp dir must be removed on delete"
        );
    }

    #[tokio::test]
    async fn record_probe_usage_enforces_epoch_and_active_instance_and_minimax_flag_visibility() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions::new(path.clone(), 1, "secret".into(), "/".into());
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let mut factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        factories.insert(
            "codex".into(),
            Arc::new(FakeEngine::new(FakeScript::default())),
        );
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_acp_registry(RegistrySource::new(&path).unwrap());
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;

        // Add MiniMax preset with explicit readMiniMaxCodeQuota="true".
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "mcode-1".into(),
                    driver: ACP_REGISTRY.into(),
                    acp_agent_id: Some("minimax-code".into()),
                    enabled: true,
                    ..Default::default()
                },
                &ProviderConfigPatch(
                    [
                        (settings::SOURCE.to_owned(), Some("local".to_owned())),
                        (
                            settings::READ_MINIMAX_CODE_QUOTA.to_owned(),
                            Some("true".to_owned()),
                        ),
                    ]
                    .into(),
                ),
                &[],
            )
            .unwrap();
        let has_flag = |h: &Host| {
            h.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "mcode-1")
                .map(|e| {
                    e.config
                        .contains(&settings::READ_MINIMAX_CODE_QUOTA.to_owned())
                })
                .unwrap_or(false)
        };
        assert!(has_flag(&host), "true should expose readMiniMaxCodeQuota");

        // P1-4: Stale epoch is rejected; current epoch succeeds.
        let snap = |at: &str| goat2_contracts::ProviderUsageSnapshot {
            provider_instance_id: "mcode-1".into(),
            account_id: None,
            checked_at: at.into(),
            windows: vec![],
            status: None,
        };
        let ep = providers.usage_epoch("mcode-1");
        providers.record_probe_usage(&host, ep.wrapping_add(99), snap("2026-11-30T00:00:01Z"));
        assert!(providers.latest_usage("mcode-1").is_none());
        providers.record_probe_usage(&host, ep, snap("2026-11-30T00:00:02Z"));
        assert_eq!(
            providers.latest_usage("mcode-1").unwrap().checked_at,
            "2026-11-30T00:00:02Z"
        );

        // P1-3: Setting readMiniMaxCodeQuota="false" hides the flag on the wire and bumps epoch.
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "mcode-1".into(),
                    driver: ACP_REGISTRY.into(),
                    acp_agent_id: Some("minimax-code".into()),
                    enabled: true,
                    ..Default::default()
                },
                &ProviderConfigPatch(
                    [(
                        settings::READ_MINIMAX_CODE_QUOTA.to_owned(),
                        Some("false".to_owned()),
                    )]
                    .into(),
                ),
                &[],
            )
            .unwrap();
        assert!(
            !has_flag(&host),
            "false must NOT expose readMiniMaxCodeQuota on the wire"
        );
        // Old epoch captured before settings update is rejected.
        providers.record_probe_usage(&host, ep, snap("2026-11-30T00:00:03Z"));
        assert!(providers.latest_usage("mcode-1").is_none());

        // Deleted instance rejects probe usage even if an epoch matches.
        let ep_before_delete = providers.usage_epoch("mcode-1");
        providers.delete_instance(&host, "mcode-1").unwrap();
        providers.record_probe_usage(&host, ep_before_delete, snap("2026-11-30T00:00:04Z"));
        assert!(providers.latest_usage("mcode-1").is_none());
    }
}
