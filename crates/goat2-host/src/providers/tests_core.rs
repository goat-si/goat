use std::collections::BTreeMap;

use goat2_contracts::{ServerProviderEntry, ServerProviderState};

use super::{
    ACP_REGISTRY, DRIVER_CALL_DEADLINE, PROBE_DEADLINE, ProviderInstance, Providers, settings,
};

mod settings_writer_tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};

    use super::{ProviderInstance, ServerProviderState, settings};

    /// The save hook is process-wide: the tests that set it run one at a time.
    static HOOKED: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// A settings save parked in fsync (lane E follow-up of item 3): the providers state stays
    /// free, so a refresh answers on time with a list; the command answers only after the apply;
    /// and a probe started from the old settings during the save lands as stale after the apply.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_parked_settings_save_holds_up_nothing_else() {
        let _hooked = HOOKED.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            refresh_answer_within: Duration::from_millis(300),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_probe(Ok(serde_json::from_value(serde_json::json!({
            "installed": true, "version": "1.0.0", "status": "ready",
            "auth": { "status": "authenticated", "type": "chatgpt" },
            "models": [], "checkedAt": "2026-11-29T00:00:00Z"
        }))
        .unwrap()));
        let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let codex = |host: &Host| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "codex")
                .unwrap()
        };

        // Park saves under this data dir until released.
        let (entered_tx, entered) = std::sync::mpsc::channel::<()>();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (entered_tx, released) = (Mutex::new(entered_tx), Mutex::new(released));
        let ours = path.clone();
        settings::save_hook::set(Some(Arc::new(move |saving: &std::path::Path| {
            if saving.starts_with(&ours) {
                entered_tx.lock().unwrap().send(()).unwrap();
                released.lock().unwrap().recv().unwrap();
            }
        })));
        let writing = host.clone();
        let writer = std::thread::spawn(move || {
            let done = writing.inner.providers.set_instance(
                &writing,
                ProviderInstance {
                    instance_id: "codex".into(),
                    driver: "codex".into(),
                    enabled: false,
                    ..Default::default()
                },
                &Default::default(),
                &[],
            );
            (done, Instant::now())
        });
        entered.recv().unwrap();
        settings::save_hook::set(None);

        // While the save is parked: the state is free and a refresh answers on time with a list.
        assert!(
            host.inner.providers.try_state().is_some(),
            "state held across the save"
        );
        fake.set_probe_delay(Duration::from_millis(800));
        let refreshing = Instant::now();
        host.command(goat2_contracts::ClientFrame::RefreshProviders {
            req_id: "r".into(),
            client_request_id: "during-save".into(),
            instance_id: None,
            refresh_models: None,
        })
        .await
        .expect("answered");
        assert!(
            refreshing.elapsed() < Duration::from_secs(1),
            "{:?}",
            refreshing.elapsed()
        );
        assert!(
            codex(&host).enabled,
            "readers see the old settings until the apply"
        );

        // Release: the command answers only after the apply.
        release.send(()).unwrap();
        let (done, answered_at) = writer.join().unwrap();
        done.expect("saved");
        assert!(
            !codex(&host).enabled,
            "applied before the answer: {answered_at:?}"
        );
        assert_eq!(codex(&host).probe.status, ServerProviderState::Disabled);
        // The refresh's probe (old, enabled settings) ends after the apply: stale, not applied.
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(
            codex(&host).probe.status,
            ServerProviderState::Disabled,
            "{:?}",
            codex(&host).probe
        );
    }

    fn ready(version: &str) -> goat2_contracts::ProviderProbeResult {
        serde_json::from_value(serde_json::json!({
            "installed": true, "version": version, "status": "ready",
            "auth": { "status": "authenticated", "type": "chatgpt" },
            "models": [], "checkedAt": "2026-11-29T00:00:00Z"
        }))
        .unwrap()
    }

    /// Settings writer review P2: a sign-in or sign-out environment write also makes a probe
    /// started with the old environment (here during its parked save) land as stale.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sign_in_environment_writes_make_older_probes_stale() {
        let _hooked = HOOKED.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            refresh_answer_within: Duration::from_millis(300),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_probe(Ok(ready("1.0.0")));
        let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let version = |host: &Host| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "codex")
                .unwrap()
                .probe
                .version
        };
        for (round, write) in ["store", "forget"].into_iter().enumerate() {
            let late = format!("2.0.{round}");
            fake.set_probe(Ok(ready(&late)));
            // The refresh's probe stays in flight until the write has applied (a fixed probe
            // delay raced a slow save under load: P3-W's gate on 284f33a7f2d).
            let hold = fake.hold_probes();
            let probes_before = fake.probes();
            let (entered_tx, entered) = std::sync::mpsc::channel::<()>();
            let (release, released) = std::sync::mpsc::channel::<()>();
            let (entered_tx, released) = (Mutex::new(entered_tx), Mutex::new(released));
            let ours = path.clone();
            settings::save_hook::set(Some(Arc::new(move |saving: &std::path::Path| {
                if saving.starts_with(&ours) {
                    let _ = entered_tx.lock().unwrap().send(());
                    let _ = released.lock().unwrap().recv();
                }
            })));
            let writing = host.clone();
            let writer = std::thread::spawn(move || {
                let providers = &writing.inner.providers;
                match write {
                    "store" => providers.store_sign_in_environment(
                        &writing,
                        "codex",
                        [("OPENAI_API_KEY".to_owned(), "sk-test".to_owned())].into(),
                    ),
                    _ => providers
                        .forget_sign_in_environment(&writing, "codex")
                        .map(|_| ()),
                }
            });
            entered.recv().unwrap();
            let tasks_before = host.tracked_tasks();
            // The refresh's probe starts with the old environment while the save is parked.
            host.command(goat2_contracts::ClientFrame::RefreshProviders {
                req_id: "r".into(),
                client_request_id: format!("during-{write}"),
                instance_id: None,
                refresh_models: None,
            })
            .await
            .expect("answered");
            let start = Instant::now();
            while fake.probes() == probes_before {
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "{write}: probe never started"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // Each write saves two files (values, then instances): release both, then unhook.
            release.send(()).unwrap();
            entered
                .recv_timeout(Duration::from_secs(5))
                .expect("second save");
            release.send(()).unwrap();
            writer.join().unwrap().expect("saved");
            settings::save_hook::set(None);
            // Now the old-environment probe finishes; the refresh's task ends once its result
            // was judged (and published if it had been current).
            hold.release();
            let start = Instant::now();
            while !host.tracked_finished_since(tasks_before) {
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "{write}: probe never ended"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_ne!(
                version(&host).as_deref(),
                Some(late.as_str()),
                "{write}: stale probe applied"
            );
        }
    }
}

