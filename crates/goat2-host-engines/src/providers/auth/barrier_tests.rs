use super::super::*;
use crate::engine::fake::{FakeEngine, FakeScript};
use goat2_contracts::{ProviderAuthMethod, ProviderAuthResponse, ProviderInstanceId};
use goat2_host_store::{LaneAStore, ThreadStore};
use std::sync::atomic::{AtomicUsize, Ordering};

struct StalledTransitionHost {
    providers: Arc<Providers>,
    store: Arc<dyn ThreadStore>,
    hold_entered: Arc<tokio::sync::Notify>,
    release_hold: Arc<tokio::sync::Notify>,
    hold_calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl ProvidersHost for StalledTransitionHost {
    fn track(&self, _task: &tokio::task::JoinHandle<()>) {}
    fn publish_refreshed(&self, _id: &goat2_contracts::ThreadId) -> bool {
        false
    }
    fn signin_links(&self) -> Vec<crate::SigninLink> {
        Vec::new()
    }
    fn store(&self) -> &Arc<dyn ThreadStore> {
        &self.store
    }
    fn providers(&self) -> &Providers {
        &self.providers
    }
    fn sandbox_gate_reason(&self) -> Option<String> {
        None
    }
    fn plan_mode_enabled(&self) -> bool {
        false
    }
    async fn host_skills(
        &self,
        _driver: &str,
        _cwd: Option<&str>,
    ) -> Vec<goat2_contracts::ServerProviderSkill> {
        Vec::new()
    }
    async fn auth_transition_sessions(
        &self,
        _instance_id: &str,
        mode: crate::AuthStopMode,
    ) -> crate::AuthSessionStopReport {
        if mode == crate::AuthStopMode::Hold {
            self.hold_calls.fetch_add(1, Ordering::SeqCst);
            self.hold_entered.notify_one();
            self.release_hold.notified().await;
        }
        crate::AuthSessionStopReport::default()
    }
    fn clone_host(&self) -> Arc<dyn ProvidersHost> {
        Arc::new(Self {
            providers: Arc::clone(&self.providers),
            store: Arc::clone(&self.store),
            hold_entered: Arc::clone(&self.hold_entered),
            release_hold: Arc::clone(&self.release_hold),
            hold_calls: Arc::clone(&self.hold_calls),
        })
    }
}

#[tokio::test]
async fn concurrent_auth_responses_wait_for_in_progress_barrier_acquisition() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let method: ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "oauth-personal", "name": "Log in with Google", "description": null, "type": "agent"
    }))
    .unwrap();
    let waiting = ProviderAuthState {
        instance_id: ProviderInstanceId::new("antigravity"),
        phase: ProviderAuthPhase::Waiting,
        flow_id: Some("flow-1".into()),
        authorization_url: None,
        expires_at: None,
        message: None,
        methods: Some(vec![method.clone()]),
        interaction: None,
        credential_owner: None,
        loopback_relay: None,
        failure: None,
    };
    fake.set_provider_setup(Some((vec![method.clone()], waiting)), None);
    let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
    factories.insert(
        crate::engine::acp::ANTIGRAVITY.to_owned(),
        Arc::new(fake.clone()),
    );
    let providers = Arc::new(Providers::open(dir.path(), factories));
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let hold_entered = Arc::new(tokio::sync::Notify::new());
    let release_hold = Arc::new(tokio::sync::Notify::new());
    let hold_calls = Arc::new(AtomicUsize::new(0));
    let host = Arc::new(StalledTransitionHost {
        providers: Arc::clone(&providers),
        store: Arc::new(store),
        hold_entered: Arc::clone(&hold_entered),
        release_hold: Arc::clone(&release_hold),
        hold_calls: Arc::clone(&hold_calls),
    });

    providers
        .auth_start(&*host, "antigravity", Some("oauth-personal".into()))
        .await
        .unwrap();

    let resp = || ProviderAuthResponse::Credentials {
        values: [("code".to_owned(), "oauth-code-1".to_owned())].into(),
    };
    let h1 = Arc::clone(&host);
    let p1 = Arc::clone(&providers);
    let t1 = tokio::spawn(async move {
        p1.auth_respond(&*h1, "antigravity", "flow-1", "int-1", resp())
            .await
    });
    // Wait until first response is stalled inside `auth_transition_sessions(Hold)`.
    hold_entered.notified().await;

    let h2 = Arc::clone(&host);
    let p2 = Arc::clone(&providers);
    let t2 = tokio::spawn(async move {
        p2.auth_respond(&*h2, "antigravity", "flow-1", "int-1", resp())
            .await
    });
    // Second response must NOT bypass the in-progress barrier acquisition to call the driver.
    // discipline-allow: test-fixed-sleep negative quiet window confirming second response does not bypass stalled Hold barrier
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(fake.auth_responses().len(), 0);
    assert_eq!(hold_calls.load(Ordering::SeqCst), 1);

    // Once the stalled stop finishes, both responses complete without duplicating Hold.
    release_hold.notify_one();
    t1.await.unwrap().unwrap();
    t2.await.unwrap().unwrap();
    assert_eq!(hold_calls.load(Ordering::SeqCst), 1);
    assert_eq!(fake.auth_responses().len(), 2);

    // Cleanup barrier on flow cancel.
    providers
        .auth_cancel(&*host, "antigravity", "flow-1")
        .await
        .unwrap();
    assert!(!providers.is_auth_transition_active("antigravity"));
}

