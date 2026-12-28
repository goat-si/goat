//! Providers tests that need the facade: each module builds a whole `Host` (`Host::open`,
//! `Host::open_with_factories`) or uses the server's test support. Split out of
//! `providers/mod.rs` when the rest of it moved to goat2-host-engines (PART_HOT_W2 W2-engines);
//! the modules below are unchanged and reach what `use super::*` gave them in the old file
//! through the imports here.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{ProviderProbeResult, ServerProviderState};

use super::*;
use crate::core::Host;
use crate::engine::{EngineError, EngineFactory, ProbeOptions, ProviderTarget};

#[cfg(test)]
mod workspace_inventory_tests {
    use super::*;
    use goat2_contracts::{ServerProviderSkill, ServerProviderSlashCommand};
    use goat2_engine_api::WorkspaceProbeResult;

    fn command(name: &str) -> ServerProviderSlashCommand {
        ServerProviderSlashCommand {
            name: name.into(),
            description: None,
            input: None,
        }
    }
    fn skill(name: &str) -> ServerProviderSkill {
        ServerProviderSkill {
            name: name.into(),
            description: None,
            path: format!("/{name}"),
            scope: None,
            enabled: true,
            display_name: None,
            short_description: None,
            user_invocation_only: None,
            user_invocable: None,
        }
    }
    fn result(
        commands: Option<Vec<ServerProviderSlashCommand>>,
        pending: bool,
        skills: Option<Vec<ServerProviderSkill>>,
    ) -> WorkspaceProbeResult {
        WorkspaceProbeResult {
            slash_commands: commands,
            slash_commands_pending: pending,
            skills,
            checked_at: "2026-12-02T00:00:00Z".into(),
        }
    }

    struct WorkspaceFactory {
        calls: std::sync::atomic::AtomicUsize,
        fail: std::sync::atomic::AtomicBool,
        machine_block: Mutex<Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>>,
        machine: Mutex<(Vec<ServerProviderSlashCommand>, Vec<ServerProviderSkill>)>,
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    #[async_trait::async_trait]
    impl EngineFactory for WorkspaceFactory {
        async fn start(
            &self,
            _: crate::engine::SessionSpec,
        ) -> Result<crate::engine::EngineHandle, EngineError> {
            Err(EngineError::Unavailable("test".into()))
        }
        fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
            crate::engine::codex::codex_capabilities()
        }
        async fn probe_instance(
            &self,
            _: &ProviderTarget,
        ) -> Result<ProviderProbeResult, EngineError> {
            let gate = self.machine_block.lock().unwrap().take();
            if let Some((entered, release)) = gate {
                entered.notify_one();
                release.notified().await;
            }
            let mut machine = status_only(ServerProviderState::Ready, "");
            let values = self.machine.lock().unwrap();
            machine.slash_commands = Some(values.0.clone());
            machine.skills = Some(values.1.clone());
            Ok(machine)
        }
        async fn probe_workspace(
            &self,
            _: &ProviderTarget,
            cwd: &str,
        ) -> Result<WorkspaceProbeResult, EngineError> {
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(EngineError::Unavailable("discovery failed".into()));
            }
            if cwd == "/skills" {
                return Ok(result(None, false, Some(vec![skill("workspace")])));
            }
            let name = if cwd == "/race" {
                if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    self.entered.notify_one();
                    self.release.notified().await;
                    "old"
                } else {
                    "new"
                }
            } else {
                cwd
            };
            Ok(result(Some(vec![command(name)]), false, None))
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn workspace_late_result_cannot_replace_newer_and_snapshots_are_bounded() {
        use crate::api::WsHost;
        use std::sync::atomic::AtomicUsize;
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let mut opts = crate::core::HostOptions::new(path.clone(), 1, "test".into(), "/tmp".into());
        opts.skills_home_dir = Some(path.join("no-home")); // only the driver's own skills
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let factory = Arc::new(WorkspaceFactory {
            calls: AtomicUsize::new(0),
            fail: std::sync::atomic::AtomicBool::new(false),
            machine_block: Mutex::new(None),
            machine: Mutex::new((vec![command("machine")], vec![skill("machine")])),
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        let host = Host::open(opts, Arc::new(store), factory.clone(), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.providers_ready(Duration::from_secs(10))
            .await
            .expect("initial provider list");
        let earlier_host = host.clone();
        let earlier = tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            earlier_host
                .inner
                .providers
                .refresh_workspace_for_command(
                    &earlier_host,
                    "codex",
                    "/race".into(),
                    deadline,
                    deadline,
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), factory.entered.notified())
            .await
            .expect("first probe entered");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        host.inner
            .providers
            .refresh_workspace_for_command(&host, "codex", "/race".into(), deadline, deadline)
            .await
            .unwrap();
        factory.release.notify_one();
        earlier.await.unwrap().unwrap();
        let entry = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|p| p.instance_id.as_str() == "codex")
            .unwrap();
        let initial_digest = entry.catalog_digest.clone();
        assert_eq!(
            entry.workspace_snapshots.unwrap()[0].slash_commands,
            vec![command("new")]
        );
        for cwd in ["/skills", "/commands"] {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            host.inner
                .providers
                .refresh_workspace_for_command(&host, "codex", cwd.into(), deadline, deadline)
                .await
                .unwrap();
        }
        {
            let providers = &host.inner.providers;
            let mut state = providers.state.lock().unwrap();
            let mut second = state
                .instances
                .iter()
                .find(|i| i.instance_id == "codex")
                .unwrap()
                .clone();
            second.instance_id = "codex-2".into();
            let machine = state.probes.get("codex").unwrap().clone();
            state.instances.push(second);
            state.probes.insert("codex-2".into(), machine);
            providers.publish_locked(&host, &state);
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        host.inner
            .providers
            .refresh_workspace_for_command(&host, "codex-2", "/skills".into(), deadline, deadline)
            .await
            .unwrap();
        let second = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|p| p.instance_id.as_str() == "codex-2")
            .unwrap();
        assert_eq!(second.workspace_snapshots.unwrap()[0].cwd, "/skills");
        factory
            .fail
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        assert!(
            host.inner
                .providers
                .refresh_workspace_for_command(
                    &host,
                    "codex",
                    "/commands".into(),
                    deadline,
                    deadline
                )
                .await
                .is_err()
        );
        factory
            .fail
            .store(false, std::sync::atomic::Ordering::SeqCst);
        *factory.machine.lock().unwrap() =
            (vec![command("new-machine")], vec![skill("new-machine")]);
        host.inner
            .providers
            .refresh(&host, Some("codex"))
            .await
            .unwrap();
        let entry = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|p| p.instance_id.as_str() == "codex")
            .unwrap();
        assert_ne!(entry.catalog_digest, initial_digest);
        let snapshots = entry.workspace_snapshots.unwrap();
        let skills = snapshots.iter().find(|s| s.cwd == "/skills").unwrap();
        assert_eq!(skills.slash_commands, vec![command("new-machine")]);
        assert_eq!(skills.skills, vec![skill("workspace")]);
        let commands = snapshots.iter().find(|s| s.cwd == "/commands").unwrap();
        assert_eq!(commands.slash_commands, vec![command("/commands")]);
        assert_eq!(commands.skills, vec![skill("new-machine")]);
        *factory.machine.lock().unwrap() = (vec![], vec![]);
        host.inner
            .providers
            .refresh(&host, Some("codex"))
            .await
            .unwrap();
        let entry = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|p| p.instance_id.as_str() == "codex")
            .unwrap();
        let snapshots = entry.workspace_snapshots.unwrap();
        assert!(
            snapshots
                .iter()
                .find(|s| s.cwd == "/skills")
                .unwrap()
                .slash_commands
                .is_empty()
        );
        assert!(
            snapshots
                .iter()
                .find(|s| s.cwd == "/commands")
                .unwrap()
                .skills
                .is_empty()
        );
        for n in 0..17 {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            host.inner
                .providers
                .refresh_workspace_for_command(
                    &host,
                    "codex",
                    format!("/dir{n}"),
                    deadline,
                    deadline,
                )
                .await
                .unwrap();
        }
        let entry = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|p| p.instance_id.as_str() == "codex")
            .unwrap();
        let snapshots = entry.workspace_snapshots.unwrap();
        assert_eq!(snapshots.len(), 16);
        assert_eq!(snapshots.first().unwrap().cwd, "/dir1");
        assert_eq!(snapshots.last().unwrap().cwd, "/dir16");

        // A held machine probe and a held workspace probe both complete after live updates.
        // They must not overwrite either workspace's session catalog.
        let machine_entered = Arc::new(tokio::sync::Notify::new());
        let machine_release = Arc::new(tokio::sync::Notify::new());
        *factory.machine_block.lock().unwrap() =
            Some((machine_entered.clone(), machine_release.clone()));
        let probing_host = host.clone();
        let machine_probe = tokio::spawn(async move {
            probing_host
                .inner
                .providers
                .refresh(&probing_host, Some("codex"))
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), machine_entered.notified())
            .await
            .expect("machine probe entered");
        factory.calls.store(0, std::sync::atomic::Ordering::SeqCst);
        let old_host = host.clone();
        let old_probe = tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            old_host
                .inner
                .providers
                .refresh_workspace_for_command(
                    &old_host,
                    "codex",
                    "/race".into(),
                    deadline,
                    deadline,
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), factory.entered.notified())
            .await
            .expect("workspace probe entered");
        let epoch = host.inner.providers.workspace_epoch("codex");
        let one = UsageProducer::new("thread-one".into(), 1);
        let two = UsageProducer::new("thread-two".into(), 1);
        host.inner.providers.record_live_catalog(
            &host,
            "codex",
            "/race",
            epoch,
            one.clone(),
            "session-one".into(),
            vec![command("one")],
            vec![skill("skill-one")],
        );
        host.inner.providers.record_live_catalog(
            &host,
            "codex",
            "/work-b",
            epoch,
            two.clone(),
            "session-two".into(),
            vec![command("two")],
            vec![skill("skill-two")],
        );
        let find = |cwd: &str| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|p| p.instance_id.as_str() == "codex")
                .unwrap()
                .workspace_snapshots
                .unwrap()
                .into_iter()
                .find(|s| s.cwd == cwd)
                .unwrap()
        };
        assert_eq!(find("/race").skills, vec![skill("skill-one")]);
        assert_eq!(find("/work-b").skills, vec![skill("skill-two")]);
        let machine = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|p| p.instance_id.as_str() == "codex")
            .unwrap()
            .probe;
        assert_eq!(machine.skills, Some(vec![]));
        // Empty updates clear only the session's cwd, not the other worktree or machine base.
        host.inner.providers.record_live_catalog(
            &host,
            "codex",
            "/race",
            epoch,
            one.clone(),
            "session-one".into(),
            vec![],
            vec![],
        );
        assert!(find("/race").skills.is_empty());
        assert_eq!(find("/work-b").skills, vec![skill("skill-two")]);
        machine_release.notify_one();
        factory.release.notify_one();
        machine_probe.await.unwrap().unwrap();
        old_probe.await.unwrap().unwrap();
        assert!(find("/race").skills.is_empty());
        assert!(find("/race").slash_commands.is_empty());
        assert_eq!(find("/work-b").skills, vec![skill("skill-two")]);
        // A restarted session wins; an older process and a mismatched session cannot revert it.
        let newer = UsageProducer::new("thread-one".into(), 2);
        host.inner.providers.record_live_catalog(
            &host,
            "codex",
            "/race",
            epoch,
            newer,
            "session-new".into(),
            vec![command("new")],
            vec![],
        );
        host.inner.providers.record_live_catalog(
            &host,
            "codex",
            "/race",
            epoch,
            one.clone(),
            "session-one".into(),
            vec![command("old")],
            vec![],
        );
        host.inner.providers.record_live_catalog(
            &host,
            "codex",
            "/race",
            epoch,
            UsageProducer::new("thread-one".into(), 2),
            "wrong-session".into(),
            vec![command("wrong")],
            vec![],
        );
        assert_eq!(find("/race").slash_commands, vec![command("new")]);
        // Sign-out invalidates both scopes even when the driver's logout fails.
        let _ = host.inner.providers.auth_logout(&host, "codex").await;
        host.inner.providers.record_live_catalog(
            &host,
            "codex",
            "/race",
            epoch,
            one,
            "session-one".into(),
            vec![command("stale")],
            vec![],
        );
        host.inner.providers.record_live_catalog(
            &host,
            "codex",
            "/work-b",
            epoch,
            two,
            "session-two".into(),
            vec![command("stale")],
            vec![],
        );
        assert!(
            !host
                .inner
                .providers
                .state
                .lock()
                .unwrap()
                .live_catalogs
                .keys()
                .any(|(id, _)| id == "codex")
        );
        assert_ne!(host.inner.providers.workspace_epoch("codex"), epoch);
        let entries = host.current_providers().unwrap();
        assert!(
            entries
                .iter()
                .find(|p| p.instance_id.as_str() == "codex")
                .unwrap()
                .workspace_snapshots
                .is_none()
        );
        assert!(
            entries
                .iter()
                .find(|p| p.instance_id.as_str() == "codex-2")
                .unwrap()
                .workspace_snapshots
                .is_some()
        );
    }
}