mod busy_state_tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};

    async fn host(answer_within: Duration, busy_within: Duration) -> (Host, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            refresh_answer_within: answer_within,
            refresh_busy_within: busy_within,
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_probe(Ok(serde_json::from_value(serde_json::json!({
            "installed": true, "version": "1.0.0", "status": "ready",
            "auth": { "status": "authenticated", "type": "chatgpt" },
            "models": [], "checkedAt": "2026-11-29T00:00:00Z"
        }))
        .unwrap()));
        let host = Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        (host, dir)
    }

    fn refresh(key: &str) -> goat2_contracts::ClientFrame {
        goat2_contracts::ClientFrame::RefreshProviders {
            req_id: "r".into(),
            client_request_id: key.into(),
            instance_id: None,
            refresh_models: None,
        }
    }

    /// Holds the providers state (as a settings save stalled across fsync would) for `hold`.
    fn hold_state(host: &Host, hold: Duration) -> std::thread::JoinHandle<()> {
        let held = host.clone();
        let (locked, is_locked) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let _state = held.inner.providers.state.lock().unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(hold);
        });
        is_locked.recv().unwrap();
        thread
    }

    /// Item 3 review r8 P1 (lane E): no list published yet and the state held past the answer
    /// bound but released before the busy bound: the refresh waits and answers with a list.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_first_refresh_waits_for_busy_state_and_answers_with_a_list() {
        let (host, _dir) = host(Duration::from_millis(200), Duration::from_secs(3)).await;
        assert!(host.current_providers().is_none());
        let holder = hold_state(&host, Duration::from_millis(700));
        let start = Instant::now();
        host.command(refresh("busy-1")).await.expect("answered");
        assert!(
            start.elapsed() >= Duration::from_millis(500),
            "{:?}",
            start.elapsed()
        );
        assert!(
            host.current_providers().is_some(),
            "a list before the answer"
        );
        holder.join().unwrap();
    }

    /// The state still held at the busy bound: an error, never a success without a list.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_first_refresh_refuses_when_the_state_stays_busy() {
        let (host, _dir) = host(Duration::from_millis(200), Duration::from_millis(600)).await;
        let holder = hold_state(&host, Duration::from_millis(1500));
        let start = Instant::now();
        let refused = host.command(refresh("busy-2")).await.unwrap_err();
        assert!(
            start.elapsed() < Duration::from_millis(1400),
            "{:?}",
            start.elapsed()
        );
        assert_eq!(refused.reason, "not_available");
        assert_eq!(
            refused.message,
            "Provider settings are being saved. Try again in a moment."
        );
        assert!(host.current_providers().is_none());
        holder.join().unwrap();
    }
}

