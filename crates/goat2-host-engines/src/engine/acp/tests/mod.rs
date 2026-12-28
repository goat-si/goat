#[cfg(unix)]
// Copy in a child so a concurrent fork cannot inherit a writable handle to the executable.
fn write_test_script(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let source = path.with_extension("src");
    std::fs::write(&source, body).unwrap();
    let status = std::process::Command::new("cp")
        .arg(&source)
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

use super::*;
use goat2_contracts::{BlobRef, ChatAttachment, ChatAttachmentType, ThreadId};
use goat2_engine_api::EngineFactory;

/// P0-01.8: a registry agent's session wrapper passes the host's turn gate through to the ACP
/// session and reports its support (otherwise the gate would be dropped, failing open).
#[tokio::test]
async fn on_launch_forwards_the_send_gate() {
    struct Open;
    #[async_trait]
    impl SendGate for Open {
        async fn acquire(
            &self,
        ) -> Result<goat2_engine_api::SendPermit, goat2_engine_api::SendRefused> {
            Ok(goat2_engine_api::SendPermit::new(()))
        }
    }
    struct Recording(Arc<Mutex<Vec<&'static str>>>);
    #[async_trait]
    impl EngineSession for Recording {
        async fn start_turn(&self, _: Vec<EngineInput>, _: &TurnSettings) -> TurnStartResult {
            self.0.lock().unwrap().push("start_turn");
            TurnStartResult::Declined {
                reason: String::new(),
            }
        }
        fn send_gate_support(&self) -> bool {
            true
        }
        async fn start_turn_gated(
            &self,
            _: Vec<EngineInput>,
            _: &TurnSettings,
            gate: Option<Arc<dyn SendGate>>,
        ) -> TurnStartResult {
            self.0.lock().unwrap().push(if gate.is_some() {
                "start_turn_gated with gate"
            } else {
                "start_turn_gated without gate"
            });
            TurnStartResult::Declined {
                reason: String::new(),
            }
        }
        async fn start_continuation_gated(
            &self,
            _: &str,
            _: Vec<EngineInput>,
            _: &TurnSettings,
            gate: Option<Arc<dyn SendGate>>,
        ) -> TurnStartResult {
            self.0.lock().unwrap().push(if gate.is_some() {
                "continuation with gate"
            } else {
                "continuation without gate"
            });
            TurnStartResult::Declined {
                reason: String::new(),
            }
        }
        async fn steer(&self, _: &str, _: Vec<EngineInput>) -> SteerResult {
            SteerResult::Declined {
                reason: String::new(),
            }
        }
        async fn interrupt(&self, _: &str) -> Result<(), EngineError> {
            Ok(())
        }
        async fn answer_request(&self, _: &str, _: RequestAnswer) -> Result<(), EngineError> {
            Ok(())
        }
        async fn shutdown(&self) {}
    }
    let dir = tempfile::tempdir().unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let session = OnLaunch {
        session: Box::new(Recording(Arc::clone(&calls))),
        _launch: Arc::new(RegistryAgentFactory {
            factory: grok_factory(dir.path(), None),
            runtime_temp: None,
        }),
    };
    assert!(session.send_gate_support());
    let settings = TurnSettings::new(
        goat2_contracts::ModelSelection {
            instance_id: goat2_contracts::ProviderInstanceId::new("registry"),
            model: "m".into(),
            options: None,
        },
        goat2_contracts::RuntimeMode::FullAccess,
    );
    let gate: Arc<dyn SendGate> = Arc::new(Open);
    session
        .start_turn_gated(Vec::new(), &settings, Some(Arc::clone(&gate)))
        .await;
    session
        .start_continuation_gated("wake", Vec::new(), &settings, Some(gate))
        .await;
    assert_eq!(
        *calls.lock().unwrap(),
        vec!["start_turn_gated with gate", "continuation with gate"]
    );
}

/// Part 4 P4-D: a registry agent's wrapper reports what its ACP session reports. The idle
/// reclaim asks `is_resumable` and `has_pending_background_work`; the trait defaults (false)
/// would keep every registry agent's idle process for the life of its thread. The restart check
/// asks `program_status`, the runningPrograms list `running_program`.
#[tokio::test]
async fn on_launch_forwards_idle_reclaim_and_program_state() {
    struct Reporting {
        idle_reclaimed: Arc<std::sync::atomic::AtomicBool>,
    }
    #[async_trait]
    impl EngineSession for Reporting {
        async fn start_turn(&self, _: Vec<EngineInput>, _: &TurnSettings) -> TurnStartResult {
            TurnStartResult::Declined {
                reason: String::new(),
            }
        }
        async fn steer(&self, _: &str, _: Vec<EngineInput>) -> SteerResult {
            SteerResult::Declined {
                reason: String::new(),
            }
        }
        async fn interrupt(&self, _: &str) -> Result<(), EngineError> {
            Ok(())
        }
        async fn answer_request(&self, _: &str, _: RequestAnswer) -> Result<(), EngineError> {
            Ok(())
        }
        fn is_resumable(&self) -> bool {
            true
        }
        fn has_pending_background_work(&self) -> bool {
            true
        }
        fn program_status(&self) -> goat2_engine_api::ProgramStatus {
            goat2_engine_api::ProgramStatus::Stale
        }
        fn running_program(&self) -> Option<goat2_engine_api::RunningProgram> {
            Some(goat2_engine_api::RunningProgram {
                path: "agent".into(),
                version: Some("1.2.3".into()),
            })
        }
        fn reports_turn_started(&self) -> bool {
            true
        }
        async fn shutdown(&self) {}
        async fn shutdown_for_idle_reclaim(&self) {
            self.idle_reclaimed
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let idle_reclaimed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let session = OnLaunch {
        session: Box::new(Reporting {
            idle_reclaimed: Arc::clone(&idle_reclaimed),
        }),
        _launch: Arc::new(RegistryAgentFactory {
            factory: grok_factory(dir.path(), None),
            runtime_temp: None,
        }),
    };
    assert!(session.is_resumable(), "resumable reaches the idle reclaim");
    assert!(
        session.has_pending_background_work(),
        "background work keeps the process"
    );
    assert_eq!(
        session.program_status(),
        goat2_engine_api::ProgramStatus::Stale
    );
    let program = session.running_program().expect("running program");
    assert_eq!(
        (program.path.as_str(), program.version.as_deref()),
        ("agent", Some("1.2.3"))
    );
    assert!(session.reports_turn_started());
    session.shutdown_for_idle_reclaim().await;
    assert!(
        idle_reclaimed.load(std::sync::atomic::Ordering::SeqCst),
        "OnLaunch must forward shutdown_for_idle_reclaim"
    );
}

fn attachment(path: &str) -> ChatAttachment {
    ChatAttachment {
        kind: ChatAttachmentType::Image,
        id: "a".into(),
        name: "a.png".into(),
        mime_type: "image/png".into(),
        size_bytes: 1,
        blob: Some(BlobRef {
            path: path.into(),
            size_bytes: 1,
        }),
        duration_ms: None,
        width: None,
        height: None,
    }
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// Only a GOAT 2 data dir directly in the person's home adopts that person's GOAT 1
/// Antigravity sign-in: a test's or a custom data dir never reads the real GOAT 1 profile.
#[test]
fn goat1_sign_in_homes_are_only_for_a_goat2_home_in_the_persons_home() {
    let home = Path::new("/u/me");
    for adopting in ["/u/me/.goat2", "/u/me/.goat2-dev", "/u/me/.goat2/"] {
        assert_eq!(
            goat1_sign_in_homes(Path::new(adopting), Some(home), None).first(),
            Some(&home.join(".goat")),
            "{adopting}"
        );
    }
    assert_eq!(
        goat1_sign_in_homes(Path::new("/u/me/.goat2"), Some(home), Some("/srv/goat")).first(),
        Some(&PathBuf::from("/srv/goat"))
    );
    for other in [
        "/tmp/.tmpX/data",
        "/u/me/goat2",
        "/u/me/x/.goat2",
        "/u/other/.goat2",
        "/u/me/.goat",
    ] {
        assert_eq!(
            goat1_sign_in_homes(Path::new(other), Some(home), Some("/srv/goat")),
            Vec::<PathBuf>::new(),
            "{other}"
        );
    }
    assert!(goat1_sign_in_homes(Path::new("/u/me/.goat2"), None, None).is_empty());
}

#[test]
fn antigravity_runs_in_goat2s_own_profile() {
    let dir = tempfile::tempdir().unwrap();
    let factory = antigravity_factory(dir.path(), Some(Path::new("/goat2-no/agy")));
    let profile = antigravity_profile(dir.path());
    assert!(profile.starts_with(dir.path().join("providers/antigravity")));
    let settings = std::fs::read_to_string(profile.join("antigravity-acp/settings.json"))
        .expect("the profile names the sign-in method");
    assert!(settings.contains("oauth-personal"), "{settings}");
    #[cfg(unix)]
    assert_eq!(mode(&profile), 0o700);
    // The configured program reaches the probe as the instance's binary.
    assert_eq!(
        factory
            .probe_config()
            .launch
            .as_ref()
            .and_then(|l| l.binary.clone()),
        Some(PathBuf::from("/goat2-no/agy"))
    );
    assert!(
        antigravity_factory(dir.path(), None)
            .probe_config()
            .launch
            .is_none()
    );
}

#[tokio::test]
async fn the_configured_programs_reach_the_probes() {
    let dir = tempfile::tempdir().unwrap();
    let missing = |driver: &str| PathBuf::from(format!("/goat2-no/{driver}"));
    for (driver, factory) in acp_factories(
        dir.path(),
        Some(&missing(GROK)),
        Some(&missing(FX)),
        Some(&missing("agy")),
    ) {
        let result = factory.probe().await.unwrap();
        assert!(!result.installed, "{driver}: {result:?}");
    }
}

/// The host asks a person's own `agy` for its version as it starts, and later lookups know it.
#[cfg(unix)]
#[test]
fn the_version_of_a_persons_own_agy_is_learned_at_host_start() {
    let dir = tempfile::tempdir().unwrap();
    let agy = dir.path().join("agy");
    write_test_script(&agy, "#!/bin/sh\n[ \"$*\" = --version ] && echo 1.6.4\n");
    let lookup = || {
        resolve_antigravity_runtime(
            Some(&agy),
            Path::new(RUNTIME_PROGRAM),
            &BTreeMap::new(),
            None,
        )
        .unwrap()
    };
    assert_eq!(lookup().version, None);
    antigravity_factory(dir.path(), Some(&agy));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while lookup().version.is_none() && std::time::Instant::now() < deadline {
        // discipline-allow: test-fixed-sleep bounded poll for the background read, not a fixed wait
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(lookup().version.as_deref(), Some("1.6.4"));
}

/// An Antigravity catalog check that ended reaches the host's probe changes, which refresh
/// that instance (the same stream as registry probes that waited for consent).
#[cfg(unix)]
#[tokio::test]
async fn an_antigravity_row_change_reaches_the_probe_changes() {
    use futures_util::StreamExt;
    use goat2_engine_acp::wire::SessionSetup;
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("agy");
    write_test_script(&agent, "#!/bin/sh\nexit 0\n");
    let source = RegistrySource::new(dir.path()).unwrap();
    let mut changes = std::pin::pin!(source.probe_changes());
    let factory = antigravity_factory(dir.path(), Some(&agent));
    let accounts = factory.flavor().antigravity_accounts().unwrap();
    let profile = factory.flavor().account_profile();
    accounts.session_started(&profile, &SessionSetup::default(), false, Some("1.6.0"));
    accounts.set_commands(
        &profile,
        "antigravity-work",
        &[serde_json::json!({"name":"compact"})],
    );
    let id = tokio::time::timeout(std::time::Duration::from_secs(5), changes.next())
        .await
        .unwrap();
    assert_eq!(id.as_deref(), Some("antigravity-work"));
    assert_eq!(accounts.commands(&profile)[0].name, "compact");
    assert_eq!(
        factory.probe().await.unwrap().slash_commands.unwrap()[0].name,
        "compact"
    );
    accounts.set_commands(&profile, "antigravity-work", &[]);
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), changes.next())
            .await
            .unwrap()
            .as_deref(),
        Some("antigravity-work")
    );
    assert!(accounts.commands(&profile).is_empty());
    assert!(
        factory
            .probe()
            .await
            .unwrap()
            .slash_commands
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        factory.probe_config().antigravity_managed,
        Some(managed_directory(dir.path()))
    );
}

#[test]
fn attachments_resolve_only_to_saved_blobs() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("threads/t1/blobs")).unwrap();
    std::fs::write(dir.path().join("threads/t1/blobs/a.png"), b"png").unwrap();
    let resolve = attachment_resolver(dir.path());
    let t1 = ThreadId::new("t1");
    assert_eq!(
        resolve(&t1, &attachment("blobs/a.png")),
        Some(dir.path().join("threads/t1/blobs/a.png"))
    );
    assert_eq!(resolve(&t1, &attachment("../secret")), None);
}

/// A local registry agent resolves through the catalog without the network.
#[cfg(unix)]
#[tokio::test]
async fn a_registry_agent_factory_is_built_from_the_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("my-agent");
    write_test_script(&agent, "#!/bin/sh\nexit 0\n");
    let catalog = registry_catalog(dir.path()).unwrap();
    let settings = RegistrySettings {
        source: goat2_engine_acp::registry::settings::Source::Local,
        command_path: agent.to_string_lossy().into_owned(),
        ..RegistrySettings::default()
    };
    let built = registry_agent_factory(&catalog, dir.path(), &settings, dir.path(), false)
        .await
        .unwrap();
    assert_eq!(built.factory.flavor().driver(), "acpRegistry");
    assert_eq!(
        built.factory.capabilities(),
        built.factory.flavor().capabilities()
    );
    assert_eq!(
        built.factory.probe_config().registry.as_ref(),
        Some(&settings)
    );
    assert_eq!(registry_agent_settings("devin").agent_id, "devin");
}