#[cfg(test)]
mod settings_writer_tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};

    use super::{ProviderInstance, ServerProviderState, settings};

    /// The save hook is process-wide: the tests that set it run one at a time.
    static HOOKED: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    struct SaveHookGuard;

    impl Drop for SaveHookGuard {
        fn drop(&mut self) {
            settings::save_hook::set(None);
        }
    }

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

        // Park the command's own save until released. publish() shows the first list before it
        // saves account-health.json, so that save may still come: parked here too, one of the two
        // would get no release and the command would never end.
        let (entered_tx, entered) = std::sync::mpsc::channel::<()>();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (entered_tx, released) = (Mutex::new(entered_tx), Mutex::new(released));
        let own_save = path.join("provider-instances.json");
        settings::save_hook::set(Some(Arc::new(move |saving: &std::path::Path| {
            if saving == own_save {
                let _ = entered_tx.lock().unwrap().send(());
                let _ = released.lock().unwrap().recv();
            }
        })));
        let _hook_guard = SaveHookGuard;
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
        entered
            .recv_timeout(Duration::from_secs(5))
            .expect("first save never parked");
        settings::save_hook::set(None);

        // While the save is parked: the state is free and a refresh answers on time with a list.
        assert!(
            host.inner.providers.try_state().is_some(),
            "state held across the save"
        );
        fake.set_probe_delay(Duration::from_millis(800));
        let refreshing = Instant::now();
        host.command(goat2_contracts::ClientFrame::RefreshProviders {
            cwd: None,
            req_id: "r".into(),
            client_request_id: "during-save".into(),
            instance_id: None,
            refresh_models: None,
            machine: None,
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
            // Only the write's own first save parks, never a late account-health.json save (see
            // a_parked_settings_save_holds_up_nothing_else).
            let first_save = path.join("provider-secrets.json.wal");
            settings::save_hook::set(Some(Arc::new(move |saving: &std::path::Path| {
                if saving == first_save {
                    let _ = entered_tx.lock().unwrap().send(());
                    let _ = released.lock().unwrap().recv();
                }
            })));
            let _hook_guard = SaveHookGuard;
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
            entered
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|e| panic!("{write}: first save never parked: {e}"));
            let tasks_before = host.tracked_tasks();
            // The refresh's probe starts with the old environment while the save is parked.
            host.command(goat2_contracts::ClientFrame::RefreshProviders {
                cwd: None,
                req_id: "r".into(),
                client_request_id: format!("during-{write}"),
                instance_id: None,
                refresh_models: None,
                machine: None,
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
            // Unhook before releasing the parked first save so all remaining WAL/values/instances
            // saves complete immediately without parking again.
            settings::save_hook::set(None);
            release.send(()).unwrap();
            writer.join().unwrap().expect("saved");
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

#[cfg(test)]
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
            cwd: None,
            req_id: "r".into(),
            client_request_id: key.into(),
            instance_id: None,
            refresh_models: None,
            machine: None,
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

#[cfg(test)]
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

    /// OPENCODEX-USAGE (owner report 2026-12-08): a Codex session routed away from OpenAI (ocx)
    /// reports a routed reading instead of the sign-in's limits (goat2-engine-codex
    /// `read_usage`). While it lives, the instance shows that reading over the used-up limits
    /// any session reports, so the web shows no usage-limit banner for them; once it ends, the
    /// account limits a live native session reported show again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_routed_session_replaces_used_up_limits_the_host_held() {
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
            // discipline-allow: test-fixed-sleep bounded poll (5 s cap) for the host's first providers list; no fake child or deadline under test
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;
        let codex = ProviderInstanceId::new("codex".to_owned());
        let wire_usage = |host: &Host| {
            let list = serde_json::to_value(host.current_providers().unwrap()).unwrap();
            list.as_array()
                .unwrap()
                .iter()
                .find(|e| e["instanceId"] == "codex")
                .unwrap()["usage"]
                .clone()
        };
        let used_up: ProviderUsageSnapshot = serde_json::from_value(serde_json::json!({
            "providerInstanceId": "codex",
            "accountId": "acct-secret",
            "checkedAt": "2026-12-08T00:00:01Z",
            "windows": [{"id": "secondary", "kind": "weekly", "label": "Weekly limit",
                "usedPercent": 100.0, "resetsAt": "2026-12-10T07:27:00Z",
                "windowDurationMins": 10080, "exhausted": true}],
        }))
        .unwrap();
        let native = super::UsageProducer::new("thread_native".into(), 1);
        let routed = super::UsageProducer::new("thread_routed".into(), 1);
        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            native.clone(),
            used_up.clone(),
        );
        assert_eq!(wire_usage(&host)["windows"][0]["usedPercent"], 100.0);
        let routed_reading: ProviderUsageSnapshot = serde_json::from_value(serde_json::json!({
            "providerInstanceId": "codex",
            "checkedAt": "2026-12-08T00:00:02Z",
            "windows": [],
            "status": "unavailable",
            "statusDetail": "Routed through http://127.0.0.1:10100: the Codex sign-in's own limits do not apply",
        }))
        .unwrap();
        providers.record_routed_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            routed.clone(),
            routed_reading.clone(),
        );
        let shows_routed = |host: &Host| {
            let usage = wire_usage(host);
            assert_eq!(usage["status"], "unavailable", "{usage}");
            assert_eq!(usage["windows"], serde_json::json!([]), "{usage}");
            assert!(
                usage["statusDetail"]
                    .as_str()
                    .is_some_and(|d| d.contains("127.0.0.1:10100")),
                "{usage}"
            );
        };
        shows_routed(&host);
        // Both sessions live (one project through OpenCodex, another on OpenAI): the native
        // session's newer used-up report does not bring the banner back over the routed one.
        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            native.clone(),
            used_up.clone(),
        );
        shows_routed(&host);
        // A routed reading for another instance, or from an older account epoch, is dropped.
        let mut elsewhere = routed_reading.clone();
        elsewhere.provider_instance_id = ProviderInstanceId::new("codex-2".to_owned());
        providers.record_routed_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_other".into(), 1),
            elsewhere,
        );
        providers.record_routed_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex") + 1,
            super::UsageProducer::new("thread_old".into(), 1),
            routed_reading,
        );
        // The routed session ends: the live native session's limits show again.
        providers.usage_session_ended(&host, &routed);
        let usage = wire_usage(&host);
        assert_eq!(usage.get("status"), None, "{usage}");
        assert_eq!(usage["windows"][0]["usedPercent"], 100.0, "{usage}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn usage_status_detail_propagates_redacts_truncates_and_clears_on_stale() {
        use goat2_contracts::{MAX_USAGE_STATUS_DETAIL_CHARS, ProviderUsageStatus};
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
        let wire_usage = |host: &Host| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "codex")
                .unwrap()
                .usage
                .unwrap()
        };

        // 1. status_detail propagates to ServerProviderEntry.usage.status_detail.
        let producer = super::UsageProducer::new("thread_detail".into(), 1);
        let mut unavailable = snapshot("2026-11-30T00:00:01Z");
        unavailable.status = Some(ProviderUsageStatus::Unavailable);
        unavailable.status_detail = Some("agy 1.5.19 < 1.5.20 — run agy update".into());
        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            producer.clone(),
            unavailable,
        );
        let u1 = wire_usage(&host);
        assert_eq!(u1.status, Some(ProviderUsageStatus::Unavailable));
        assert_eq!(
            u1.status_detail.as_deref(),
            Some("agy 1.5.19 < 1.5.20 — run agy update")
        );

        // 2. usage_session_ended clears status_detail when transitioning to Stale.
        providers.usage_session_ended(&host, &producer);
        let u2 = wire_usage(&host);
        assert_eq!(u2.status, Some(ProviderUsageStatus::Stale));
        assert_eq!(u2.status_detail, None);

        // 3. Secrets are redacted and >256-char details are truncated via record_probe_usage.
        //    Clear the stale snapshot first: an unavailable probe never replaces an existing
        //    non-unavailable snapshot (transient-unavailable guard).
        providers.clear_probe_usage(&host, "codex", providers.usage_epoch("codex"));
        let mut leaky = snapshot("2026-11-30T00:00:02Z");
        leaky.status = Some(ProviderUsageStatus::Unavailable);
        leaky.status_detail = Some(format!(
            "auth failed\nwith Bearer sk-secret-token-12345678901234567890 and {}",
            "x".repeat(300)
        ));
        providers.record_probe_usage(&host, providers.usage_epoch("codex"), leaky);
        let u3 = wire_usage(&host);
        let detail = u3
            .status_detail
            .as_deref()
            .expect("redacted status_detail present");
        assert!(
            !detail.contains("sk-secret-token-12345678901234567890"),
            "secret must be redacted: {detail}"
        );
        assert!(
            detail.chars().count() <= MAX_USAGE_STATUS_DETAIL_CHARS,
            "detail must be bounded to <= 256 chars, got {}",
            detail.chars().count()
        );
        assert!(detail.ends_with('…'));
        assert!(!detail.contains('\n'));

        // 4. Driver-sent Stale strips status_detail too.
        let mut driver_stale = snapshot("2026-11-30T00:00:03Z");
        driver_stale.status = Some(ProviderUsageStatus::Stale);
        driver_stale.status_detail = Some("stale detail should be dropped".into());
        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_detail".into(), 2),
            driver_stale,
        );
        let u4 = wire_usage(&host);
        assert_eq!(u4.status, None);
        assert_eq!(u4.status_detail, None);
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

