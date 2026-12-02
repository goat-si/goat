use super::{UsageProducer, settings};

mod usage_tests {
    use std::sync::Arc;

    use crate::api::WsHost;
    use std::time::{Duration, Instant};

    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use goat2_contracts::ids::ProviderInstanceId;
    use goat2_contracts::{ProviderAuthPhase, ProviderAuthState, ProviderUsageSnapshot};

    fn snapshot(at: &str) -> ProviderUsageSnapshot {
        serde_json::from_value(serde_json::json!({
            "providerInstanceId": "codex",
            "accountId": "acct-secret",
            "checkedAt": at,
            "windows": [],
        }))
        .unwrap()
    }

    /// C5-17: only the producing session's end marks usage stale, the wire carries the status,
    /// and a driver-sent stale reaches the wire as absent.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn usage_is_stale_only_after_its_own_session_ended() {
        use goat2_contracts::ProviderUsageStatus;
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;
        let codex = ProviderInstanceId::new("codex".to_owned());
        let wire_status = |host: &Host| {
            let list = serde_json::to_value(host.current_providers().unwrap()).unwrap();
            list.as_array()
                .unwrap()
                .iter()
                .find(|e| e["instanceId"] == "codex")
                .unwrap()["usage"]
                .get("status")
                .cloned()
        };
        let one = super::UsageProducer::new("thread_a".into(), 1);
        let mut driver_stale = snapshot("2026-11-30T00:00:01Z");
        driver_stale.status = Some(ProviderUsageStatus::Stale);
        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            one.clone(),
            driver_stale,
        );
        assert_eq!(
            wire_status(&host),
            None,
            "a driver-sent stale is absent on the wire"
        );
        // Another session (or this thread's next process) ending changes nothing.
        providers.usage_session_ended(&host, &super::UsageProducer::new("thread_a".into(), 2));
        providers.usage_session_ended(&host, &super::UsageProducer::new("thread_b".into(), 1));
        assert_eq!(wire_status(&host), None);
        providers.usage_session_ended(&host, &one);
        assert_eq!(wire_status(&host), Some(serde_json::json!("stale")));
        // A newer report from another session replaces it.
        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_b".into(), 1),
            snapshot("2026-11-30T00:00:02Z"),
        );
        assert_eq!(wire_status(&host), None);
        let wire = serde_json::to_string(&host.current_providers().unwrap()).unwrap();
        assert!(!wire.contains("acct-secret"), "no account id on the wire");
    }

    /// The providers list carries the instance's latest rate limits without the account id, and
    /// drops them when the account may have changed: a sign-in environment write or removal, a
    /// finished sign-in, a sign-out (lane E read of 9514279a23d, P2).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn usage_shows_on_the_list_and_goes_when_the_account_may_change() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;
        let codex = ProviderInstanceId::new("codex".to_owned());
        let shown = |host: &Host| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "codex")
                .unwrap()
                .usage
        };
        assert_eq!(shown(&host), None, "absent until an engine reports");

        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_t".into(), 1),
            snapshot("2026-11-30T00:00:01Z"),
        );
        let usage = shown(&host).expect("on the list");
        assert_eq!(usage.checked_at, "2026-11-30T00:00:01Z");
        let wire = serde_json::to_string(&host.current_providers().unwrap()).unwrap();
        assert!(!wire.contains("acct-secret"), "no account id on the wire");

        providers
            .store_sign_in_environment(
                &host,
                "codex",
                [("OPENAI_API_KEY".to_owned(), "sk-test".to_owned())].into(),
            )
            .unwrap();
        assert_eq!(shown(&host), None, "a sign-in environment write");

        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_t".into(), 1),
            snapshot("2026-11-30T00:00:02Z"),
        );
        assert!(shown(&host).is_some());
        providers
            .forget_sign_in_environment(&host, "codex")
            .unwrap();
        assert_eq!(shown(&host), None, "a sign-in environment removal");

        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_t".into(), 1),
            snapshot("2026-11-30T00:00:03Z"),
        );
        assert!(shown(&host).is_some());
        let signed_in: ProviderAuthState = serde_json::from_value(serde_json::json!({
            "instanceId": "codex",
            "phase": "succeeded",
            "flowId": null,
            "authorizationUrl": null,
            "expiresAt": null,
            "message": null,
        }))
        .unwrap();
        assert_eq!(signed_in.phase, ProviderAuthPhase::Succeeded);
        providers.record_auth(&host, "codex", signed_in).unwrap();
        assert_eq!(shown(&host), None, "a finished sign-in");

        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_t".into(), 1),
            snapshot("2026-11-30T00:00:04Z"),
        );
        assert!(shown(&host).is_some());
        // Sign-out: the row is cleared and published before the agent answers, and stays
        // cleared when the agent's own sign-out fails.
        let hold = fake.hold_logout();
        let logging_out = {
            let host = host.clone();
            tokio::spawn(async move { host.inner.providers.auth_logout(&host, "codex").await })
        };
        let start = Instant::now();
        while fake.logouts() == 0 {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "logout never reached the agent"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(shown(&host), None, "cleared before the agent answers");
        hold.release();
        assert!(
            logging_out.await.unwrap().is_err(),
            "the agent's failure is the answer"
        );
        assert_eq!(shown(&host), None, "still cleared after a failed sign-out");
    }

    /// A session started before the account could change keeps reporting the old account's
    /// limits: those are dropped; a session started after is taken (review r1 P2).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_older_than_the_account_change_is_ignored() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;
        let codex = ProviderInstanceId::new("codex".to_owned());
        let shown = |host: &Host| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "codex")
                .unwrap()
                .usage
        };
        for change in [
            "environment",
            "sign-in",
            "sign-out",
            "sign-in environment removed",
            "home",
        ] {
            // A session started just before this change (each change judged on its own).
            let old_session = providers.usage_epoch("codex");
            match change {
                "environment" => providers
                    .store_sign_in_environment(
                        &host,
                        "codex",
                        [("OPENAI_API_KEY".to_owned(), "sk-test".to_owned())].into(),
                    )
                    .unwrap(),
                "sign-in" => {
                    let done: ProviderAuthState = serde_json::from_value(serde_json::json!({
                        "instanceId": "codex", "phase": "succeeded", "flowId": null,
                        "authorizationUrl": null, "expiresAt": null, "message": null,
                    }))
                    .unwrap();
                    providers.record_auth(&host, "codex", done).unwrap();
                }
                "sign-out" => {
                    let _ = providers.auth_logout(&host, "codex").await;
                }
                "sign-in environment removed" => {
                    providers
                        .forget_sign_in_environment(&host, "codex")
                        .unwrap();
                }
                _ => {
                    // A home folder change through the settings writer (set_instance).
                    let home = path.join("another-codex-home");
                    std::fs::create_dir_all(&home).unwrap();
                    let current = providers
                        .state
                        .lock()
                        .unwrap()
                        .instances
                        .iter()
                        .find(|i| i.instance_id == "codex")
                        .cloned()
                        .unwrap();
                    let patch = goat2_contracts::ProviderConfigPatch(
                        [(
                            super::settings::HOME_PATH.to_owned(),
                            Some(home.to_string_lossy().into_owned()),
                        )]
                        .into(),
                    );
                    providers.set_instance(&host, current, &patch, &[]).unwrap();
                }
            }
            providers.record_usage(
                &host,
                Some(&codex),
                old_session,
                super::UsageProducer::new("thread_t".into(), 1),
                snapshot("2026-11-30T00:00:09Z"),
            );
            assert_eq!(
                shown(&host),
                None,
                "{change}: a session from before it is ignored"
            );
        }
        let new_session = providers.usage_epoch("codex");
        providers.record_usage(
            &host,
            Some(&codex),
            new_session,
            super::UsageProducer::new("thread_t".into(), 1),
            snapshot("2026-11-30T00:00:10Z"),
        );
        assert_eq!(
            shown(&host).map(|u| u.checked_at),
            Some("2026-11-30T00:00:10Z".to_owned()),
            "a session started after it is taken"
        );
    }
}