#[tokio::test]
async fn duplicate_rejected_auth_response_does_not_release_verifying_barrier() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let method: ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "oauth-personal", "name": "Log in with Google", "description": null, "type": "agent"
    }))
    .unwrap();
    let waiting = ProviderAuthState {
        instance_id: ProviderInstanceId::new("antigravity"),
        phase: ProviderAuthPhase::Waiting,
        flow_id: Some("flow-1".into()),
        authorization_url: None,
        expires_at: None,
        message: None,
        methods: Some(vec![method.clone()]),
        interaction: None,
        credential_owner: None,
        loopback_relay: None,
        failure: None,
    };
    fake.set_provider_setup(Some((vec![method.clone()], waiting)), None);
    let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
    factories.insert(
        crate::engine::acp::ANTIGRAVITY.to_owned(),
        Arc::new(fake.clone()),
    );
    let providers = Arc::new(Providers::open(dir.path(), factories));
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Arc::new(StalledTransitionHost {
        providers: Arc::clone(&providers),
        store: Arc::new(store),
        hold_entered: Arc::new(tokio::sync::Notify::new()),
        release_hold: Arc::new(tokio::sync::Notify::new()),
        hold_calls: Arc::new(AtomicUsize::new(0)),
    });
    // Pre-notify release_hold so the first Hold does not stall.
    host.release_hold.notify_one();
    providers
        .auth_start(&*host, "antigravity", Some("oauth-personal".into()))
        .await
        .unwrap();

    let resp = || ProviderAuthResponse::Credentials {
        values: [("code".to_owned(), "oauth-code-1".to_owned())].into(),
    };
    // First response succeeds and enters Verifying, owning the flow barrier.
    let verifying = providers
        .auth_respond(&*host, "antigravity", "flow-1", "int-1", resp())
        .await
        .unwrap();
    assert_eq!(verifying.phase, ProviderAuthPhase::Verifying);
    assert!(providers.is_auth_transition_active("antigravity"));

    // Duplicate response gets rejected by the driver while verification is still in flight;
    // the barrier MUST stay active.
    fake.set_provider_setup(None, None);
    let dup_err = providers
        .auth_respond(&*host, "antigravity", "flow-1", "int-1", resp())
        .await;
    assert!(dup_err.is_err());
    assert!(providers.is_auth_transition_active("antigravity"));

    // Restore provider setup for cancel cleanup, then cancel releases the barrier cleanly.
    fake.set_provider_setup(
        Some((
            vec![method],
            ProviderAuthState {
                instance_id: ProviderInstanceId::new("antigravity"),
                phase: ProviderAuthPhase::Cancelled,
                flow_id: Some("flow-1".into()),
                authorization_url: None,
                expires_at: None,
                message: None,
                methods: None,
                interaction: None,
                credential_owner: None,
                loopback_relay: None,
                failure: None,
            },
        )),
        None,
    );
    providers
        .auth_cancel(&*host, "antigravity", "flow-1")
        .await
        .unwrap();
    assert!(!providers.is_auth_transition_active("antigravity"));
}