#[cfg(test)]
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
            status_detail: None,
            credits: None,
            reset_credits: None,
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

#[cfg(test)]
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
        /// The signed-in email the probe reports (None: none).
        email: Mutex<Option<String>>,
    }

    impl ScriptedUsageFactory {
        fn new(initial: ProbeUsageUpdate) -> Self {
            Self {
                next_usage: Mutex::new(initial),
                hold: Mutex::new(None),
                email: Mutex::new(None),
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
            let auth = match self.email.lock().unwrap().clone() {
                Some(email) => serde_json::json!({ "status": "authenticated", "email": email }),
                None => serde_json::json!({ "status": "authenticated" }),
            };
            let probe: ProviderProbeResult = serde_json::from_value(serde_json::json!({
                "installed": true,
                "version": "1.0.0",
                "status": "ready",
                "auth": auth,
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
            status_detail: None,
            credits: None,
            reset_credits: None,
        }
    }

    /// A headless host (no UI ever subscribes) still answers agent and CLI provider reads:
    /// providers_ready starts the initial probes itself and waits for the first list. Before
    /// this, provider.list answered "Provider catalog is not available yet" forever there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn providers_ready_starts_initial_probes_on_a_headless_host() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let factory = Arc::new(ScriptedUsageFactory::new(ProbeUsageUpdate::Unchanged));
        let host = Host::open(opts, Arc::new(store), factory, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            host.current_providers().is_none(),
            "nothing subscribed, so no probe ran yet"
        );
        let list = host
            .providers_ready(Duration::from_secs(10))
            .await
            .expect("first list within the wait");
        assert!(list.iter().any(|e| e.instance_id.as_str() == "codex"));
        // A second caller gets the published list at once.
        assert!(host.providers_ready(Duration::ZERO).await.is_some());
    }

    /// #5517: on a headless macOS host one provider check that never ended kept the first list from being published,
    /// so `goat2 provider list` (and a remote `provider.list`) waited until it gave up. The first list is published
    /// within the refresh answer bound, the hanging check's row saying so, and the check's own result replaces that
    /// row when it ends.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_provider_check_that_hangs_still_lets_the_first_list_out() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            refresh_answer_within: Duration::from_millis(500),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let factory = Arc::new(ScriptedUsageFactory::new(ProbeUsageUpdate::Unchanged));
        let (entered, release) = factory.arm_hold();
        let host = Host::open(opts, Arc::new(store), factory, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        // The feed `goat2 provider list` reads: a first list within the answer bound, the hanging check saying so.
        let mut rx = host.providers_subscribe();
        let list = tokio::time::timeout(Duration::from_secs(3), rx.wait_for(Option::is_some))
            .await
            .expect("a first list although one check never ends")
            .unwrap()
            .clone()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .expect("the check is running");
        let held = list
            .iter()
            .find(|e| e.probe.message.as_deref() == Some(crate::providers::CHECK_TIMED_OUT))
            .unwrap_or_else(|| panic!("the hanging check's row says so: {list:?}"))
            .instance_id
            .clone();
        // A caller that may wait for the whole list keeps waiting for the check while it runs, up to its own
        // bound, and then answers what there is.
        let still_waiting = tokio::time::timeout(
            Duration::from_millis(300),
            host.providers_ready(Duration::from_secs(30)),
        )
        .await;
        assert!(
            still_waiting.is_err(),
            "answered with the placeholder: {still_waiting:?}"
        );
        let bounded = host
            .providers_ready(Duration::from_millis(200))
            .await
            .expect("the list");
        assert!(bounded.iter().any(|e| e.instance_id == held
            && e.probe.message.as_deref() == Some(crate::providers::CHECK_TIMED_OUT)));

        release.notify_one();
        let settled = host
            .providers_ready(Duration::from_secs(10))
            .await
            .expect("the list");
        let row = settled.iter().find(|e| e.instance_id == held).unwrap();
        assert_eq!(
            row.probe.status,
            goat2_contracts::ServerProviderState::Ready,
            "the late check replaced its row: {row:?}"
        );
    }

    /// Lane goat2_p6_fleet_usage review r2 P1: a probe naming another email (a CLI sign-in outside
    /// GOAT) drops the previous account's limits; the probe's own reading lands keyed with the new
    /// account, and a session of the old login can no longer report into it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_login_changed_outside_goat_drops_the_previous_accounts_limits() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let factory = Arc::new(ScriptedUsageFactory::new(ProbeUsageUpdate::Unchanged));
        *factory.email.lock().unwrap() = Some("dev@example.com".into());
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
        let codex = ProviderInstanceId::new("codex");
        let old_epoch = providers.usage_epoch("codex");
        let live = |at: &str, percent: f64| ProviderUsageSnapshot {
            provider_instance_id: codex.clone(),
            account_id: Some("acct-dev".into()),
            ..usage_snap(at, percent)
        };
        providers.record_usage(
            &host,
            Some(&codex),
            old_epoch,
            super::UsageProducer::new("thread_old".into(), 1),
            live("2026-11-30T01:00:00Z", 67.0),
        );
        let wire = |host: &Host| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "codex")
                .unwrap()
                .usage
        };
        let dev = goat2_contracts::usage_account_identity(
            "codex",
            Some("dev@example.com"),
            Some("acct-dev"),
        )
        .unwrap();
        assert_eq!(
            wire(&host).unwrap().account_key.as_deref(),
            Some(dev.key.as_str())
        );

        // Signed in as ops@ in the CLI; the next probe says so and brings the new login's reading.
        *factory.email.lock().unwrap() = Some("ops@example.com".into());
        factory.set_usage(ProbeUsageUpdate::Snapshot(ProviderUsageSnapshot {
            account_id: Some("acct-ops".into()),
            ..usage_snap("2026-11-30T02:00:00Z", 5.0)
        }));
        providers.refresh(&host, Some("codex")).await.unwrap();
        let after = wire(&host).expect("the new login's own reading");
        let ops = goat2_contracts::usage_account_identity(
            "codex",
            Some("ops@example.com"),
            Some("acct-ops"),
        )
        .unwrap();
        assert_eq!(after.account_key.as_deref(), Some(ops.key.as_str()));
        assert_eq!(after.windows[0].used_percent, 5.0);
        assert_ne!(providers.usage_epoch("codex"), old_epoch);

        // A session of the old login reporting late is dropped.
        providers.record_usage(
            &host,
            Some(&codex),
            old_epoch,
            super::UsageProducer::new("thread_old".into(), 1),
            live("2026-11-30T02:30:00Z", 90.0),
        );
        let still = wire(&host).unwrap();
        assert_eq!(still.windows[0].used_percent, 5.0);
        assert_eq!(still.account_key.as_deref(), Some(ops.key.as_str()));

        // The same email again (another probe) changes nothing.
        providers.refresh(&host, Some("codex")).await.unwrap();
        assert_eq!(
            wire(&host).unwrap().account_key.as_deref(),
            Some(ops.key.as_str())
        );

        // Signed in as a third login whose first read failed: nothing of ops@ is kept or keyed
        // with the new email (review r2: an unavailable read must not keep the old good one).
        *factory.email.lock().unwrap() = Some("third@example.com".into());
        factory.set_usage(ProbeUsageUpdate::Snapshot(ProviderUsageSnapshot {
            provider_instance_id: codex.clone(),
            account_id: None,
            checked_at: "2026-11-30T03:00:00Z".into(),
            windows: Vec::new(),
            status: Some(goat2_contracts::ProviderUsageStatus::Unavailable),
            status_detail: None,
            credits: None,
            reset_credits: None,
        }));
        providers.refresh(&host, Some("codex")).await.unwrap();
        let third = wire(&host).expect("the unavailable read of the new login");
        assert_eq!(
            third.status,
            Some(goat2_contracts::ProviderUsageStatus::Unavailable)
        );
        assert!(third.windows.is_empty());
        assert_eq!(
            third.account_key, None,
            "no account id yet for this Codex login"
        );
        host.shutdown().await;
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
            status_detail: None,
            credits: None,
            reset_credits: None,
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
                status_detail: None,
                credits: None,
                reset_credits: None,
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

/// Two refreshes of one instance overlap right after it is turned back on (provider.set_default
/// on a turned-off provider: the re-enable's background probe and the command's own refresh).
/// The interleaving is driven by hand, so no timing decides it.
#[cfg(test)]
mod late_refresh_result_tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use goat2_contracts::{
        ProviderConfigPatch, ProviderProbeResult, ServerProviderAuth, ServerProviderAuthStatus,
        ServerProviderModel, ServerProviderState,
    };

    use super::ProviderInstance;
    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::ProbeOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};

    fn probe_listing(slug: &str) -> ProviderProbeResult {
        ProviderProbeResult {
            slash_commands: None,
            skills: None,
            installed: true,
            version: Some("1.0.0".to_owned()),
            installed_version: None,
            cli: None,
            binary_path: None,
            status: ServerProviderState::Ready,
            auth: ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated),
            models: vec![ServerProviderModel {
                slug: slug.to_owned(),
                name: slug.to_owned(),
                short_name: None,
                sub_provider: None,
                aliases: None,
                badge: None,
                is_custom: false,
                is_default: None,
                is_legacy: None,
                supports_text_generation: Some(true),
                capabilities: None,
            }],
            catalog_freshness: None,
            catalog_fetched_at: None,
            provider_sources: None,
            checked_at: "2026-12-04T00:00:00Z".to_owned(),
            message: None,
        }
    }

    fn codex_row(host: &Host) -> ProviderProbeResult {
        host.current_providers()
            .unwrap()
            .into_iter()
            .find(|e| e.instance_id.as_str() == "codex")
            .unwrap()
            .probe
    }

    fn model_slugs(probe: &ProviderProbeResult) -> Vec<&str> {
        probe.models.iter().map(|m| m.slug.as_str()).collect()
    }

    fn set_codex(host: &Host, enabled: bool) {
        host.inner
            .providers
            .set_instance(
                host,
                ProviderInstance {
                    instance_id: "codex".into(),
                    driver: "codex".into(),
                    enabled,
                    ..Default::default()
                },
                &ProviderConfigPatch::default(),
                &[],
            )
            .unwrap();
    }

    /// A host whose codex row has landed its first probe, then turned off and on again: the
    /// row is "Checking status…" with no models, as provider.set_default finds it.
    async fn re_enabled_codex() -> (Host, FakeEngine, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions::new(path.clone(), 1, "secret".into(), "/".into());
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let codex = FakeEngine::new(FakeScript::default());
        codex.set_probe(Ok(probe_listing("first")));
        let factories: std::collections::BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            [(
                "codex".to_owned(),
                Arc::new(codex.clone()) as Arc<dyn crate::engine::EngineFactory>,
            )]
            .into();
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host
            .current_providers()
            .is_none_or(|_| model_slugs(&codex_row(&host)) != ["first"])
        {
            assert!(start.elapsed() < Duration::from_secs(10), "no first probe");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        set_codex(&host, false);
        set_codex(&host, true);
        let row = codex_row(&host);
        assert_eq!(row.message.as_deref(), Some("Checking status…"), "{row:?}");
        assert!(row.models.is_empty(), "{row:?}");
        (host, codex, dir)
    }

    #[tokio::test]
    async fn an_older_refresh_result_fills_the_checking_row_and_a_newer_one_still_wins() {
        let (host, codex, _dir) = re_enabled_codex().await;
        let providers = &host.inner.providers;
        codex.set_probe(Ok(probe_listing("current")));
        // The command's refresh takes its generation first; the background probe takes a newer
        // one and is slower. The older result must not be dropped while the row has none.
        let older = providers.begin_refresh(Some("codex")).unwrap();
        let newer = providers.begin_refresh(Some("codex")).unwrap();
        providers
            .probe_targets(&host, older, None, ProbeOptions::default())
            .await;
        let row = codex_row(&host);
        assert_eq!(model_slugs(&row), ["current"], "{row:?}");

        // The newer probe still replaces it when it lands.
        codex.set_probe(Ok(probe_listing("newest")));
        providers
            .probe_targets(&host, newer, None, ProbeOptions::default())
            .await;
        let row = codex_row(&host);
        assert_eq!(model_slugs(&row), ["newest"], "{row:?}");
    }

    #[tokio::test]
    async fn a_probe_started_before_a_settings_change_never_fills_the_checking_row() {
        let (host, codex, _dir) = re_enabled_codex().await;
        let providers = &host.inner.providers;
        codex.set_probe(Ok(probe_listing("old-settings")));
        let before_change = providers.begin_refresh(Some("codex")).unwrap();
        // A settings save while that probe runs: its result describes the old settings.
        set_codex(&host, true);
        providers
            .probe_targets(&host, before_change, None, ProbeOptions::default())
            .await;
        let row = codex_row(&host);
        assert_eq!(row.message.as_deref(), Some("Checking status…"), "{row:?}");
        assert!(row.models.is_empty(), "{row:?}");
    }
}