mod model_elsewhere_tests {
    use super::*;

    fn entry(id: &str, driver: &str, agent: Option<&str>, models: &[&str]) -> ServerProviderEntry {
        let models: Vec<serde_json::Value> = models
            .iter()
            .map(|m| serde_json::json!({ "slug": m, "name": m, "isCustom": false, "isDefault": false, "capabilities": null }))
            .collect();
        ServerProviderEntry {
            instance_id: id.into(),
            driver: driver.into(),
            display_name: None,
            enabled: true,
            acp_agent_id: agent.map(Into::into),
            setup: None,
            capabilities: crate::engine::codex::codex_capabilities(),
            probe: serde_json::from_value(serde_json::json!({
                "installed": true, "version": "1.0.0", "status": "ready",
                "auth": { "status": "authenticated", "type": "chatgpt" },
                "models": models, "checkedAt": "2026-11-29T00:00:00Z"
            }))
            .unwrap(),
            auth_flow: None,
            install: None,
            usage: None,
            config: Vec::new(),
            environment: Vec::new(),
            code_mode: None,
            code_mode_note: None,
        }
    }

    /// G9c review r2 P2: two ACP registry agents share the acpRegistry driver but are different
    /// providers; a model only agent B lists is refused on agent A, and the reverse.
    #[test]
    fn registry_agents_are_providers_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let providers = Providers::open(dir.path(), BTreeMap::new());
        providers.list.send_replace(Some(vec![
            entry("agent-a", ACP_REGISTRY, Some("a"), &["a-model"]),
            entry("agent-b", ACP_REGISTRY, Some("b"), &["b-model"]),
            entry("agent-a-2", ACP_REGISTRY, Some("a"), &["a-plus"]),
        ]));
        assert_eq!(
            providers.model_elsewhere("agent-a", "b-model").as_deref(),
            Some("agent-b")
        );
        assert_eq!(
            providers.model_elsewhere("agent-b", "a-model").as_deref(),
            Some("agent-a")
        );
        // Another instance of the same agent lists it: its own model.
        assert_eq!(providers.model_elsewhere("agent-a", "a-plus"), None);
        assert_eq!(providers.model_elsewhere("agent-a", "custom"), None);
    }

    /// G9c review r3 P2: a failed own probe can still carry fallback entries (Fx "Default"):
    /// unknown, nothing refused. Another provider's custom entry is no proof it owns the id.
    #[test]
    fn failed_own_probes_and_custom_entries_refuse_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let providers = Providers::open(dir.path(), BTreeMap::new());
        let mut failed = entry("fx", "fx", None, &["Default"]);
        failed.probe.status = ServerProviderState::Error;
        let mut claude = entry(
            "claudeAgent",
            "claudeAgent",
            None,
            &["claude-sonnet-5-5", "typed-id"],
        );
        claude.probe.models[1].is_custom = true;
        providers.list.send_replace(Some(vec![
            failed,
            entry("codex", "codex", None, &["gpt-6.1-terra"]),
            claude,
        ]));
        assert_eq!(providers.model_elsewhere("fx", "claude-sonnet-5-5"), None);
        assert_eq!(providers.model_elsewhere("codex", "typed-id"), None);
        assert_eq!(
            providers
                .model_elsewhere("codex", "claude-sonnet-5-5")
                .as_deref(),
            Some("claudeAgent")
        );
    }
}

mod deadline_tests {
    /// Final review of c36434a8a6, finding 5: the ACP registry's discovery and sign-out end on
    /// their own (with v1's messages, sign_in.rs) before the host gives up on the call.
    #[test]
    fn registry_sign_in_steps_end_before_the_host_deadlines() {
        use goat2_engine_acp::sign_in::{DISCOVERY_TIMEOUT, SIGN_OUT_TIMEOUT};
        let ends_first = [
            (DISCOVERY_TIMEOUT, super::PROBE_DEADLINE),
            (DISCOVERY_TIMEOUT, super::DRIVER_CALL_DEADLINE),
            (SIGN_OUT_TIMEOUT, super::DRIVER_CALL_DEADLINE),
        ];
        for (step, host) in ends_first {
            assert!(step < host, "{step:?} must end before {host:?}");
        }
    }
}