/// The registry index served from memory: swappable, counting fetches.
struct CountingIndex {
    body: Mutex<String>,
    fetches: std::sync::atomic::AtomicUsize,
}
struct SharedIndex(Arc<CountingIndex>);
#[async_trait]
impl RegistryFetch for SharedIndex {
    async fn fetch(&self, _url: &str) -> Result<Vec<u8>, String> {
        self.0
            .fetches
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(lock(&self.0.body).clone().into_bytes())
    }
}
struct Offline;
#[async_trait]
impl ArchiveDownload for Offline {
    async fn open(
        &self,
        _url: &str,
    ) -> Result<goat2_engine_acp::registry::install::ByteStream, String> {
        Err("offline".into())
    }
}

/// Review of b4bc3af362 (LOW 4), v1 driver.ts:842-853 `invalidateCaches` ->
/// `catalog.invalidateIndex()`: a probe with `refresh_models` reloads the registry index, so
/// Refresh shows a changed index; a default probe keeps the cached one; the probes of one
/// refresh share one reload, also when one starts after another's reload ended (the flake
/// a pool reviewer saw under load: the first probe's reload ended without yielding, and the
/// second fetched again, 4 fetches for 3); a later refresh reloads again.
#[tokio::test]
async fn a_model_refresh_reloads_the_registry_index_once() {
    use goat2_engine_api::ProbeOptions;
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let agent = |version: &str| {
        serde_json::json!({"version": "1.0.0", "agents": [{"id": "example-agent", "name": "Example",
                "version": version, "description": "test", "authors": ["Example"],
                "distribution": {"npx": {"package": format!("@example/acp@{version}")}}}]})
        .to_string()
    };
    let index = Arc::new(CountingIndex {
        body: Mutex::new(agent("1.0.0")),
        fetches: Default::default(),
    });
    let source = RegistrySource::with_transports(
        dir.path(),
        CatalogOptions {
            registry_url: Some("https://registry.test/registry.json".into()),
            ..CatalogOptions::under(dir.path())
        },
        Arc::new(SharedIndex(Arc::clone(&index))),
        Arc::new(Offline),
        HostContext {
            environment: BTreeMap::new(),
            ..HostContext::current()
        },
    );
    let engine = source.factory("example-agent");
    let target = |id: &str| ProviderTarget {
        instance_id: id.into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let plain = ProbeOptions::default();
    // Each `refresh()` is one refresh request, as one `refresh_providers` command.
    let refresh = || ProbeOptions::default().with_refresh_models(true);
    let first = engine
        .probe_instance_with(&target("a"), &plain)
        .await
        .unwrap();
    assert_eq!(index.fetches.load(SeqCst), 1);
    *lock(&index.body) = serde_json::json!({"version": "1.0.0", "agents": []}).to_string();
    let cached = engine
        .probe_instance_with(&target("a"), &plain)
        .await
        .unwrap();
    assert_eq!(
        index.fetches.load(SeqCst),
        1,
        "a default probe keeps the cached index"
    );
    assert_eq!(cached.message, first.message);
    let refreshed = engine
        .probe_instance_with(&target("a"), &refresh())
        .await
        .unwrap();
    assert_eq!(index.fetches.load(SeqCst), 2, "a refresh reloads the index");
    assert_ne!(refreshed.message, first.message, "{refreshed:?}");
    // Instances probed by one refresh share one reload: two at once, and one that starts
    // after that reload ended (the order the flake hit by chance).
    *lock(&index.body) = agent("1.0.0");
    let reload = refresh();
    let (ta, tb) = (target("a"), target("b"));
    let (a, b) = tokio::join!(
        engine.probe_instance_with(&ta, &reload),
        engine.probe_instance_with(&tb, &reload),
    );
    assert_eq!(index.fetches.load(SeqCst), 3);
    assert_eq!(a.unwrap().message, first.message);
    assert_eq!(b.unwrap().message, first.message);
    let c = engine
        .probe_instance_with(&target("c"), &reload.clone())
        .await
        .unwrap();
    assert_eq!(
        index.fetches.load(SeqCst),
        3,
        "a probe of the same refresh after its reload ended shares it"
    );
    assert_eq!(c.message, first.message);
    // A later refresh reloads again.
    *lock(&index.body) = serde_json::json!({"version": "1.0.0", "agents": []}).to_string();
    let later = engine
        .probe_instance_with(&target("a"), &refresh())
        .await
        .unwrap();
    assert_eq!(
        index.fetches.load(SeqCst),
        4,
        "a later refresh reloads the index"
    );
    assert_eq!(later.message, refreshed.message);
}

/// A registry source on the in-memory index, its agent list as served.
fn counting_source(dir: &Path, agents: serde_json::Value) -> (RegistrySource, Arc<CountingIndex>) {
    let index = Arc::new(CountingIndex {
        body: Mutex::new(serde_json::json!({"version": "1.0.0", "agents": agents}).to_string()),
        fetches: Default::default(),
    });
    let source = RegistrySource::with_transports(
        dir,
        CatalogOptions {
            registry_url: Some("https://registry.test/registry.json".into()),
            ..CatalogOptions::under(dir)
        },
        Arc::new(SharedIndex(Arc::clone(&index))),
        Arc::new(Offline),
        HostContext {
            environment: BTreeMap::new(),
            ..HostContext::current()
        },
    );
    (source, index)
}

fn listed_agent(id: &str, version: &str) -> serde_json::Value {
    serde_json::json!({"id": id, "name": id, "version": version, "description": "test",
            "authors": ["Example"], "distribution": {"npx": {"package": format!("@example/{id}@{version}")}}})
}

/// Review P2 of b445d5ca361 (pool lanes cc-01 and cc-02): refreshes may overlap, so a probe
/// of refresh A that runs after refresh B reloaded (order A, B, A) shares A's reload instead
/// of fetching again; a new refresh still fetches.
#[tokio::test]
async fn overlapping_refreshes_each_reload_the_index_once() {
    use goat2_engine_api::ProbeOptions;
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let (source, index) = counting_source(
        dir.path(),
        serde_json::json!([listed_agent("example-agent", "1.0.0")]),
    );
    let refresh_a = ProbeOptions::default().with_refresh_models(true);
    let refresh_b = ProbeOptions::default().with_refresh_models(true);
    assert_ne!(refresh_a.refresh(), refresh_b.refresh());
    source.inner.reload_index(refresh_a.refresh()).await;
    assert_eq!(index.fetches.load(SeqCst), 1);
    source.inner.reload_index(refresh_b.refresh()).await;
    assert_eq!(index.fetches.load(SeqCst), 2);
    source.inner.reload_index(refresh_a.refresh()).await;
    assert_eq!(
        index.fetches.load(SeqCst),
        2,
        "refresh A already reloaded the index"
    );
    source.inner.reload_index(refresh_b.refresh()).await;
    assert_eq!(index.fetches.load(SeqCst), 2);
    let refresh_c = ProbeOptions::default().with_refresh_models(true);
    source.inner.reload_index(refresh_c.refresh()).await;
    assert_eq!(index.fetches.load(SeqCst), 3, "a new refresh reloads");
}

/// Review P2 of b445d5ca361: a probe cancelled while its reload drops the agents' resolved
/// launches does not leave the rest stale; a probe of the same refresh finishes them.
#[tokio::test]
async fn a_cancelled_reload_still_invalidates_every_agent() {
    use goat2_engine_api::ProbeOptions;
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let (source, index) = counting_source(
        dir.path(),
        serde_json::json!([
            listed_agent("agent-one", "1.0.0"),
            listed_agent("agent-two", "1.0.0")
        ]),
    );
    let engines = [source.factory("agent-one"), source.factory("agent-two")];
    let plain = ProbeOptions::default();
    let target = ProviderTarget {
        instance_id: "a".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    engines[0]
        .probe_instance_with(&target, &plain)
        .await
        .unwrap();
    assert_eq!(index.fetches.load(SeqCst), 1);
    // Each agent holds state an index change drops (its advertised sign-in methods).
    for engine in &engines {
        lock(&engine.methods).insert("a".into(), ("binding".into(), Vec::new()));
    }
    *lock(&index.body) = serde_json::json!({"version": "1.0.0", "agents": [
            listed_agent("agent-one", "2.0.0"), listed_agent("agent-two", "2.0.0")]})
    .to_string();
    let refresh = ProbeOptions::default().with_refresh_models(true);
    let gate = &source.inner.invalidation_gate;
    let held = gate.gate.lock().await;
    {
        let mut first = std::pin::pin!(source.inner.reload_index(refresh.refresh()));
        tokio::select! {
            biased;
            () = gate.entered.notified() => {}
            () = &mut first => panic!("the reload passed the held gate"),
        }
        // The probe is cancelled inside the first invalidation.
    }
    drop(held);
    source.inner.reload_index(refresh.refresh()).await;
    assert_eq!(index.fetches.load(SeqCst), 2, "one fetch for the refresh");
    for engine in &engines {
        assert!(
            lock(&engine.methods).is_empty(),
            "{} kept what the old index resolved",
            engine.agent_id()
        );
    }
}

mod factories;
mod quota_redirects;
#[cfg(unix)]
mod workspace_skills;

/// A caller that runs an account's program itself gets the one the account uses. An agent that is not installed stays that way.
#[cfg(unix)]
#[tokio::test]
async fn the_command_of_an_account_is_its_own_and_nothing_is_installed() {
    use crate::providers::{ACP_REGISTRY, ProviderInstance, RegistryAgents};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let agents = serde_json::json!([listed_agent("devin", "1.0.0")]);
    let (source, _) = counting_source(dir.path(), agents);
    let program = dir.path().join("my-devin");
    std::fs::write(&program, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let account = |config: &[(&str, &str)]| {
        let config = config
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()));
        ProviderInstance {
            driver: ACP_REGISTRY.into(),
            acp_agent_id: Some("devin".into()),
            config: config.collect(),
            ..ProviderInstance::default()
        }
    };
    let path = program.to_string_lossy();
    let own = account(&[
        ("source", "local"),
        ("commandPath", &path),
        ("commandArgs", "[\"acp\"]"),
    ]);
    let command = source.installed_command(&own).await.unwrap();
    assert_eq!(command.binary.as_deref(), Some(program.as_path()));
    assert_eq!(command.args, ["acp"]);
    assert!(command.env.is_empty());
    let missing = account(&[]);
    let refused = source.installed_command(&missing).await.unwrap_err();
    // A download would have answered "offline".
    assert!(refused.contains("has not been prepared"), "{refused}");
}