#[tokio::test]
async fn timed_out_external_recycle_holds_admission_and_retries_on_identical_probe() {
    struct TimeoutOnceHost {
        providers: Arc<Providers>,
        store: Arc<dyn ThreadStore>,
        fail_holds: Arc<AtomicUsize>,
        release_calls: Arc<AtomicUsize>,
        released: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl ProvidersHost for TimeoutOnceHost {
        fn track(&self, _task: &tokio::task::JoinHandle<()>) {}
        fn publish_refreshed(&self, _id: &goat2_contracts::ThreadId) -> bool {
            false
        }
        fn signin_links(&self) -> Vec<crate::SigninLink> {
            Vec::new()
        }
        fn store(&self) -> &Arc<dyn ThreadStore> {
            &self.store
        }
        fn providers(&self) -> &Providers {
            &self.providers
        }
        fn sandbox_gate_reason(&self) -> Option<String> {
            None
        }
        fn plan_mode_enabled(&self) -> bool {
            false
        }
        async fn host_skills(
            &self,
            _driver: &str,
            _cwd: Option<&str>,
        ) -> Vec<goat2_contracts::ServerProviderSkill> {
            Vec::new()
        }
        async fn auth_transition_sessions(
            &self,
            _instance_id: &str,
            mode: crate::AuthStopMode,
        ) -> crate::AuthSessionStopReport {
            match mode {
                crate::AuthStopMode::Hold => {
                    if self.fail_holds.load(Ordering::SeqCst) > 0 {
                        self.fail_holds.fetch_sub(1, Ordering::SeqCst);
                        crate::AuthSessionStopReport {
                            stopped: 0,
                            timed_out: 1,
                        }
                    } else {
                        crate::AuthSessionStopReport {
                            stopped: 1,
                            timed_out: 0,
                        }
                    }
                }
                crate::AuthStopMode::Release => {
                    self.release_calls.fetch_add(1, Ordering::SeqCst);
                    self.released.notify_waiters();
                    crate::AuthSessionStopReport::default()
                }
                crate::AuthStopMode::Recycle => crate::AuthSessionStopReport::default(),
            }
        }
        fn clone_host(&self) -> Arc<dyn ProvidersHost> {
            Arc::new(Self {
                providers: Arc::clone(&self.providers),
                store: Arc::clone(&self.store),
                fail_holds: Arc::clone(&self.fail_holds),
                release_calls: Arc::clone(&self.release_calls),
                released: Arc::clone(&self.released),
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
    factories.insert(
        crate::engine::acp::ANTIGRAVITY.to_owned(),
        Arc::new(fake.clone()),
    );
    let providers = Arc::new(Providers::open(dir.path(), factories));
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fail_holds = Arc::new(AtomicUsize::new(2));
    let release_calls = Arc::new(AtomicUsize::new(0));
    let released = Arc::new(tokio::sync::Notify::new());
    let host = Arc::new(TimeoutOnceHost {
        providers: Arc::clone(&providers),
        store: Arc::new(store),
        fail_holds: Arc::clone(&fail_holds),
        release_calls: Arc::clone(&release_calls),
        released: Arc::clone(&released),
    });

    let make_probe = |email: &str| ProviderProbeResult {
        status: ServerProviderState::Ready,
        checked_at: "2026-12-11T00:00:00Z".into(),
        installed: true,
        cli: Some(goat2_contracts::ServerProviderCli::Present),
        version: Some("1.5.28".into()),
        installed_version: None,
        binary_path: None,
        auth: ServerProviderAuth {
            status: ServerProviderAuthStatus::Authenticated,
            email: Some(email.into()),
            ..unknown_auth()
        },
        message: None,
        models: Vec::new(),
        provider_sources: None,
        slash_commands: None,
        skills: None,
        catalog_freshness: None,
        catalog_fetched_at: None,
    };
    fake.set_probe(Ok(make_probe("a@example.com")));
    providers
        .refresh(&*host, Some("antigravity"))
        .await
        .unwrap();
    assert!(!providers.is_auth_transition_active("antigravity"));

    // External account switch where both initial attempts time out: pending flag keeps
    // admission blocked and no Release is sent yet.
    fake.set_probe(Ok(make_probe("b@example.com")));
    providers
        .refresh(&*host, Some("antigravity"))
        .await
        .unwrap();
    // discipline-allow: test-fixed-sleep negative quiet window confirming timed-out recycle keeps admission blocked without Release
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(providers.is_auth_transition_active("antigravity"));
    assert_eq!(release_calls.load(Ordering::SeqCst), 0);

    // Next probe sees the SAME account ("b@example.com"), yet retries because
    // `pending_session_recycle` is still set; now stop succeeds and admission releases!
    let released_wait = released.notified();
    providers
        .refresh(&*host, Some("antigravity"))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), released_wait)
        .await
        .unwrap();
    assert!(!providers.is_auth_transition_active("antigravity"));
    assert_eq!(release_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn store_sign_in_environment_refuses_to_overwrite_user_configured_env_and_recovers_wal() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
    factories.insert("claudeAgent".to_owned(), Arc::new(fake));
    let providers = Arc::new(Providers::open(dir.path(), factories.clone()));
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Arc::new(StalledTransitionHost {
        providers: Arc::clone(&providers),
        store: Arc::new(store),
        hold_entered: Arc::new(tokio::sync::Notify::new()),
        release_hold: Arc::new(tokio::sync::Notify::new()),
        hold_calls: Arc::new(AtomicUsize::new(0)),
    });

    // User configures ANTHROPIC_API_KEY manually in provider settings (not via sign-in).
    let inst = providers.instance("claudeAgent").unwrap();
    providers
        .set_instance(
            &*host,
            inst,
            &goat2_contracts::ProviderConfigPatch::default(),
            &[goat2_contracts::ProviderEnvironmentPatch {
                name: "ANTHROPIC_API_KEY".into(),
                value: Some("sk-ant-user-owned-key".into()),
                sensitive: Some(true),
            }],
        )
        .unwrap();

    // Sign-in must REFUSE to overwrite the user-configured env var (P1-4).
    let err = providers
        .store_sign_in_environment(
            &*host,
            "claudeAgent",
            BTreeMap::from([("ANTHROPIC_API_KEY".into(), "sk-ant-signin-key".into())]),
        )
        .unwrap_err();
    assert!(
        err.contains("already configured"),
        "expected user-env collision error, got: {err}"
    );

    // Saving a managed CLAUDE_CODE_OAUTH_TOKEN succeeds and leaves no WAL behind.
    providers
        .store_sign_in_environment(
            &*host,
            "claudeAgent",
            BTreeMap::from([(
                "CLAUDE_CODE_OAUTH_TOKEN".into(),
                "oat-managed-123456".into(),
            )]),
        )
        .unwrap();
    assert!(!dir.path().join(SECRETS_WAL_FILE).exists());

    // Simulate crash between writing secrets and writing provider-instances.json:
    // WAL carries the pre-commit instances SHA and a different expected SHA, so
    // Providers::open MUST restore previous secrets!
    let current_instances_sha = sha256_hex(&std::fs::read(dir.path().join(FILE)).unwrap());
    let prev_secrets: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::from([(
        "claudeAgent".to_owned(),
        BTreeMap::from([("ANTHROPIC_API_KEY".into(), "sk-ant-user-owned-key".into())]),
    )]);
    let wal = SecretsWal {
        previous_providers_sha256: Some(current_instances_sha),
        expected_providers_sha256:
            "0000000000000000000000000000000000000000000000000000000000000000".into(),
        previous_secrets: prev_secrets.clone(),
        previous_secrets_existed: true,
    };
    settings::save_private(&dir.path().join(SECRETS_WAL_FILE), &wal).unwrap();
    let reopened = Providers::open(dir.path(), factories.clone());
    assert!(
        !dir.path().join(SECRETS_WAL_FILE).exists(),
        "WAL must be removed after rollback recovery"
    );
    let recovered_secrets = reopened.state.lock().unwrap().secrets.clone();
    assert_eq!(recovered_secrets, prev_secrets);

    // Diverged WAL (current providers.json hash matches NEITHER previous nor expected) MUST
    // fail closed without rolling secrets backward!
    let secrets_before_diverged = std::fs::read(dir.path().join(SECRETS_FILE)).unwrap();
    let diverged_wal = SecretsWal {
        previous_providers_sha256: Some(
            "1111111111111111111111111111111111111111111111111111111111111111".into(),
        ),
        expected_providers_sha256:
            "2222222222222222222222222222222222222222222222222222222222222222".into(),
        previous_secrets: BTreeMap::new(),
        previous_secrets_existed: true,
    };
    settings::save_private(&dir.path().join(SECRETS_WAL_FILE), &diverged_wal).unwrap();
    let diverged = Providers::open(dir.path(), factories.clone());
    assert!(diverged.state.lock().unwrap().secrets_recovery_blocked);
    assert_eq!(
        std::fs::read(dir.path().join(SECRETS_FILE)).unwrap(),
        secrets_before_diverged,
        "diverged WAL must not roll provider-secrets.json backward"
    );

    // Simulate corrupt WAL: Providers::open must fail closed and block EVERY writer
    // (sign-in store, set_instance, patch_existing_instance, remove_instance) while leaving
    // provider-secrets.json byte-identical!
    std::fs::write(dir.path().join(SECRETS_WAL_FILE), b"{not valid json").unwrap();
    let blocked = Providers::open(dir.path(), factories);
    assert!(blocked.state.lock().unwrap().secrets_recovery_blocked);
    let secrets_before_blocked = std::fs::read(dir.path().join(SECRETS_FILE)).unwrap();
    let write_err = blocked
        .store_sign_in_environment(
            &*host,
            "claudeAgent",
            BTreeMap::from([("CLAUDE_CODE_OAUTH_TOKEN".into(), "oat-after-corrupt".into())]),
        )
        .unwrap_err();
    assert!(write_err.contains("needs recovery"), "{write_err}");

    let set_err = blocked
        .set_instance(
            &*host,
            ProviderInstance {
                instance_id: "claudeAgent".into(),
                driver: "claudeAgent".into(),
                acp_agent_id: None,
                display_name: None,
                enabled: true,
                auto_enabled: None,
                own_data_home: false,
                config: BTreeMap::new(),
                secret_config: Vec::new(),
                environment: vec!["OTHER_ENV".into()],
                sign_in_environment: Vec::new(),
            },
            &goat2_contracts::ProviderConfigPatch::default(),
            &[goat2_contracts::ProviderEnvironmentPatch {
                name: "OTHER_ENV".into(),
                value: Some("123456".into()),
                sensitive: None,
            }],
        )
        .unwrap_err();
    assert!(
        format!("{set_err:?}").contains("needs recovery"),
        "{set_err:?}"
    );
    let patch_err = blocked
        .patch_existing_instance(&*host, "claudeAgent", Some(false), None)
        .unwrap_err();
    assert!(
        format!("{patch_err:?}").contains("needs recovery"),
        "{patch_err:?}"
    );
    let remove_err = blocked.delete_instance(&*host, "claudeAgent").unwrap_err();
    assert!(
        format!("{remove_err:?}").contains("needs recovery"),
        "{remove_err:?}"
    );
    assert_eq!(
        std::fs::read(dir.path().join(SECRETS_FILE)).unwrap(),
        secrets_before_blocked,
        "blocked writers must leave provider-secrets.json byte-identical"
    );
}

#[tokio::test]
async fn auth_complete_enforces_antigravity_session_barrier_and_rejects_duplicate() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let method: ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "oauth-personal", "name": "Log in with Google", "description": null, "type": "agent"
    }))
    .unwrap();
    let waiting = ProviderAuthState {
        instance_id: ProviderInstanceId::new("antigravity"),
        phase: ProviderAuthPhase::Waiting,
        flow_id: Some("flow-cb-1".into()),
        authorization_url: None,
        expires_at: None,
        message: None,
        methods: Some(vec![method.clone()]),
        interaction: None,
        credential_owner: None,
        loopback_relay: None,
        failure: None,
    };
    fake.set_provider_setup(Some((vec![method], waiting)), None);
    let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
    factories.insert(
        crate::engine::acp::ANTIGRAVITY.to_owned(),
        Arc::new(fake.clone()),
    );
    let providers = Arc::new(Providers::open(dir.path(), factories));
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let hold_calls = Arc::new(AtomicUsize::new(0));
    let host = Arc::new(StalledTransitionHost {
        providers: Arc::clone(&providers),
        store: Arc::new(store),
        hold_entered: Arc::new(tokio::sync::Notify::new()),
        release_hold: Arc::new(tokio::sync::Notify::new()),
        hold_calls: Arc::clone(&hold_calls),
    });
    host.release_hold.notify_one();

    let (_, created) = providers
        .auth_start(&*host, "antigravity", Some("oauth-personal".into()))
        .await
        .unwrap();
    assert!(created);

    // First auth_complete acquires the Antigravity barrier and transitions to Verifying.
    let res = providers
        .auth_complete(
            &*host,
            "antigravity",
            "flow-cb-1",
            "http://localhost:1455/callback?code=c1&state=s1",
        )
        .await
        .unwrap();
    assert_eq!(res.phase, ProviderAuthPhase::Verifying);
    assert_eq!(hold_calls.load(Ordering::SeqCst), 1);
    assert!(providers.is_auth_transition_active("antigravity"));

    // Second auth_complete on the same flow while Verifying is rejected without hitting driver.
    let dup = providers
        .auth_complete(
            &*host,
            "antigravity",
            "flow-cb-1",
            "http://localhost:1455/callback?code=c2&state=s1",
        )
        .await;
    assert!(dup.is_err());
    assert_eq!(fake.auth_completions().len(), 1);
    assert!(providers.is_auth_transition_active("antigravity"));

    // Cancel releases the barrier cleanly.
    providers
        .auth_cancel(&*host, "antigravity", "flow-cb-1")
        .await
        .unwrap();
    assert!(!providers.is_auth_transition_active("antigravity"));
}