/// P1 backlog 2026-12-03 (provider route health): a worker's model proxy did not come back after a reboot while
/// its provider still looked ready. Host status now says which instance's model route is down, and says it again
/// when the route comes back without a provider refresh.
mod route_health_tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use goat2_contracts::{ProviderCapabilities, ProviderProbeResult, ProviderRouteState};

    use super::*;
    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::{EngineHandle, ProbeOutcome, ProbeUsageUpdate, SessionSpec};

    struct RouteFactory {
        route: Mutex<Option<String>>,
    }

    #[async_trait]
    impl EngineFactory for RouteFactory {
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
            let probe: ProviderProbeResult = serde_json::from_value(serde_json::json!({
                "installed": true,
                "version": "1.0.0",
                "status": "ready",
                "auth": { "status": "authenticated" },
                "models": [],
                "checkedAt": "2026-12-04T00:00:00Z"
            }))
            .unwrap();
            Ok(ProbeOutcome {
                probe,
                usage: ProbeUsageUpdate::Unchanged,
            })
        }

        fn model_route(&self, _target: &ProviderTarget) -> Option<String> {
            self.route.lock().unwrap().clone()
        }
    }

    fn codex_route(host: &Host) -> Option<goat2_contracts::ProviderRouteHealth> {
        WsHost::host_status(host)?
            .provider_routes
            .into_iter()
            .find(|r| r.provider_instance_id.as_str() == "codex")
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn host_status_shows_a_model_route_that_is_down_and_when_it_is_back() {
        // A port that took no connection a moment ago: the "proxy" is down.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let factory = Arc::new(RouteFactory {
            route: Mutex::new(Some(format!("http://user:secret@127.0.0.1:{port}/v1"))),
        });
        let host = Host::open(opts, Arc::new(store), factory, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let mut woke = WsHost::watch_host_status(&host);
        host.providers_ready(Duration::from_secs(10))
            .await
            .expect("first provider list");
        // The probe and its route check finish before the list is published for that instance;
        // allow the background probe a bounded time all the same.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let down = loop {
            if let Some(r) =
                codex_route(&host).filter(|r| r.state != ProviderRouteState::Undetermined)
            {
                break r;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no checked route for codex: {:?}",
                codex_route(&host)
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(down.state, ProviderRouteState::Unreachable);
        let refused = format!("the model endpoint at 127.0.0.1:{port} refused the connection");
        // Windows answers a connect to a closed local port with retried SYNs (about 2 s) before it
        // reports the refusal, so the 2 s route check can time out first there. Either way the
        // route is down and its reason names the endpoint.
        #[cfg(windows)]
        let expected = [
            refused.clone(),
            format!(
                "the model endpoint at 127.0.0.1:{port} did not answer within {} s",
                goat2_host_engines::providers::routes::ROUTE_CHECK_TIMEOUT.as_secs()
            ),
        ];
        #[cfg(not(windows))]
        let expected = [refused];
        assert!(
            down.reason
                .as_deref()
                .is_some_and(|r| expected.iter().any(|e| e == r)),
            "{:?} is not one of {expected:?}",
            down.reason
        );
        assert!(
            !format!("{down:?}").contains("secret"),
            "credentials never shown"
        );

        // The proxy comes back: the next check (the host's minute timer) reports it, and host
        // status subscribers wake for the change.
        woke.borrow_and_update();
        let _proxy = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap();
        host.inner.providers.check_routes().await;
        let up = codex_route(&host).expect("route still listed");
        assert_eq!(up.state, ProviderRouteState::Ok);
        assert_eq!(up.reason, None);
        tokio::time::timeout(Duration::from_secs(5), woke.changed())
            .await
            .expect("host status subscribers wake for the route change")
            .unwrap();
    }

    /// Review P1: a rebooted worker that nobody opens (no UI, no provider.list) still reports its
    /// routes: the route monitor's tick starts the initial provider probes when nothing has.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_headless_host_learns_its_routes_from_the_route_monitor() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let factory = Arc::new(RouteFactory {
            route: Mutex::new(Some(format!("http://127.0.0.1:{port}/v1"))),
        });
        let host = Host::open(opts, Arc::new(store), factory, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        assert!(
            host.current_providers().is_none(),
            "nothing subscribed, so no probe ran yet"
        );
        assert!(codex_route(&host).is_none());
        host.route_monitor_tick().await;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let route = loop {
            if let Some(r) =
                codex_route(&host).filter(|r| r.state != ProviderRouteState::Undetermined)
            {
                break r;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the tick never brought the route: {:?}",
                codex_route(&host)
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(route.state, ProviderRouteState::Unreachable);
    }
}

/// Plan capability waits on a real host's probes (moved with the rest of the facade tests).
#[cfg(test)]
mod plan_support_host_tests {
    use super::*;
    use goat2_contracts::ProviderInstanceId;

    #[tokio::test]
    async fn plan_support_reprobes_after_settings_change_and_discards_old_probe() {
        use crate::api::WsHost;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_supports_plan_mode(true);
        fake.set_probe(Err(EngineError::Unavailable("old error".into())));
        let mut options =
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
        options.plan_mode_enabled = true;
        let host = Host::open(
            options,
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let providers = &host.inner.providers;
        let id = ProviderInstanceId::new("codex");
        providers.refresh(&host, Some("codex")).await.unwrap();
        assert!(
            providers
                .instance_plan_mode_now(&id, true)
                .reason
                .unwrap()
                .contains("old error")
        );
        let update = |name: &str| {
            providers
                .set_instance(
                    &host,
                    ProviderInstance {
                        instance_id: "codex".into(),
                        driver: "codex".into(),
                        enabled: true,
                        display_name: Some(name.into()),
                        ..Default::default()
                    },
                    &Default::default(),
                    &[],
                )
                .unwrap()
        };
        fake.set_probe(Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":"1.0.0","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap()));
        update("corrected");
        assert!(!providers.instance_plan_mode_now(&id, true).supported);
        assert!(
            providers
                .instance_plan_mode_within(&host, &id, true, Duration::from_secs(5))
                .await
                .supported
        );

        let hold = fake.hold_probes();
        let before = fake.probes();
        let probing = host.clone();
        let old = tokio::spawn(async move {
            probing
                .inner
                .providers
                .refresh(&probing, Some("codex"))
                .await
                .unwrap()
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.probes() == before {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("old probe started");
        update("changed again");
        assert!(!providers.instance_plan_mode_now(&id, true).supported);
        hold.release();
        old.await.unwrap();
        assert!(
            !providers.instance_plan_mode_now(&id, true).supported,
            "old probe applied after settings changed"
        );
        assert!(
            providers
                .instance_plan_mode_within(&host, &id, true, Duration::from_secs(5))
                .await
                .supported
        );

        let hold = fake.hold_probes();
        let before = fake.probes();
        let update_command = serde_json::json!({"type":"set_provider_instance","reqId":"r","clientRequestId":"update-provider","instanceId":"codex","driver":"codex","enabled":true,"displayName":"command update"});
        host.command(serde_json::from_value(update_command).unwrap())
            .await
            .unwrap();
        let plan_host = host.clone();
        let mut plan = tokio::spawn(async move {
            let command = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"plan-after-update","kind":"user","interactionMode":"plan","modelSelection":{"instanceId":"codex","model":"m"}});
            plan_host
                .command(serde_json::from_value(command).unwrap())
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.probes() == before {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("new configuration probe started");
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut plan)
                .await
                .is_err(),
            "Plan command admitted before the new probe"
        );
        let ordinary = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"ordinary-during-probe","kind":"user","modelSelection":{"instanceId":"codex","model":"m"}});
        tokio::time::timeout(
            Duration::from_secs(5),
            host.command(serde_json::from_value(ordinary).unwrap()),
        )
        .await
        .expect("unrelated command blocked")
        .unwrap();
        hold.release();
        assert!(plan.await.unwrap().is_ok());

        // A settings change during the wait must launch a probe for the new settings;
        // releasing the older probe alone must not complete admission.
        update("wait starts");
        let old_hold = fake.hold_probes();
        let before = fake.probes();
        let waiting = host.clone();
        let mut result = tokio::spawn(async move {
            waiting
                .inner
                .providers
                .instance_plan_mode_within(
                    &waiting,
                    &ProviderInstanceId::new("codex"),
                    true,
                    Duration::from_secs(5),
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.probes() == before {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("first waiting probe started");
        let new_hold = fake.hold_probes();
        let before = fake.probes();
        update("changed while waiting");
        tokio::time::timeout(Duration::from_secs(3), async {
            while fake.probes() == before {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("updated configuration probe started");
        old_hold.release();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut result)
                .await
                .is_err()
        );
        new_hold.release();
        assert!(result.await.unwrap().supported);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn plan_support_waits_for_probe_and_reports_timeout_and_error() {
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_supports_plan_mode(true);
        let hold = fake.hold_probes();
        let host = Host::open(
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let id = ProviderInstanceId::new("codex");
        let probing = host.clone();
        let probe_task = tokio::spawn(async move {
            probing
                .inner
                .providers
                .refresh(&probing, Some("codex"))
                .await
                .unwrap();
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.probes() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("held probe started");
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            host.inner.providers.instance_plan_mode_within(
                &host,
                &id,
                true,
                Duration::from_millis(100),
            ),
        )
        .await
        .expect("Plan capability wait is bounded");
        assert!(!result.supported);
        assert!(result.reason.unwrap().contains("timed out"));
        assert!(fake.probes() > 0);
        hold.release();
        probe_task.await.unwrap();
        host.shutdown().await;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_supports_plan_mode(true);
        fake.set_probe(Err(EngineError::Unavailable(
            "probe failed for test".into(),
        )));
        let host = Host::open(
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(fake),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let result = host
            .inner
            .providers
            .instance_plan_mode_within(&host, &id, true, Duration::from_secs(5))
            .await;
        assert!(!result.supported);
        assert!(result.reason.unwrap().contains("probe failed for test"));
        host.shutdown().await;
    }
}

#[cfg(test)]
mod first_run_tests {
    //! #4258: a new machine lists every built-in provider, but GOAT switches on only the ones
    //! installed there; the person's own choice and older machines' set slots are kept.
    use super::*;
    use crate::api::WsHost;
    use goat2_contracts::{
        ClientFrame, MachineRef, ServerProviderAuthStatus, ServerProviderCli, ServerProviderEntry,
    };

    /// A built-in driver whose check answers what the test last set.
    struct Driver {
        probe: Mutex<Result<ProviderProbeResult, String>>,
    }

    impl Driver {
        fn new(probe: ProviderProbeResult) -> Arc<Self> {
            Arc::new(Self {
                probe: Mutex::new(Ok(probe)),
            })
        }
        fn answer(&self, probe: ProviderProbeResult) {
            *self.probe.lock().unwrap() = Ok(probe);
        }
        /// A check that cannot tell (the driver failed before it found the provider).
        fn fail(&self, why: &str) {
            *self.probe.lock().unwrap() = Err(why.to_owned());
        }
    }

    #[async_trait::async_trait]
    impl EngineFactory for Driver {
        async fn start(
            &self,
            _: crate::engine::SessionSpec,
        ) -> Result<crate::engine::EngineHandle, EngineError> {
            Err(EngineError::Unavailable("test".into()))
        }
        fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
            crate::engine::codex::codex_capabilities()
        }
        async fn probe_instance(
            &self,
            _: &ProviderTarget,
        ) -> Result<ProviderProbeResult, EngineError> {
            self.probe
                .lock()
                .unwrap()
                .clone()
                .map_err(EngineError::Unavailable)
        }
    }

    fn probe(value: serde_json::Value) -> ProviderProbeResult {
        serde_json::from_value(value).unwrap()
    }
    fn ready() -> ProviderProbeResult {
        probe(
            serde_json::json!({"installed": true, "version": "1.0.0", "cli": "present",
            "status": "ready", "auth": {"status": "authenticated"}, "models": [],
            "checkedAt": "2026-12-07T00:00:00Z"}),
        )
    }
    /// Claude signed out: the driver reports an error and the sign-in state together.
    fn signed_out() -> ProviderProbeResult {
        probe(
            serde_json::json!({"installed": true, "version": "2.1.0", "cli": "present",
            "status": "error", "auth": {"status": "unauthenticated"}, "models": [],
            "message": "Run claude auth login.", "checkedAt": "2026-12-07T00:00:00Z"}),
        )
    }
    fn missing() -> ProviderProbeResult {
        probe(
            serde_json::json!({"installed": false, "cli": "missing", "status": "error",
            "auth": {"status": "unknown"}, "models": [],
            "message": "The CLI was not found on PATH.", "checkedAt": "2026-12-07T00:00:00Z"}),
        )
    }

    async fn open(path: &std::path::Path, drivers: &[(&str, &Arc<Driver>)]) -> Host {
        let mut opts =
            crate::core::HostOptions::new(path.to_path_buf(), 1, "t".into(), "/tmp".into());
        opts.skills_home_dir = Some(path.join("no-home")); // never this machine's skills
        let (store, _) = crate::store::LaneAStore::open(path).unwrap();
        let stall = crate::stall::StallRecorder::open(path).unwrap();
        let factories: BTreeMap<String, Arc<dyn EngineFactory>> = drivers
            .iter()
            .map(|(driver, f)| {
                (
                    (*driver).to_owned(),
                    Arc::clone(*f) as Arc<dyn EngineFactory>,
                )
            })
            .collect();
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.set_machine(machine());
        host.start(&[]).await.unwrap();
        host.providers_ready(Duration::from_secs(10))
            .await
            .expect("first provider list");
        host
    }
    fn machine() -> MachineRef {
        MachineRef {
            node_id: "new-machine".into(),
            name: "New machine".into(),
        }
    }

    fn entry(host: &Host, id: &str) -> Option<ServerProviderEntry> {
        host.inner
            .providers
            .current()
            .unwrap_or_default()
            .into_iter()
            .find(|e| e.instance_id.as_str() == id)
    }
    /// The entry once its check is in (no "Checking status…" row) and `pred` holds.
    async fn settled(
        host: &Host,
        id: &str,
        pred: impl Fn(&ServerProviderEntry) -> bool,
    ) -> ServerProviderEntry {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut list = host.inner.providers.subscribe();
        loop {
            let checking = |e: &ServerProviderEntry| {
                e.probe.status == ServerProviderState::Warning
                    && e.probe.message.as_deref() == Some("Checking status…")
            };
            if let Some(e) = entry(host, id).filter(|e| !checking(e) && pred(e)) {
                return e;
            }
            // Woken by the next published list, never by a fixed wait.
            let changed = tokio::time::timeout_at(deadline, list.changed()).await;
            assert!(
                matches!(changed, Ok(Ok(()))),
                "{id} never settled: {:?}",
                entry(host, id)
            );
        }
    }
    async fn refresh(host: &Host, key: &str) {
        host.command(ClientFrame::RefreshProviders {
            cwd: None,
            req_id: key.into(),
            client_request_id: key.into(),
            instance_id: None,
            refresh_models: None,
            machine: None,
        })
        .await
        .unwrap();
    }
    async fn set(host: &Host, key: &str, id: &str, enabled: bool) {
        host.command(ClientFrame::SetProviderInstance {
            req_id: key.into(),
            client_request_id: key.into(),
            instance_id: id.into(),
            driver: id.into(),
            acp_agent_id: None,
            enabled,
            display_name: None,
            config: Default::default(),
            environment: Vec::new(),
            create_only: false,
            machine: None,
        })
        .await
        .unwrap();
    }
    /// The saved instance `id` once `pred` holds for it (decisions are saved after the checks).
    async fn saved(
        path: &std::path::Path,
        id: &str,
        pred: impl Fn(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        let file = path.join("provider-instances.json");
        let read = || -> Option<serde_json::Value> {
            let list: Vec<serde_json::Value> =
                serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?;
            list.into_iter().find(|i| i["instanceId"] == id)
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(i) = read().filter(|i| pred(i)) {
                return i;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{id} never saved as expected: {:?}",
                read()
            );
            // discipline-allow: test-fixed-sleep polls the saved file under a 10 s deadline; nothing signals a save
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    fn status_row(host: &Host, id: &str) -> crate::ws::peer::PeerProviderSummary {
        crate::ws::peer::build_peer_host_status(host, machine())
            .providers
            .into_iter()
            .find(|p| p.instance_id == id)
            .unwrap()
    }
    fn not_installed_off(e: &ServerProviderEntry) {
        assert!(!e.enabled, "{e:?}");
        assert_eq!(e.probe.status, ServerProviderState::Disabled, "{e:?}");
        assert!(!e.probe.installed, "{e:?}");
        assert_eq!(e.probe.cli, Some(ServerProviderCli::Missing), "{e:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_provider_list_says_which_claude_auto_compact_window_is_saved() {
        let dir = crate::server::test_support::private_tempdir();
        let claude = Driver::new(ready());
        let host = open(dir.path(), &[("claudeAgent", &claude)]).await;
        assert_eq!(
            settled(&host, "claudeAgent", |_| true)
                .await
                .auto_compact_window,
            None
        );
        let save = |key: &'static str, window: Option<&str>| ClientFrame::SetProviderInstance {
            req_id: key.into(),
            client_request_id: key.into(),
            instance_id: "claudeAgent".into(),
            driver: "claudeAgent".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: Some("Personal".into()),
            config: goat2_contracts::ProviderConfigPatch(BTreeMap::from([(
                settings::AUTO_COMPACT_WINDOW.to_owned(),
                window.map(str::to_owned),
            )])),
            environment: Vec::new(),
            create_only: false,
            machine: None,
        };
        host.command(save("set", Some("400000"))).await.unwrap();
        let set = settled(&host, "claudeAgent", |e| e.auto_compact_window.is_some()).await;
        assert_eq!(set.auto_compact_window, Some(400_000));
        assert_eq!(set.config, vec![settings::AUTO_COMPACT_WINDOW.to_owned()]);

        host.command(save("clear", None)).await.unwrap();
        let cleared = settled(&host, "claudeAgent", |e| e.auto_compact_window.is_none()).await;
        assert!(cleared.config.is_empty(), "{:?}", cleared.config);
        assert_eq!(cleared.display_name.as_deref(), Some("Personal"));
        host.shutdown().await;
    }

    /// The composer reads "Compact context" and the models from the row, so choosing a window there must not blank it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn saving_only_the_auto_compact_window_keeps_the_checked_row() {
        let dir = crate::server::test_support::private_tempdir();
        let claude = Driver::new(ready());
        let host = open(dir.path(), &[("claudeAgent", &claude)]).await;
        let before = settled(&host, "claudeAgent", |_| true).await;
        assert_eq!(before.probe.status, ServerProviderState::Ready);
        let save = |key: &str, value: Option<&str>| {
            let config = goat2_contracts::ProviderConfigPatch(BTreeMap::from([(
                key.to_owned(),
                value.map(str::to_owned),
            )]));
            let instance = crate::providers::ProviderInstance {
                instance_id: "claudeAgent".into(),
                driver: "claudeAgent".into(),
                enabled: true,
                ..Default::default()
            };
            // Straight to the store: the command also starts a new check, which would hide a blanked row again.
            host.inner
                .providers
                .set_instance(&host, instance, &config, &[])
                .unwrap();
            entry(&host, "claudeAgent").unwrap()
        };
        for window in [Some("400000"), Some("300000"), None] {
            let row = save(settings::AUTO_COMPACT_WINDOW, window);
            assert_eq!(row.probe, before.probe, "{window:?}");
            assert_eq!(
                row.auto_compact_window,
                window.map(|w| w.parse::<u32>().unwrap())
            );
        }
        // Any other setting can change what the check finds: the row is checked again.
        let row = save(settings::LAUNCH_ARGS, Some("--verbose"));
        assert_eq!(row.probe.status, ServerProviderState::Warning);
        host.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_new_machine_switches_on_only_the_providers_installed_there() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let codex = Driver::new(ready());
        let claude = Driver::new(signed_out());
        let opencode = Driver::new(missing());
        let drivers = [
            ("codex", &codex),
            ("claudeAgent", &claude),
            ("opencode", &opencode),
        ];
        let host = open(&path, &drivers).await;

        not_installed_off(&settled(&host, "opencode", |e| !e.enabled).await);
        let codex_row = settled(&host, "codex", |_| true).await;
        assert!(codex_row.enabled);
        assert_eq!(codex_row.probe.status, ServerProviderState::Ready);
        let claude_row = settled(&host, "claudeAgent", |_| true).await;
        assert!(claude_row.enabled, "installed, signed out: on, to sign in");
        assert_eq!(
            claude_row.probe.auth.status,
            ServerProviderAuthStatus::Unauthenticated
        );
        // host.status says what each one needs instead of a bare "error".
        let opencode_status = status_row(&host, "opencode");
        assert!(!opencode_status.enabled);
        assert_eq!(opencode_status.status, ServerProviderState::Disabled);
        assert!(!opencode_status.installed);
        assert_eq!(opencode_status.needs, None);
        assert_eq!(
            status_row(&host, "claudeAgent").needs,
            Some(crate::ws::peer::PeerProviderNeed::SignIn)
        );
        assert_eq!(status_row(&host, "codex").needs, None);
        // Only GOAT's defaults: no settings file, so the GOAT 2 (Dev) import is still offered.
        refresh(&host, "all-checked").await;
        assert!(!path.join("provider-instances.json").exists());

        // A restart decides again (off); installing it later switches it on at the next check.
        host.shutdown().await;
        drop(host);
        let host = open(&path, &drivers).await;
        not_installed_off(&settled(&host, "opencode", |_| true).await);
        opencode.answer(ready());
        refresh(&host, "installed-later").await;
        let on = settled(&host, "opencode", |e| e.enabled).await;
        assert_eq!(on.probe.status, ServerProviderState::Ready);

        // The Dev import, after every first check is in, still writes the person's providers.
        let imported = host
            .inner
            .providers
            .import_if_absent(
                &host,
                vec![crate::providers::ProviderInstance {
                    instance_id: "codex".into(),
                    driver: "codex".into(),
                    enabled: true,
                    display_name: Some("Personal".into()),
                    ..Default::default()
                }],
            )
            .unwrap();
        assert_eq!(imported, Some(1));
        saved(&path, "codex", |i| {
            i["displayName"] == "Personal" && i["autoEnabled"] == false
        })
        .await;
        host.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_person_s_choice_is_never_moved_by_a_check() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let codex = Driver::new(ready());
        let opencode = Driver::new(missing());
        let host = open(&path, &[("codex", &codex), ("opencode", &opencode)]).await;
        settled(&host, "opencode", |e| !e.enabled).await;

        // Switched on by the person while not installed: stays on, and says it needs installing.
        set(&host, "opencode-on", "opencode", true).await;
        refresh(&host, "after-on").await;
        let on = settled(&host, "opencode", |e| {
            e.probe.status == ServerProviderState::Error
        })
        .await;
        assert!(on.enabled && !on.probe.installed, "{on:?}");
        assert_eq!(
            status_row(&host, "opencode").needs,
            Some(crate::ws::peer::PeerProviderNeed::Install)
        );
        // Switched off by the person while installed: stays off.
        set(&host, "codex-off", "codex", false).await;
        refresh(&host, "after-off").await;
        let off = settled(&host, "codex", |e| !e.enabled).await;
        assert_eq!(off.probe.status, ServerProviderState::Disabled);
        saved(&path, "opencode", |i| {
            i["enabled"] == true && i["autoEnabled"] == false
        })
        .await;
        saved(&path, "codex", |i| {
            i["enabled"] == false && i["autoEnabled"] == false
        })
        .await;
        host.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_older_machine_hands_over_only_the_slots_nobody_set() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        // Saved before #4258: every slot was written on, whether the person set it or not.
        std::fs::write(
            path.join("provider-instances.json"),
            r#"[{"instanceId":"opencode","driver":"opencode","enabled":true},
                {"instanceId":"codex","driver":"codex","enabled":false},
                {"instanceId":"claudeAgent","driver":"claudeAgent","enabled":true,"displayName":"Work"}]"#,
        )
        .unwrap();
        let codex = Driver::new(ready());
        let claude = Driver::new(missing());
        let opencode = Driver::new(missing());
        let host = open(
            &path,
            &[
                ("codex", &codex),
                ("claudeAgent", &claude),
                ("opencode", &opencode),
            ],
        )
        .await;
        // Untouched default: GOAT's to decide, and not installed.
        not_installed_off(&settled(&host, "opencode", |e| !e.enabled).await);
        // Switched off by the person: still off.
        assert!(!settled(&host, "codex", |_| true).await.enabled);
        // Named by the person: theirs, so it stays on and reads as needing an install.
        let named = settled(&host, "claudeAgent", |_| true).await;
        assert!(named.enabled && !named.probe.installed, "{named:?}");
        assert_eq!(
            status_row(&host, "claudeAgent").needs,
            Some(crate::ws::peer::PeerProviderNeed::Install)
        );
        // The decision is saved (this machine has a settings file) ...
        saved(&path, "opencode", |i| {
            i["enabled"] == false && i["autoEnabled"] == true
        })
        .await;
        // ... and a restart whose first check cannot tell keeps it off and not installed.
        host.shutdown().await;
        drop(host);
        opencode.fail("the status check failed");
        let host = open(
            &path,
            &[
                ("codex", &codex),
                ("claudeAgent", &claude),
                ("opencode", &opencode),
            ],
        )
        .await;
        not_installed_off(&settled(&host, "opencode", |_| true).await);
        host.shutdown().await;
    }
}

#[cfg(test)]
mod consume_reset_credit_tests {
    use super::*;
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use goat2_contracts::{ClientFrame, ProviderResetCreditOutcome};
    use goat2_engine_api::{ConsumeResetCreditOutcome, ConsumeResetCreditRequest};

    #[derive(Default)]
    struct ResetFactory {
        asked: Mutex<Vec<(String, ConsumeResetCreditRequest)>>,
    }

    #[async_trait::async_trait]
    impl EngineFactory for ResetFactory {
        async fn start(
            &self,
            _: crate::engine::SessionSpec,
        ) -> Result<crate::engine::EngineHandle, EngineError> {
            Err(EngineError::Unavailable("test".into()))
        }
        fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
            crate::engine::codex::codex_capabilities()
        }
        async fn probe_instance_full(
            &self,
            target: &ProviderTarget,
            _: &goat2_engine_api::ProbeOptions,
        ) -> Result<goat2_engine_api::ProbeOutcome, EngineError> {
            let read = |value| serde_json::from_value(value).unwrap();
            let usage = serde_json::from_value(serde_json::json!({
                "providerInstanceId": target.instance_id, "checkedAt": "2026-12-26T00:00:00Z",
                "windows": [], "accountId": "acct-1", "resetCredits": {"availableCount": 1},
            }));
            Ok(goat2_engine_api::ProbeOutcome {
                probe: read(serde_json::json!({
                    "installed": true, "status": "ready", "checkedAt": "2026-12-26T00:00:00Z", "models": [],
                    "auth": {"status": "authenticated", "email": "ana@example.com"},
                })),
                usage: goat2_engine_api::ProbeUsageUpdate::Snapshot(usage.unwrap()),
            })
        }
        async fn consume_reset_credit(
            &self,
            target: &ProviderTarget,
            req: ConsumeResetCreditRequest,
        ) -> Result<ConsumeResetCreditOutcome, EngineError> {
            let mut asked = self.asked.lock().unwrap();
            asked.push((target.instance_id.to_string(), req));
            Ok(ConsumeResetCreditOutcome::Reset)
        }
    }

    /// The frame as a window sends it. Its request key is the attempt's key, and a repeat gets the same answer.
    #[tokio::test]
    async fn the_command_uses_one_reset_and_a_repeat_uses_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions::new(path.clone(), 1, "secret".into(), "/".into());
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let driver = Arc::new(ResetFactory::default());
        let factories =
            BTreeMap::from([("codex".to_owned(), driver.clone() as Arc<dyn EngineFactory>)]);
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        let refreshed = host.inner.providers.refresh(&host, Some("codex")).await;
        refreshed.unwrap();
        let account = goat2_contracts::usage_account_identity(
            "codex",
            Some("ana@example.com"),
            Some("acct-1"),
        );
        let account = account.unwrap().key;
        let send = |key: &str, instance: &str| {
            let frame: ClientFrame = serde_json::from_value(serde_json::json!({
                "type": "provider_consume_reset_credit", "reqId": key, "clientRequestId": key,
                "instanceId": instance, "accountKey": account, "creditId": "credit-1",
            }))
            .unwrap();
            host.command(frame)
        };
        for _ in 0..2 {
            let answer = send("attempt", "codex").await.unwrap();
            assert_eq!(
                answer.reset_credit_outcome,
                Some(ProviderResetCreditOutcome::Reset)
            );
        }
        let refused = send("other", "nobody").await.unwrap_err();
        assert_eq!(refused.reason, "provider_not_found");
        let asked = driver.asked.lock().unwrap();
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert_eq!(asked[0].0, "codex");
        assert_eq!(asked[0].1.idempotency_key, "attempt");
        assert_eq!(asked[0].1.credit_id.as_deref(), Some("credit-1"));
        assert_eq!(asked[0].1.expected_account_id.as_deref(), Some("acct-1"));
    }
}
