use std::collections::BTreeMap;

use super::{ProviderInstance, ProviderRefusal, Providers, UsageProducer, settings};
use crate::engine::{EngineError, EngineFactory, ProbeOptions, ProviderTarget};

mod probe_full_usage_tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use async_trait::async_trait;
    use goat2_contracts::{
        ProviderCapabilities, ProviderInstanceId, ProviderProbeResult, ProviderUsageSnapshot,
        ProviderUsageWindow, UsageWindowKind,
    };
    use tokio::sync::Notify;

    use super::*;
    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::{EngineHandle, ProbeOutcome, ProbeUsageUpdate, SessionSpec};

    struct ScriptedUsageFactory {
        next_usage: Mutex<ProbeUsageUpdate>,
        hold: Mutex<Option<(Arc<Notify>, Arc<Notify>)>>,
    }

    impl ScriptedUsageFactory {
        fn new(initial: ProbeUsageUpdate) -> Self {
            Self {
                next_usage: Mutex::new(initial),
                hold: Mutex::new(None),
            }
        }

        fn set_usage(&self, update: ProbeUsageUpdate) {
            *self.next_usage.lock().unwrap() = update;
        }

        fn arm_hold(&self) -> (Arc<Notify>, Arc<Notify>) {
            let entered = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());
            *self.hold.lock().unwrap() = Some((Arc::clone(&entered), Arc::clone(&release)));
            (entered, release)
        }
    }

    #[async_trait]
    impl EngineFactory for ScriptedUsageFactory {
        async fn start(&self, _spec: SessionSpec) -> Result<EngineHandle, EngineError> {
            Err(EngineError::Unavailable("test".into()))
        }

        fn capabilities(&self) -> ProviderCapabilities {
            crate::engine::codex::codex_capabilities()
        }

        async fn probe_instance_full(
            &self,
            _target: &ProviderTarget,
            _options: &ProbeOptions,
        ) -> Result<ProbeOutcome, EngineError> {
            let gate = self.hold.lock().unwrap().take();
            if let Some((entered, release)) = gate {
                entered.notify_one();
                release.notified().await;
            }
            let usage = self.next_usage.lock().unwrap().clone();
            let probe: ProviderProbeResult = serde_json::from_value(serde_json::json!({
                "installed": true,
                "version": "1.0.0",
                "status": "ready",
                "auth": { "status": "authenticated" },
                "models": [],
                "checkedAt": "2026-11-30T00:00:00Z"
            }))
            .unwrap();
            Ok(ProbeOutcome { probe, usage })
        }
    }

    fn usage_snap(at: &str, percent: f64) -> ProviderUsageSnapshot {
        ProviderUsageSnapshot {
            // Intentionally wrong id to prove probe_targets normalizes it to instance_id.
            provider_instance_id: ProviderInstanceId::new("wrong-id"),
            account_id: Some("secret-account-id".into()),
            checked_at: at.into(),
            windows: vec![ProviderUsageWindow {
                id: "five_hour".into(),
                kind: UsageWindowKind::Session,
                label: "Session".into(),
                model_ids: None,
                used_percent: percent,
                resets_at: None,
                window_duration_mins: Some(300),
                exhausted: None,
                observed_at: None,
            }],
            status: None,
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn probe_instance_full_applies_snapshot_unchanged_clear_and_epoch_guard() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let factory = Arc::new(ScriptedUsageFactory::new(ProbeUsageUpdate::Snapshot(
            usage_snap("2026-11-30T01:00:00Z", 42.0),
        )));
        let host = Host::open(opts, Arc::new(store), factory.clone(), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;
        let wire_usage = |host: &Host| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "codex")
                .unwrap()
                .usage
        };

        // 1. Snapshot records usage, normalizes provider_instance_id, and strips account_id on wire.
        let u1 = wire_usage(&host).expect("initial probe usage recorded");
        assert_eq!(u1.provider_instance_id.as_str(), "codex");
        assert_eq!(u1.checked_at, "2026-11-30T01:00:00Z");
        assert_eq!(u1.windows[0].used_percent, 42.0);
        let raw_wire = serde_json::to_string(&host.current_providers().unwrap()).unwrap();
        assert!(!raw_wire.contains("secret-account-id"));

        // 2. Unchanged preserves existing usage.
        factory.set_usage(ProbeUsageUpdate::Unchanged);
        providers.refresh(&host, Some("codex")).await.unwrap();
        let u2 = wire_usage(&host).expect("unchanged preserves usage");
        assert_eq!(u2.checked_at, "2026-11-30T01:00:00Z");

        // 2b. Transient Unavailable probe does NOT wipe previously good usage (P1-1).
        factory.set_usage(ProbeUsageUpdate::Snapshot(ProviderUsageSnapshot {
            provider_instance_id: ProviderInstanceId::new("codex"),
            account_id: None,
            checked_at: "2026-11-30T01:05:00Z".into(),
            windows: Vec::new(),
            status: Some(goat2_contracts::ProviderUsageStatus::Unavailable),
        }));
        providers.refresh(&host, Some("codex")).await.unwrap();
        let u2b = wire_usage(&host).expect("unavailable probe must keep existing good usage");
        assert_eq!(u2b.checked_at, "2026-11-30T01:00:00Z");
        assert_eq!(u2b.status, None);
        assert_eq!(u2b.windows[0].used_percent, 42.0);

        // 2c. Older probe checked_at does NOT overwrite fresher live usage, while newer does (P1-1).
        let codex_id = ProviderInstanceId::new("codex");
        providers.record_usage(
            &host,
            Some(&codex_id),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_live".into(), 1),
            ProviderUsageSnapshot {
                provider_instance_id: codex_id.clone(),
                account_id: None,
                checked_at: "2026-11-30T01:30:00Z".into(),
                windows: usage_snap("2026-11-30T01:30:00Z", 67.0).windows,
                status: None,
            },
        );
        factory.set_usage(ProbeUsageUpdate::Snapshot(usage_snap(
            "2026-11-30T01:20:00Z",
            11.0,
        )));
        providers.refresh(&host, Some("codex")).await.unwrap();
        let u2c = wire_usage(&host).expect("older probe must keep fresher live usage");
        assert_eq!(u2c.checked_at, "2026-11-30T01:30:00Z");
        assert_eq!(u2c.windows[0].used_percent, 67.0);

        factory.set_usage(ProbeUsageUpdate::Snapshot(usage_snap(
            "2026-11-30T01:45:00Z",
            71.0,
        )));
        providers.refresh(&host, Some("codex")).await.unwrap();
        let u2d = wire_usage(&host).expect("newer probe replaces older usage");
        assert_eq!(u2d.checked_at, "2026-11-30T01:45:00Z");
        assert_eq!(u2d.windows[0].used_percent, 71.0);

        // 3. Clear removes existing usage.
        factory.set_usage(ProbeUsageUpdate::Clear);
        providers.refresh(&host, Some("codex")).await.unwrap();
        assert!(wire_usage(&host).is_none(), "clear drops recorded usage");

        // 4. Stale probe started before a settings/auth change has its Snapshot rejected by epoch.
        factory.set_usage(ProbeUsageUpdate::Snapshot(usage_snap(
            "2026-11-30T02:00:00Z",
            99.0,
        )));
        let (entered, release) = factory.arm_hold();
        let stale_host = host.clone();
        let stale_task = tokio::spawn(async move {
            stale_host
                .inner
                .providers
                .refresh(&stale_host, Some("codex"))
                .await
                .unwrap();
        });
        entered.notified().await;
        // Mutate instance sign-in env while probe is in flight (bumps usage_epoch + gens).
        providers
            .store_sign_in_environment(
                &host,
                "codex",
                [("OPENAI_API_KEY".to_owned(), "sk-test".to_owned())].into(),
            )
            .unwrap();
        release.notify_one();
        stale_task.await.unwrap();
        assert!(
            wire_usage(&host).is_none(),
            "stale probe snapshot after settings change must be rejected"
        );
    }

    #[test]
    fn target_of_injects_claude_auto_compact_window_env() {
        let dir = tempfile::tempdir().unwrap();
        let providers = Providers::open(dir.path(), BTreeMap::new());
        let instance = ProviderInstance {
            instance_id: "claudeAgent".into(),
            driver: "claudeAgent".into(),
            enabled: true,
            config: BTreeMap::from([(settings::AUTO_COMPACT_WINDOW.into(), "350000".into())]),
            ..Default::default()
        };
        let target = providers.target_of(&instance).unwrap();
        let launch = target
            .launch
            .expect("launch spec created for autoCompactWindow");
        assert_eq!(
            launch
                .env
                .get("CLAUDE_CODE_AUTO_COMPACT_WINDOW")
                .map(String::as_str),
            Some("350000")
        );

        // Non-claudeAgent driver does not receive CLAUDE_CODE_AUTO_COMPACT_WINDOW.
        let codex = ProviderInstance {
            instance_id: "codex".into(),
            driver: "codex".into(),
            enabled: true,
            config: BTreeMap::from([(settings::AUTO_COMPACT_WINDOW.into(), "350000".into())]),
            ..Default::default()
        };
        let codex_target = providers.target_of(&codex).unwrap();
        assert!(
            codex_target
                .launch
                .as_ref()
                .and_then(|l| l.env.get("CLAUDE_CODE_AUTO_COMPACT_WINDOW"))
                .is_none()
        );
    }

    /// Owner decision 2026-12-01: provider.list redacts stored secrets as substrings only from
    /// MIN_SECRET_CHARS on, so a save refuses a shorter secret before anything is written.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn short_provider_secrets_are_refused_before_anything_is_written() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        ));
        let mut factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        factories.insert("codex".into(), fake.clone());
        factories.insert("opencode".into(), fake.clone());
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let providers = &host.inner.providers;
        let secrets_path = path.join("provider-secrets.json");
        let opencode = || ProviderInstance {
            instance_id: "oc-short".into(),
            driver: "opencode".into(),
            enabled: true,
            ..Default::default()
        };
        let password = |value: &str| {
            goat2_contracts::ProviderConfigPatch(BTreeMap::from([(
                settings::SERVER_PASSWORD.to_owned(),
                Some(value.to_owned()),
            )]))
        };
        let variable = |value: &str, sensitive: bool| goat2_contracts::ProviderEnvironmentPatch {
            name: "OPENCODE_KEY".to_owned(),
            value: Some(value.to_owned()),
            sensitive: Some(sensitive),
        };
        let refused = |err: ProviderRefusal| match err {
            ProviderRefusal::Invalid(m) => {
                assert!(
                    m.contains("shorter than 6 characters can't be saved"),
                    "{m}"
                );
                assert!(
                    !m.contains("12345") && !m.contains("abcde"),
                    "value in message: {m}"
                );
            }
            other => panic!("expected invalid: {other:?}"),
        };

        // A 5-character password (6 before the store's trim), a 5-character sensitive variable,
        // and a 5-character variable omitting `sensitive` (defaults to secret) are all refused;
        // nothing is saved.
        refused(
            providers
                .set_instance(&host, opencode(), &password(" 12345 "), &[])
                .unwrap_err(),
        );
        refused(
            providers
                .set_instance(
                    &host,
                    opencode(),
                    &Default::default(),
                    &[variable("abcde", true)],
                )
                .unwrap_err(),
        );
        refused(
            providers
                .set_instance(
                    &host,
                    opencode(),
                    &Default::default(),
                    &[goat2_contracts::ProviderEnvironmentPatch {
                        name: "OPENCODE_KEY".to_owned(),
                        value: Some("abcde".to_owned()),
                        sensitive: None,
                    }],
                )
                .unwrap_err(),
        );
        assert!(providers.instance("oc-short").is_none());
        assert!(!secrets_path.exists(), "a refused save wrote secrets");

        // Six characters save, and a short non-sensitive variable is not a secret.
        providers
            .set_instance(
                &host,
                opencode(),
                &password("123456"),
                &[variable("abcdef", true)],
            )
            .unwrap();
        providers
            .set_instance(
                &host,
                opencode(),
                &Default::default(),
                &[variable("1", false)],
            )
            .unwrap();
        let saved = std::fs::read_to_string(&secrets_path).unwrap();
        assert!(saved.contains("123456"), "6-character password not saved");

        // A sign-in value is refused the same way and leaves the stored values as they were.
        let err = providers
            .store_sign_in_environment(
                &host,
                "oc-short",
                BTreeMap::from([("SIGN_IN_KEY".into(), "abcde".into())]),
            )
            .unwrap_err();
        assert!(
            err.contains("shorter than 6 characters can't be saved"),
            "{err}"
        );
        assert_eq!(std::fs::read_to_string(&secrets_path).unwrap(), saved);
        providers
            .store_sign_in_environment(
                &host,
                "oc-short",
                BTreeMap::from([("SIGN_IN_KEY".into(), "abcdef".into())]),
            )
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn opencode_server_password_stored_in_0600_secrets_and_never_in_instances_or_env() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        ));
        fake.set_probe(Ok(serde_json::from_value(serde_json::json!({
            "installed": true, "version": "2.1.0", "status": "ready",
            "auth": { "status": "authenticated" },
            "models": [], "checkedAt": "2026-11-30T00:00:00Z"
        }))
        .unwrap()));
        let mut factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        factories.insert("codex".into(), fake.clone());
        factories.insert("opencode".into(), fake.clone());
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        const PW: &str = "opencode-secret-pw-987654321";
        let providers = &host.inner.providers;
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "opencode".into(),
                    driver: "opencode".into(),
                    enabled: true,
                    ..Default::default()
                },
                &goat2_contracts::ProviderConfigPatch(BTreeMap::from([
                    (
                        settings::SERVER_URL.to_owned(),
                        Some("https://opencode.internal:4096".to_owned()),
                    ),
                    (settings::SERVER_PASSWORD.to_owned(), Some(PW.to_owned())),
                ])),
                &[goat2_contracts::ProviderEnvironmentPatch {
                    name: "CUSTOM_VAR".to_owned(),
                    value: Some("custom-val".to_owned()),
                    sensitive: Some(true),
                }],
            )
            .unwrap();

        // 1. Plaintext password MUST NOT appear in provider-instances.json or wire frames.
        let instances_raw = std::fs::read_to_string(path.join("provider-instances.json")).unwrap();
        assert!(
            !instances_raw.contains(PW),
            "serverPassword leaked to provider-instances.json: {instances_raw}"
        );
        let secrets_path = path.join("provider-secrets.json");
        let secrets_raw = std::fs::read_to_string(&secrets_path).unwrap();
        assert!(
            secrets_raw.contains(PW),
            "serverPassword missing from secrets"
        );
        assert!(secrets_raw.contains("__config__:serverPassword"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&secrets_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "provider-secrets.json must be 0600");
        }

        let wire = host.current_providers().unwrap();
        let wire_json = serde_json::to_string(&wire).unwrap();
        assert!(
            !wire_json.contains(PW),
            "serverPassword leaked onto providers wire: {wire_json}"
        );
        assert!(
            !wire_json.contains("__config__:"),
            "internal secret prefix leaked onto providers wire: {wire_json}"
        );
        let entry = wire
            .iter()
            .find(|e| e.instance_id.as_str() == "opencode")
            .unwrap();
        assert!(entry.config.contains(&settings::SERVER_URL.to_owned()));
        assert!(entry.config.contains(&settings::SERVER_PASSWORD.to_owned()));
        assert_eq!(entry.environment, vec!["CUSTOM_VAR".to_owned()]);

        // 2. target_of populates server_url & server_password and excludes __config__: from env.
        let inst = providers.instance("opencode").unwrap();
        let target = providers.target_of(&inst).unwrap();
        assert_eq!(
            target.server_url.as_deref(),
            Some("https://opencode.internal:4096")
        );
        assert_eq!(target.server_password.as_deref(), Some(PW));
        let launch_env = &target.launch.as_ref().unwrap().env;
        assert_eq!(
            launch_env.get("CUSTOM_VAR").map(String::as_str),
            Some("custom-val")
        );
        assert!(
            launch_env
                .keys()
                .all(|k| !k.starts_with(settings::SECRET_CONFIG_PREFIX) && k != "serverPassword"),
            "secret config leaked into child env: {launch_env:?}"
        );

        // 3. Updating serverUrl alone preserves stored serverPassword.
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "opencode".into(),
                    driver: "opencode".into(),
                    enabled: true,
                    ..Default::default()
                },
                &goat2_contracts::ProviderConfigPatch(BTreeMap::from([(
                    settings::SERVER_URL.to_owned(),
                    Some("http://127.0.0.1:4097".to_owned()),
                )])),
                &[],
            )
            .unwrap();
        let inst2 = providers.instance("opencode").unwrap();
        let target2 = providers.target_of(&inst2).unwrap();
        assert_eq!(target2.server_url.as_deref(), Some("http://127.0.0.1:4097"));
        assert_eq!(target2.server_password.as_deref(), Some(PW));

        // 4. Reload from disk restores both server_url and server_password.
        let mut reload_factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        reload_factories.insert("opencode".into(), fake.clone());
        let reloaded = Providers::open(&path, reload_factories);
        let reloaded_inst = reloaded.instance("opencode").unwrap();
        let reloaded_target = reloaded.target_of(&reloaded_inst).unwrap();
        assert_eq!(
            reloaded_target.server_url.as_deref(),
            Some("http://127.0.0.1:4097")
        );
        assert_eq!(reloaded_target.server_password.as_deref(), Some(PW));

        // 5. Clearing serverPassword removes it from secrets, wire config, and target_of.
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "opencode".into(),
                    driver: "opencode".into(),
                    enabled: true,
                    ..Default::default()
                },
                &goat2_contracts::ProviderConfigPatch(BTreeMap::from([(
                    settings::SERVER_PASSWORD.to_owned(),
                    None,
                )])),
                &[],
            )
            .unwrap();
        let secrets_after_clear = std::fs::read_to_string(&secrets_path).unwrap();
        assert!(!secrets_after_clear.contains(PW));
        assert!(!secrets_after_clear.contains("__config__:serverPassword"));
        let target3 = providers
            .target_of(&providers.instance("opencode").unwrap())
            .unwrap();
        assert_eq!(target3.server_password, None);
        assert_eq!(target3.server_url.as_deref(), Some("http://127.0.0.1:4097"));
        let entry_after = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|e| e.instance_id.as_str() == "opencode")
            .unwrap();
        assert!(
            !entry_after
                .config
                .contains(&settings::SERVER_PASSWORD.to_owned())
        );

        // 6. User-added OpenCode instance: delete_instance cleans up its stored serverPassword.
        const PW2: &str = "opencode-extra-secret-pw-55555";
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "opencode-2".into(),
                    driver: "opencode".into(),
                    enabled: true,
                    ..Default::default()
                },
                &goat2_contracts::ProviderConfigPatch(BTreeMap::from([
                    (
                        settings::SERVER_URL.to_owned(),
                        Some("http://127.0.0.1:4098".to_owned()),
                    ),
                    (settings::SERVER_PASSWORD.to_owned(), Some(PW2.to_owned())),
                ])),
                &[],
            )
            .unwrap();
        assert!(
            std::fs::read_to_string(&secrets_path)
                .unwrap()
                .contains(PW2)
        );
        providers.delete_instance(&host, "opencode-2").unwrap();
        assert!(
            !std::fs::read_to_string(&secrets_path)
                .unwrap()
                .contains(PW2)
        );
    }
}
